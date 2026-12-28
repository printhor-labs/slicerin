//! Speeds of machines that turn the work while they cut.

use super::Certificate;
use super::smooth::{self, Ceiling};

/// Axes of a machine: X, Y and Z, and up to two that turn.
const AXES: usize = 5;

/// How much of the acceleration is kept for the corners. The rest changes the speed along the way.
const CORNER: f64 = 0.5;

/// What the axes of a machine can do. The first three are in mm and the other two in radians. An axis that the
/// machine does not have may have any positive values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JointLimits {
    /// The highest speed of each axis, each second.
    pub speed: [f64; AXES],
    /// The highest acceleration of each axis, each second squared.
    pub acceleration: [f64; AXES],
    /// The largest change of the acceleration of each axis, each second cubed, without what the corners need.
    /// Infinite without such a limit.
    pub jerk: [f64; AXES],
    /// How far the tip may leave its way at a corner, in mm.
    pub deviation: f64,
}

/// A movement in which all axes begin and end together.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JointLeg {
    /// How far each axis moves, in mm and in radians.
    pub way: [f64; AXES],
    /// The time that is requested for it, in seconds. It may take longer.
    pub seconds: f64,
    /// The largest distance of the tip from the rotary axes, in mm.
    pub far: f64,
}

/// A part of a movement with a constant acceleration, or with a constant jerk if that is limited.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JointPhase {
    /// Which movement it belongs to.
    pub leg: usize,
    /// The part of the movement that is done in it, from 0 to 1.
    pub share: f64,
    /// The speed at the start and at the end, compared with the requested one.
    pub speeds: [f64; 2],
    /// The change of that speed at the start and at the end, each second.
    pub accelerations: [f64; 2],
    /// How long it takes, in seconds.
    pub seconds: f64,
}

/// The speeds of a chain of movements that starts and ends at rest.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JointPlan {
    /// The phases in order. Those of one movement add up to it.
    pub phases: Vec<JointPhase>,
    /// What is certain about it.
    pub certificate: Certificate,
}

impl JointLimits {
    /// Whether all values are positive and finite.
    pub fn is_valid(&self) -> bool {
        let all = self.speed.iter().chain(&self.acceleration);
        all.chain([&self.deviation])
            .all(|value| value.is_finite() && *value > 0.0)
            && self.jerk.iter().all(|value| *value > 0.0)
    }
}

/// What a corner between two movements asks for, at the requested speed.
struct Corner {
    /// The time that the axes need to change their speeds, before and after it.
    half: f64,
    /// How far the tip is from the corner then.
    off: f64,
    /// The largest speed, compared with the requested one, squared.
    limit: f64,
}

impl JointLeg {
    /// The speeds of the axes at the requested speed.
    fn speeds(&self) -> [f64; AXES] {
        self.way.map(|way| way / self.seconds)
    }

    /// The largest speed and change of speed, both compared with the requested speed.
    fn limits(&self, limits: &JointLimits) -> [f64; 2] {
        let (mut speed, mut change) = (1.0_f64, f64::INFINITY);
        for (axis, own) in self.speeds().into_iter().enumerate() {
            if own != 0.0 {
                speed = speed.min(limits.speed[axis] / own.abs());
                change = change.min((1.0 - CORNER) * limits.acceleration[axis] / own.abs());
            }
        }
        [speed, change]
    }

    /// The largest change of the acceleration, compared with the requested speed.
    fn jerk(&self, limits: &JointLimits) -> f64 {
        let own = self.speeds().into_iter().zip(limits.jerk);
        let own = own.filter(|(speed, _)| *speed != 0.0);
        own.map(|(speed, jerk)| jerk / speed.abs())
            .fold(f64::INFINITY, f64::min)
    }

    /// The corner to the next movement.
    ///
    /// The jump `J` of the speeds is spread over a time `2h`. This takes the acceleration `J / 2h` and leaves the
    /// way by `J h / 4`, on each axis. An axis that turns moves the tip by its angle times the distance.
    fn corner(&self, next: &Self, limits: &JointLimits) -> Corner {
        let (before, after) = (self.speeds(), next.speeds());
        let jump = |axis: usize| (after[axis] - before[axis]).abs();
        let half = (0..AXES)
            .map(|axis| jump(axis) / (2.0 * CORNER * limits.acceleration[axis]))
            .fold(0.0, f64::max);
        let straight = (0..3)
            .map(|axis| jump(axis) * jump(axis))
            .sum::<f64>()
            .sqrt();
        let far = self.far.max(next.far);
        let off = half * (straight + far * (jump(3) + jump(4))) / 4.0;
        // Both grow with the square of the speed. The change also has to fit into half of each movement.
        let fits = 0.5 * self.seconds.min(next.seconds);
        let limit = (limits.deviation / off).min(fits / half);
        Corner { half, off, limit }
    }
}

/// Plans the speeds of movements in which the work may turn, within the speed and the acceleration of each axis.
/// `None` if the limits or the movements are not valid: each one needs a positive time, or no way.
///
/// All axes keep their proportions during a movement, so one number, the speed compared with the requested one,
/// says how fast they all are. It is limited by each axis, and at each corner by the deviation of the tip and by
/// what the axes need to change their speeds. Then a backward and a forward pass lower it where the machine could
/// not brake or accelerate in time. If the jerk is limited, the speed stays below the result, with ramps in the shape
/// of an S.
///
/// The certificate is calculated from the finished plan. Its deviation is that of the tip seen from the work.
///
/// # References
///
/// - R. H. Taylor (1979), *Planning and Execution of Straight Line Manipulator Trajectories*,
///   [doi:10.1147/rd.234.0424](https://doi.org/10.1147/rd.234.0424)
/// - J. E. Bobrow, S. Dubowsky and J. S. Gibson (1985), *Time-Optimal Control of Robotic Manipulators Along
///   Specified Paths*, [doi:10.1177/027836498500400301](https://doi.org/10.1177/027836498500400301)
pub fn plan_joints(legs: &[JointLeg], limits: &JointLimits) -> Option<JointPlan> {
    let is_valid = |leg: &JointLeg| {
        let all = leg.way.iter().chain([&leg.far]);
        all.copied().all(f64::is_finite) && leg.seconds.is_finite() && leg.seconds > 0.0
    };
    if !limits.is_valid() || !legs.iter().all(is_valid) {
        return None;
    }
    let own: Vec<[f64; 2]> = legs.iter().map(|leg| leg.limits(limits)).collect();
    let corners = legs.windows(2).map(|pair| pair[0].corner(&pair[1], limits));
    let corners: Vec<Corner> = corners.collect();
    // The squares of the speeds between the movements.
    let mut squares = vec![0.0; legs.len() + 1];
    for (index, corner) in corners.iter().enumerate() {
        let speed = own[index][0].min(own[index + 1][0]);
        squares[index + 1] = (speed * speed).min(corner.limit);
    }
    let is_smooth = limits.jerk != [f64::INFINITY; AXES];
    if is_smooth {
        // Where nothing moves for a time, it stands.
        for (index, _) in own
            .iter()
            .enumerate()
            .filter(|(_, own)| own[1].is_infinite())
        {
            squares[index] = 0.0;
            squares[index + 1] = 0.0;
        }
    }
    let gain = |index: usize| 2.0 * own[index][1] * legs[index].seconds;
    for index in (0..legs.len()).rev() {
        squares[index] = squares[index].min(squares[index + 1] + gain(index));
    }
    for index in 0..legs.len() {
        squares[index + 1] = squares[index + 1].min(squares[index] + gain(index));
    }

    let mut plan = JointPlan::default();
    for (index, leg) in legs.iter().enumerate() {
        let [fastest, change] = own[index];
        let ends = [squares[index], squares[index + 1]];
        if change.is_infinite() {
            // Nothing moves, so it only takes its time.
            plan.phases.push(JointPhase {
                leg: index,
                share: 1.0,
                speeds: [1.0; 2],
                accelerations: [0.0; 2],
                seconds: leg.seconds,
            });
            continue;
        }
        // Where both slopes meet, unless the limit comes first.
        let peak = (0.5 * (ends[0] + ends[1] + gain(index))).min(fastest * fastest);
        let peak = peak.max(ends[0]).max(ends[1]);
        let [start, end] = ends.map(f64::sqrt);
        let top = peak.sqrt();
        let slope = |square: f64| ((peak - square) / gain(index)).max(0.0);
        let (up, down) = (slope(ends[0]), slope(ends[1]));
        let phases = [
            (up, [start, top]),
            ((1.0 - up - down).max(0.0), [top, top]),
            (down, [top, end]),
        ];
        for (share, speeds) in phases {
            if share <= 0.0 {
                continue;
            }
            let seconds = share * leg.seconds * 2.0 / (speeds[0] + speeds[1]);
            plan.phases.push(JointPhase {
                leg: index,
                share,
                speeds,
                accelerations: [(speeds[1] - speeds[0]) / seconds; 2],
                seconds,
            });
        }
    }
    let mut jerk_use = 0.0;
    if is_smooth {
        (plan.phases, jerk_use) = smoothed(legs, &own, &plan.phases, limits);
    }
    plan.certificate = certify(legs, &corners, &plan.phases, limits);
    plan.certificate.jerk_use = jerk_use;
    Some(plan)
}

/// The same phases, but with gradual changes of the acceleration, and how much of the jerk they use.
fn smoothed(
    legs: &[JointLeg],
    own: &[[f64; 2]],
    phases: &[JointPhase],
    limits: &JointLimits,
) -> (Vec<JointPhase>, f64) {
    let mut smooth = Vec::with_capacity(2 * phases.len());
    let mut jerk_use = 0.0_f64;
    let is_moving = |phase: &JointPhase| own[phase.leg][1].is_finite();
    for run in phases.chunk_by(|a, b| is_moving(a) && is_moving(b)) {
        if !is_moving(&run[0]) {
            smooth.extend_from_slice(run);
            continue;
        }
        let ceilings = run.iter().map(|phase| Ceiling {
            length: phase.share * legs[phase.leg].seconds,
            speeds: phase.speeds,
            acceleration: own[phase.leg][1],
            jerk: legs[phase.leg].jerk(limits),
        });
        let ceilings: Vec<Ceiling> = ceilings.collect();
        smooth.extend(smooth::smoothed(&ceilings).iter().map(|piece| {
            let leg = run[piece.ceiling].leg;
            jerk_use = jerk_use.max(piece.jerk / legs[leg].jerk(limits));
            JointPhase {
                leg,
                share: piece.length / legs[leg].seconds,
                speeds: piece.speeds,
                accelerations: piece.accelerations,
                seconds: smooth::duration(piece.length, piece.speeds, piece.accelerations),
            }
        }));
    }
    (smooth, jerk_use)
}

/// What the finished plan really uses.
fn certify(
    legs: &[JointLeg],
    corners: &[Corner],
    phases: &[JointPhase],
    limits: &JointLimits,
) -> Certificate {
    let mut certificate = Certificate::default();
    let mut before: Option<&JointPhase> = None;
    for phase in phases {
        let speeds = legs[phase.leg].speeds();
        let [start, end] = phase.speeds;
        let [first, last] = phase.accelerations;
        let change = first.abs().max(last.abs());
        for (axis, own) in speeds.into_iter().enumerate() {
            let speed = own.abs() * start.max(end) / limits.speed[axis];
            certificate.speed_use = certificate.speed_use.max(speed);
            // A corner may come at the same time as a change of the speed.
            let corner = [phase.leg.checked_sub(1), Some(phase.leg)]
                .into_iter()
                .flatten();
            let corner = corner.filter_map(|index| corners.get(index));
            let corner = corner.map(|corner| if corner.half > 0.0 { CORNER } else { 0.0 });
            let corner = corner.fold(0.0, f64::max);
            let used = own.abs() * change / limits.acceleration[axis] + corner;
            certificate.acceleration_use = certificate.acceleration_use.max(used);
        }
        if let Some(before) = before
            && before.leg != phase.leg
        {
            let square = start * start;
            let off = corners[before.leg].off * square;
            certificate.deviation = certificate.deviation.max(off);
        }
        before = Some(phase);
    }
    certificate
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    fn limits() -> JointLimits {
        JointLimits {
            speed: [100.0, 100.0, 50.0, 1.0, 4.0],
            acceleration: [500.0, 500.0, 200.0, 10.0, 20.0],
            jerk: [f64::INFINITY; AXES],
            deviation: 0.02,
        }
    }

    fn leg(way: [f64; AXES], seconds: f64) -> JointLeg {
        JointLeg {
            way,
            seconds,
            far: 40.0,
        }
    }

    fn time(plan: &JointPlan) -> f64 {
        plan.phases.iter().map(|phase| phase.seconds).sum()
    }

    #[test]
    fn the_slowest_axis_decides() {
        // The first rotary axis needs 2 s at its highest speed, and 0.2 s more to start and to stop with half of
        // its acceleration.
        let plan = plan_joints(&[leg([10.0, 0.0, 0.0, 2.0, 0.0], 0.5)], &limits()).unwrap();
        assert!((time(&plan) - 2.2).abs() < 1e-9, "{}", time(&plan));
        assert!((plan.certificate.speed_use - 1.0).abs() < 1e-9);
        assert_eq!(plan.phases.len(), 3);
        // A slow one takes the time that was requested, and what it needs to start and to stop.
        let plan = plan_joints(&[leg([10.0, 0.0, 0.0, 0.1, 0.0], 5.0)], &limits()).unwrap();
        assert!((time(&plan) - 5.0).abs() < 0.02);
    }

    #[test]
    fn a_limited_jerk_stands_where_nothing_moves() {
        let limits = JointLimits {
            jerk: [5000.0, 5000.0, 5000.0, 100.0, 100.0],
            ..limits()
        };
        // 0.5 s, 0.04 s to reach 10 mm/s with half of the acceleration, and 0.05 s until that is there.
        let one = leg([5.0, 0.0, 0.0, 0.0, 0.0], 0.5);
        let plan = plan_joints(&[one], &limits).unwrap();
        assert!(
            (time(&plan) - 0.5 - 2.0 * (0.002_f64).sqrt()).abs() < 1e-6,
            "{}",
            time(&plan)
        );
        let plan = plan_joints(&[one, leg([0.0; 5], 3.0), one], &limits).unwrap();
        assert!(
            (time(&plan) - 4.0 - 4.0 * (0.002_f64).sqrt()).abs() < 1e-6,
            "{}",
            time(&plan)
        );
    }

    #[test]
    fn a_steady_turn_does_not_stop() {
        let one = leg([0.0, 0.0, 0.0, 0.0, 0.05], 0.05);
        let plan = plan_joints(&[one; 100], &limits()).unwrap();
        assert!((time(&plan) - 5.1).abs() < 0.01, "{}", time(&plan));
        assert_eq!(plan.certificate.deviation, 0.0);
        // Going back is a corner in which it nearly stops.
        let back = leg([0.0, 0.0, 0.0, 0.0, -0.05], 0.05);
        let there: Vec<JointLeg> = [one; 50].into_iter().chain([back; 50]).collect();
        let plan = plan_joints(&there, &limits()).unwrap();
        assert!(time(&plan) > 5.15);
        assert!((plan.certificate.deviation - 0.02).abs() < 1e-9);
    }

    #[test]
    fn impossible_values_are_refused() {
        let good = leg([1.0; 5], 1.0);
        assert!(plan_joints(&[good], &limits()).is_some());
        assert_eq!(plan_joints(&[], &limits()), Some(JointPlan::default()));
        assert_eq!(plan_joints(&[leg([1.0; 5], 0.0)], &limits()), None);
        assert_eq!(plan_joints(&[leg([f64::NAN; 5], 1.0)], &limits()), None);
        let still = JointLimits {
            speed: [0.0; 5],
            ..limits()
        };
        assert_eq!(plan_joints(&[good], &still), None);
        // Nothing moves, but time passes.
        assert_eq!(
            time(&plan_joints(&[leg([0.0; 5], 3.0)], &limits()).unwrap()),
            3.0
        );
    }

    proptest! {
        /// Moves the axes in small steps of time, with the jumps spread as the certificate says, and compares
        /// with the limits.
        #[test]
        fn the_axes_keep_their_limits(
            ways in proptest::collection::vec(
                (proptest::array::uniform5(-1.0..1.0_f64), 0.01..0.5_f64), 1..20),
            jerk in proptest::option::of(500.0..100_000.0_f64),
        ) {
            let legs: Vec<JointLeg> = ways
                .iter()
                .map(|([x, y, z, a, c], seconds)| {
                    leg([10.0 * x, 10.0 * y, 5.0 * z, 0.3 * a, c * 1.0], *seconds)
                })
                .collect();
            let limits = JointLimits { jerk: jerk.map_or([f64::INFINITY; AXES], |jerk| {
                [jerk, jerk, jerk, f64::INFINITY, jerk / 50.0]
            }), ..limits() };
            let plan = plan_joints(&legs, &limits).unwrap();
            let certificate = plan.certificate;
            prop_assert!(certificate.jerk_use <= 1.0 + 1e-4, "{certificate:?}");
            prop_assert!(certificate.deviation <= limits.deviation * (1.0 + 1e-9));
            prop_assert!(certificate.speed_use <= 1.0 + 1e-9);
            prop_assert!(certificate.acceleration_use <= 1.0 + 1e-6, "{certificate:?}");
            // Each movement is complete, and the speed never jumps.
            let mut shares = vec![0.0; legs.len()];
            let (mut speed, mut acceleration) = (0.0, 0.0);
            for phase in &plan.phases {
                shares[phase.leg] += phase.share;
                if legs[phase.leg].way == [0.0; AXES] {
                    // It only waits.
                    (speed, acceleration) = (phase.speeds[1], 0.0);
                    continue;
                }
                prop_assert!((phase.speeds[0] - speed).abs() < 1e-6 || speed == 1.0);
                speed = phase.speeds[1];
                let average = f64::midpoint(phase.speeds[0], phase.speeds[1])
                    + phase.seconds * (phase.accelerations[0] - phase.accelerations[1]) / 12.0;
                let done = average * phase.seconds / legs[phase.leg].seconds;
                if jerk.is_some() {
                    prop_assert!((phase.accelerations[0] - acceleration).abs() < 1e-3);
                    acceleration = phase.accelerations[1];
                }
                prop_assert!((done - phase.share).abs() < 1e-9);
            }
            prop_assert!(speed < 1e-6);
            prop_assert!(shares.iter().all(|share| (share - 1.0).abs() < 1e-9));
            // The corners, from the definition: the jump of each axis over the time that it has.
            for (index, pair) in legs.windows(2).enumerate() {
                let at = plan.phases.iter().find(|phase| phase.leg == index + 1);
                let share = at.unwrap().speeds[0];
                let half = pair[0].corner(&pair[1], &limits).half * share;
                prop_assert!(half <= 0.5 * pair[0].seconds.min(pair[1].seconds) / share.max(1e-12) + 1e-9);
                for axis in 0..AXES {
                    let jump = pair[1].way[axis] / pair[1].seconds - pair[0].way[axis] / pair[0].seconds;
                    let jump = (jump * share).abs();
                    prop_assert!(jump <= 2.0 * half * CORNER * limits.acceleration[axis] + 1e-9);
                }
            }
        }
    }
}
