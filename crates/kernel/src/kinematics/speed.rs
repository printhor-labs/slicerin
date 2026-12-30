//! Speed along a path of curves.

use thiserror::Error;

use super::smooth::{self, Ceiling};
use super::stretch::{self, Stretch};
use crate::geometry::{Curve, Curve3};
use crate::numeric::{Field, Interval};
use crate::primitives::Vec3;

/// Part of the acceleration that rounds a corner. The rest is for the path itself, which
/// may brake or turn at the same time.
const CORNER_SHARE: f64 = 0.5;

/// Differences of direction up to this come from rounding, so they are not treated as
/// corners. They get their own small share of the acceleration.
const TANGENT: f64 = 1e-9;
const TANGENT_SHARE: f64 = 1e-6;

/// Part of the acceleration that turning may use, so that some is left to change the
/// speed.
const TURNING_SHARE: f64 = 0.75;

/// Part of each limit that the path may use. It leaves room for the shares of two tangent
/// joints and for rounding.
const PATH_SHARE: f64 = 1.0 - 4.0 * TANGENT_SHARE;

/// Part of the deviation for curves replaced by their chord, next to a cusp.
const FLAT_SHARE: f64 = 0.1;

/// Parts of a curve between two corners: both ends and what is between them. Room for them is
/// reserved at once, because a growing list needs up to three times its memory for a moment.
const PARTS: usize = 3;

/// What a machine can do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionLimits {
    /// Largest speed of each axis, in mm/s.
    pub speed: Vec3,
    /// Largest acceleration of each axis, in mm/s².
    pub acceleration: Vec3,
    /// Largest change of the acceleration of each axis, in mm/s³, where the tool changes its speed along the path.
    /// Infinite where there is no such limit: then the acceleration may jump. As in the machines that have one, it
    /// does not count the turns of the path and its corners.
    pub jerk: Vec3,
    /// How far the tool may leave the path to round a corner, in mm. Without it, the tool
    /// would have to stop at each one.
    pub deviation: f64,
}

/// A curve to follow and the speed requested for it.
#[derive(Debug, Clone, Copy)]
pub struct Leg<'a> {
    /// The curve.
    pub curve: &'a Curve3,
    /// Speed along the curve, in mm/s, if the limits allow it.
    pub speed: f64,
}

/// Part of a path with constant acceleration, or with a constant jerk if that is limited.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Phase {
    /// Position of the curve in the path.
    pub leg: usize,
    /// Length, in mm.
    pub length: f64,
    /// Speed at the start, in mm/s.
    pub start_speed: f64,
    /// Speed at the end, in mm/s.
    pub end_speed: f64,
    /// Change of the speed at the start, in mm/s². Negative when braking.
    pub start_acceleration: f64,
    /// Change of the speed at the end, in mm/s².
    pub end_acceleration: f64,
}

/// How fast to follow a path from rest to rest.
#[derive(Debug, Clone, PartialEq)]
pub struct SpeedPlan {
    /// The parts, in order.
    pub phases: Vec<Phase>,
    /// Bounds of what the motion needs.
    pub certificate: Certificate,
}

/// Proven bounds of a motion, calculated with intervals from the finished plan.
///
/// They describe the ideal motion of this plan. Next to a cusp it follows short chords in place
/// of the curve, and the deviation includes their distance. The bounds do not include the
/// rounding of the coordinates to `f64`, nor what the controller of a machine does with it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Certificate {
    /// The tool is never further than this from the path, in mm.
    pub deviation: f64,
    /// Largest distance between the end of a curve and the start of the next one, in mm.
    /// The bounds hold as if they were joined.
    pub gap: f64,
    /// Largest speed of an axis, as a fraction of its limit.
    pub speed_use: f64,
    /// Largest acceleration of an axis, as a fraction of its limit.
    pub acceleration_use: f64,
    /// Largest jerk of an axis along the path, as a fraction of its limit. Zero without a limit.
    pub jerk_use: f64,
}

/// Why no speed can be planned.
#[derive(Debug, Clone, Copy, PartialEq, Error)]
pub enum KinematicsError {
    /// A limit is zero, negative or not finite.
    #[error("the largest {name} must be positive and finite, but it is {value}")]
    InvalidLimit {
        /// What it limits.
        name: &'static str,
        /// The value.
        value: f64,
    },
    /// The requested speed is zero, negative or not finite.
    #[error("the speed of curve {leg} must be positive and finite, but it is {speed} mm/s")]
    InvalidSpeed {
        /// Position of the curve in the path.
        leg: usize,
        /// The speed.
        speed: f64,
    },
    /// A curve has coordinates that are not finite.
    #[error("curve {leg} is not finite")]
    NotFinite {
        /// Position of the curve in the path.
        leg: usize,
    },
    /// A curve does not start where the previous one ends.
    #[error("curve {leg} starts {distance} mm away from the end of the previous one")]
    Gap {
        /// Position of the curve in the path.
        leg: usize,
        /// Size of the gap, in mm.
        distance: f64,
    },
}

impl Phase {
    /// Time that it takes, in seconds. With a constant acceleration, it is the length divided by the average speed.
    /// Otherwise the length is `T (v₀ + v₁) / 2 + T² (a₀ - a₁) / 12`.
    ///
    /// # References
    ///
    /// - [Equations of motion](https://en.wikipedia.org/wiki/Equations_of_motion#Uniform_acceleration)
    pub fn duration(&self) -> f64 {
        smooth::duration(
            self.length,
            [self.start_speed, self.end_speed],
            [self.start_acceleration, self.end_acceleration],
        )
    }
}

impl SpeedPlan {
    /// Time from start to end, in seconds.
    pub fn duration(&self) -> f64 {
        self.phases.iter().map(Phase::duration).sum()
    }
}

impl MotionLimits {
    /// A [`jerk`](Self::jerk) without limit.
    pub const ANY_JERK: Vec3 = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);

    /// Checks that all limits are positive and finite.
    pub fn validate(&self) -> Result<(), KinematicsError> {
        let (v, a) = (self.speed, self.acceleration);
        let limits = [
            ("speed of X", v.x),
            ("speed of Y", v.y),
            ("speed of Z", v.z),
            ("acceleration of X", a.x),
            ("acceleration of Y", a.y),
            ("acceleration of Z", a.z),
            ("deviation", self.deviation),
        ];
        for (name, value) in limits {
            if !(value.is_finite() && value > 0.0) {
                return Err(KinematicsError::InvalidLimit { name, value });
            }
        }
        let j = self.jerk;
        for (name, value) in [("jerk of X", j.x), ("jerk of Y", j.y), ("jerk of Z", j.z)] {
            if value.is_nan() || value <= 0.0 {
                return Err(KinematicsError::InvalidLimit { name, value });
            }
        }
        Ok(())
    }
}

/// The fastest way to follow a path from rest to rest, for limits that are constant along
/// each part of it.
///
/// Curves may be up to `max_gap` mm apart.
///
/// 1. Curves are divided into stretches with bounds of their direction `d` and curvature
///    `k`. On each axis, following the path at speed `v` with a change of speed `a` takes
///    the acceleration `d a + k v²`. So every stretch gets a largest `v` and `a`.
/// 2. At a corner the velocity would jump by `J`. The jump is spread over a time `2h`
///    around it, which takes the acceleration `J / 2h` and leaves the path by `‖J‖ h / 4`.
///    So every corner gets a largest speed too. These are the parabolic blends of Taylor,
///    added to any motion along the path instead of joining straight lines at constant
///    speed.
/// 3. `v²` changes by at most `2a` per millimetre. A pass from the end to the start and
///    another from the start to the end lower it where the tool could not brake or
///    accelerate in time. Within a stretch, it accelerates, keeps the speed and brakes.
/// 4. If the jerk is limited, these speeds are only a ceiling. Below it, the speed changes with ramps in the shape
///    of an S, each over as many stretches as possible, so the acceleration does not stop at every short curve.
///
/// Step 3 follows the time-optimal methods for given paths since Bobrow et al. The bounds
/// of a whole stretch are used, where the reachability analysis of Pham and Pham checks
/// the exact limits at a grid of points. That is a little slower, because the largest
/// values of `d` and `k` may not coincide, but the limits are also proven between points.
///
/// # References
///
/// - R. H. Taylor (1979), *Planning and Execution of Straight Line Manipulator
///   Trajectories*, [doi:10.1147/rd.234.0424](https://doi.org/10.1147/rd.234.0424)
/// - J. E. Bobrow, S. Dubowsky and J. S. Gibson (1985), *Time-Optimal Control of Robotic
///   Manipulators Along Specified Paths*,
///   [doi:10.1177/027836498500400301](https://doi.org/10.1177/027836498500400301)
/// - T. Kunz and M. Stilman (2012), *Time-Optimal Trajectory Generation for Path Following
///   with Bounded Acceleration and Velocity*,
///   [doi:10.15607/RSS.2012.VIII.027](https://doi.org/10.15607/RSS.2012.VIII.027)
/// - H. Pham and Q.-C. Pham (2018), *A New Approach to Time-Optimal Path Parameterization
///   Based on Reachability Analysis*,
///   [doi:10.1109/TRO.2018.2819195](https://doi.org/10.1109/TRO.2018.2819195)
pub fn plan_speed(
    legs: &[Leg],
    limits: &MotionLimits,
    max_gap: f64,
) -> Result<SpeedPlan, KinematicsError> {
    limits.validate()?;
    let gap = check(legs, max_gap)?;

    let requested = limits;
    let limits = Limits::new(limits);
    let mut cutter = Cutter::new(&limits, legs.len());
    let mut stretches = Vec::new();
    let mut flattened = 0.0_f64;
    for (index, leg) in legs.iter().enumerate() {
        let flat = FLAT_SHARE * requested.deviation;
        flattened = flattened.max(stretch::divide(index, leg.curve, flat, &mut stretches));
        for stretch in stretches.drain(..) {
            cutter.add(stretch, leg.speed);
        }
    }
    let (parts, joints) = cutter.finish();

    let mut nodes = squared_speeds(&parts, &joints);
    let mut certificate = Certificate {
        deviation: flattened,
        gap,
        ..Certificate::default()
    };
    let mut phases = Vec::new();
    if limits.jerk == [f64::INFINITY; 3] {
        // There are millions of them, and growing would need the memory for two copies at a time.
        let counts = parts.iter().enumerate();
        let counts =
            counts.map(|(index, part)| part.phases(nodes[index], nodes[index + 1]).count());
        phases.reserve_exact(counts.sum());
        for (index, part) in parts.iter().enumerate() {
            for phase in part.phases(nodes[index], nodes[index + 1]) {
                certificate.add_phase(part, &phase, 0.0, &limits);
                phases.push(phase);
            }
        }
    } else {
        let mut ceilings = Vec::with_capacity(parts.len());
        for (index, part) in parts.iter().enumerate() {
            let phases = part.phases(nodes[index], nodes[index + 1]);
            ceilings.extend(phases.map(|phase| Ceiling {
                length: phase.length,
                speeds: [phase.start_speed, phase.end_speed],
                acceleration: part.acceleration,
                jerk: part.jerk,
            }));
        }
        let pieces = smooth::smoothed(&ceilings);
        phases.reserve_exact(pieces.len());
        let mut pieces = pieces.into_iter().peekable();
        let (mut ceiling, mut start) = (0, nodes[0]);
        for (index, part) in parts.iter().enumerate() {
            ceiling += part.phases(start, nodes[index + 1]).count();
            start = nodes[index + 1];
            while let Some(piece) = pieces.next_if(|piece| piece.ceiling < ceiling) {
                let phase = Phase {
                    leg: part.leg,
                    length: piece.length,
                    start_speed: piece.speeds[0],
                    end_speed: piece.speeds[1],
                    start_acceleration: piece.accelerations[0],
                    end_acceleration: piece.accelerations[1],
                };
                certificate.add_phase(part, &phase, piece.jerk, &limits);
                nodes[index + 1] = piece.speeds[1] * piece.speeds[1];
                phases.push(phase);
            }
        }
    }
    let mut corner = 0.0_f64;
    for (joint, speed) in joints.iter().zip(&nodes[1..]) {
        corner = corner.max(certificate.add_joint(joint, speed.sqrt(), &limits));
    }
    certificate.deviation = (certificate.deviation + corner).next_up();
    Ok(SpeedPlan {
        phases,
        certificate,
    })
}

/// Checks the path and returns its largest gap.
fn check(legs: &[Leg], max_gap: f64) -> Result<f64, KinematicsError> {
    for (index, leg) in legs.iter().enumerate() {
        let speed = leg.speed;
        if !(speed.is_finite() && speed > 0.0) {
            return Err(KinematicsError::InvalidSpeed { leg: index, speed });
        }
        if !leg.curve.is_finite() {
            return Err(KinematicsError::NotFinite { leg: index });
        }
    }
    let mut largest = 0.0_f64;
    for (index, pair) in legs.windows(2).enumerate() {
        let distance = pair[0].curve.end().distance(pair[1].curve.start());
        if distance > max_gap {
            return Err(KinematicsError::Gap {
                leg: index + 1,
                distance,
            });
        }
        largest = largest.max(distance);
    }
    Ok(largest)
}

/// The limits, with one value per axis.
struct Limits {
    speed: [f64; 3],
    acceleration: [f64; 3],
    jerk: [f64; 3],
    /// Length of the vector with the largest acceleration of all axes.
    total_acceleration: f64,
    /// Deviation allowed at corners.
    corner: f64,
}

impl Limits {
    fn new(limits: &MotionLimits) -> Self {
        let (v, a, j) = (limits.speed, limits.acceleration, limits.jerk);
        Self {
            speed: [v.x, v.y, v.z],
            acceleration: [a.x, a.y, a.z],
            jerk: [j.x, j.y, j.z],
            total_acceleration: a.norm(),
            corner: limits.deviation * (1.0 - FLAT_SHARE) * PATH_SHARE,
        }
    }
}

/// The smallest value over the three axes.
fn smallest(value: impl Fn(usize) -> f64) -> f64 {
    value(0).min(value(1)).min(value(2))
}

/// The largest value over the three axes.
fn largest(value: impl Fn(usize) -> f64) -> f64 {
    value(0).max(value(1)).max(value(2))
}

/// Where two stretches meet.
#[derive(Debug, Clone, Copy)]
struct Joint {
    /// Largest change of the unit tangent, on each axis.
    turn: [f64; 3],
    /// Largest component of the unit tangent on either side, on each axis.
    direction: [f64; 3],
    /// Part of the acceleration that makes the change.
    share: f64,
    /// Half of the time over which the change is spread, divided by the speed.
    time: f64,
    /// Largest square of the speed.
    limit: f64,
}

impl Joint {
    /// With the speed `v` and the change of the unit tangent `t`, the jump is `v t`. On
    /// each axis, it takes `v t / 2h` of the acceleration, so `h` is proportional to `v`.
    fn new(before: &Stretch, after: &Stretch, limits: &Limits) -> Self {
        let (from, to) = (before.ends[1], after.ends[0]);
        let turn = if after.is_smooth {
            [0.0; 3]
        } else {
            std::array::from_fn(|i| to[i].minus(&from[i]).magnitude())
        };
        let direction = std::array::from_fn(|i| from[i].magnitude().max(to[i].magnitude()));
        let share = if largest(|i| turn[i]) <= TANGENT {
            TANGENT_SHARE
        } else {
            CORNER_SHARE
        };
        let time = largest(|i| turn[i] / (2.0 * share * limits.acceleration[i]));
        let mut joint = Self {
            turn,
            direction,
            share,
            time,
            limit: f64::INFINITY,
        };
        if time > 0.0 {
            let deviation = 4.0 * limits.corner / (joint.turn_norm() * time);
            let axis =
                smallest(|i| limits.speed[i] / (direction[i] + limits.acceleration[i] * time))
                    * PATH_SHARE;
            let room = before.length.min(after.length) / 2.0;
            let reach = room / joint.reach(limits);
            joint.limit = deviation.min(axis * axis).min(reach);
        }
        joint
    }

    fn turn_norm(&self) -> f64 {
        let [x, y, z] = self.turn;
        Vec3::new(x, y, z).norm().next_up()
    }

    /// The longest way that the tool can go in the time `h = time · v`, divided by `v²`.
    ///
    /// It is `v h + a h² / 2` if the speed increases as much as possible.
    fn reach(&self, limits: &Limits) -> f64 {
        self.time * (1.0 + limits.total_acceleration * self.time / 2.0)
    }

    fn is_corner(&self) -> bool {
        self.share == CORNER_SHARE
    }
}

/// A stretch, or the end of one next to a corner, with constant limits.
struct Part {
    leg: usize,
    length: f64,
    shortest: f64,
    direction: [f64; 3],
    curvature: [f64; 3],
    /// Part of the acceleration that a corner may take at the same time.
    corner_share: f64,
    /// Largest square of the speed.
    limit: f64,
    /// Largest change of the speed.
    acceleration: f64,
    /// Largest change of the acceleration.
    jerk: f64,
}

impl Part {
    fn new(stretch: &Stretch, length: f64, corner_share: f64, speed: f64, limits: &Limits) -> Self {
        let (d, k) = (stretch.direction, stretch.curvature);
        let available = |i: usize| limits.acceleration[i] * (PATH_SHARE - corner_share);
        let axis = smallest(|i| limits.speed[i] * PATH_SHARE / d[i]);
        let turning = smallest(|i| TURNING_SHARE * available(i) / k[i]);
        let limit = (speed * speed).min(axis * axis).min(turning);
        // The length may be overestimated, and then the change would be faster.
        let acceleration = smallest(|i| (available(i) - k[i] * limit) / d[i]) * stretch.shortest;
        let jerk = smallest(|i| limits.jerk[i] * PATH_SHARE / d[i]) * stretch.shortest;
        Self {
            leg: stretch.leg,
            length,
            shortest: stretch.shortest,
            direction: d,
            curvature: k,
            corner_share,
            limit,
            acceleration,
            jerk,
        }
    }

    /// Accelerates, keeps the speed and brakes, given the squares of the speeds at both
    /// ends. Parts without length are left out.
    ///
    /// # References
    ///
    /// - [Equations of motion](https://en.wikipedia.org/wiki/Equations_of_motion#Uniform_acceleration)
    fn phases(&self, start: f64, end: f64) -> impl Iterator<Item = Phase> {
        let a = self.acceleration;
        let highest = f64::midpoint(start, end) + a * self.length;
        let top = self.limit.min(highest).max(start).max(end);
        let (up, down) = ((top - start) / (2.0 * a), (top - end) / (2.0 * a));
        let phase = |length: f64, start: f64, end: f64, acceleration: f64| Phase {
            leg: self.leg,
            length,
            start_speed: start.sqrt(),
            end_speed: end.sqrt(),
            start_acceleration: acceleration,
            end_acceleration: acceleration,
        };
        [
            phase(up, start, top, a),
            phase(self.length - up - down, top, top, 0.0),
            phase(down, top, end, -a),
        ]
        .into_iter()
        .filter(|phase| phase.length > 0.0)
    }
}

/// Separates the ends of stretches where a corner takes part of the acceleration.
///
/// A print without stops has millions of stretches, so only the last one is kept.
struct Cutter<'a> {
    limits: &'a Limits,
    /// The last stretch with its speed, which waits for the next one.
    last: Option<(Stretch, f64)>,
    /// Where the last stretch starts.
    before: Option<Joint>,
    parts: Vec<Part>,
    /// Between each two parts.
    joints: Vec<Joint>,
}

impl<'a> Cutter<'a> {
    fn new(limits: &'a Limits, count: usize) -> Self {
        Self {
            limits,
            last: None,
            before: None,
            parts: Vec::with_capacity(PARTS * count),
            joints: Vec::with_capacity(PARTS * count),
        }
    }

    fn add(&mut self, stretch: Stretch, speed: f64) {
        if let Some((last, last_speed)) = self.last.replace((stretch, speed)) {
            let joint = Joint::new(&last, &stretch, self.limits);
            self.cut(&last, last_speed, Some(joint));
            self.joints.push(joint);
            self.before = Some(joint);
        }
    }

    fn finish(mut self) -> (Vec<Part>, Vec<Joint>) {
        if let Some((last, speed)) = self.last.take() {
            self.cut(&last, speed, None);
        }
        // Few stretches need all the parts for which there is room.
        self.parts.shrink_to_fit();
        self.joints.shrink_to_fit();
        (self.parts, self.joints)
    }

    /// Adds the parts of a stretch, given where it ends.
    fn cut(&mut self, stretch: &Stretch, speed: f64, after: Option<Joint>) {
        let inside = Joint {
            turn: [0.0; 3],
            direction: [0.0; 3],
            share: 0.0,
            time: 0.0,
            limit: f64::INFINITY,
        };
        let near = |joint: Option<Joint>| {
            let joint = joint.filter(Joint::is_corner);
            joint.map_or(0.0, |joint| joint.limit * joint.reach(self.limits))
        };
        let (first, last) = (near(self.before), near(after));
        let middle = (stretch.length - first - last).max(0.0);
        let lengths = [(first, CORNER_SHARE), (middle, 0.0), (last, CORNER_SHARE)];
        let lengths = lengths.into_iter().filter(|(length, _)| *length > 0.0);
        for (count, (length, share)) in lengths.enumerate() {
            if count > 0 {
                self.joints.push(inside);
            }
            let part = Part::new(stretch, length, share, speed, self.limits);
            self.parts.push(part);
        }
    }
}

/// The largest squares of the speed at both ends of each part, starting and ending at
/// rest: `v² ≤ v₀² + 2 a s` in both directions.
///
/// # References
///
/// - [Equations of motion](https://en.wikipedia.org/wiki/Equations_of_motion#Uniform_acceleration)
fn squared_speeds(parts: &[Part], joints: &[Joint]) -> Vec<f64> {
    let mut nodes = vec![0.0; parts.len() + 1];
    for index in (1..parts.len()).rev() {
        let (before, after) = (&parts[index - 1], &parts[index]);
        let reachable = nodes[index + 1] + 2.0 * after.acceleration * after.length;
        let limit = joints[index - 1].limit.min(before.limit).min(after.limit);
        nodes[index] = limit.min(reachable);
    }
    for index in 1..parts.len() {
        let before = &parts[index - 1];
        let reachable = nodes[index - 1] + 2.0 * before.acceleration * before.length;
        nodes[index] = nodes[index].min(reachable);
    }
    nodes
}

impl Certificate {
    /// The bounds of two motions together.
    pub fn combined(self, other: Self) -> Self {
        Self {
            deviation: self.deviation.max(other.deviation),
            gap: self.gap.max(other.gap),
            speed_use: self.speed_use.max(other.speed_use),
            acceleration_use: self.acceleration_use.max(other.acceleration_use),
            jerk_use: self.jerk_use.max(other.jerk_use),
        }
    }

    /// The path needs `d a + k v²` on each axis. Next to a corner, or to joints that are
    /// almost tangent, their share is added. With a constant jerk, both the speed and the
    /// acceleration are largest at an end of the phase.
    fn add_phase(&mut self, part: &Part, phase: &Phase, jerk: f64, limits: &Limits) {
        let fastest = Interval::point(phase.start_speed.max(phase.end_speed));
        let change = phase
            .start_acceleration
            .abs()
            .max(phase.end_acceleration.abs());
        let change = Interval::point(change).over(&Interval::point(part.shortest));
        let jerk = Interval::point(jerk).over(&Interval::point(part.shortest));
        let shares = Interval::point(part.corner_share).plus(&Interval::point(2.0 * TANGENT_SHARE));
        for i in 0..3 {
            let direction = Interval::point(part.direction[i]);
            let speed = direction.times(&fastest);
            let turning = Interval::point(part.curvature[i]).times(&fastest.times(&fastest));
            let needed = direction.times(&change).plus(&turning);
            let used = needed
                .over(&Interval::point(limits.acceleration[i]))
                .plus(&shares);
            let speed_used = speed.over(&Interval::point(limits.speed[i]));
            self.acceleration_use = self.acceleration_use.max(used.high());
            self.speed_use = self.speed_use.max(speed_used.high());
            if limits.jerk[i].is_finite() {
                let used = direction
                    .times(&jerk)
                    .over(&Interval::point(limits.jerk[i]));
                self.jerk_use = self.jerk_use.max(used.high());
            }
        }
    }

    /// While a corner is rounded, the velocity is between those before and after it, plus
    /// what the path adds in that time. Returns the deviation, `‖J‖ h / 4`.
    fn add_joint(&mut self, joint: &Joint, speed: f64, limits: &Limits) -> f64 {
        if joint.time == 0.0 {
            return 0.0;
        }
        let speed = Interval::point(speed);
        let half_time = Interval::point(joint.time.next_up()).times(&speed);
        for i in 0..3 {
            let change = Interval::point(limits.acceleration[i]).times(&half_time);
            let fastest = Interval::point(joint.direction[i])
                .times(&speed)
                .plus(&change);
            let used = fastest.over(&Interval::point(limits.speed[i]));
            self.speed_use = self.speed_use.max(used.high());
        }
        let jump = Interval::point(joint.turn_norm()).times(&speed);
        jump.times(&half_time).over(&Interval::point(4.0)).high()
    }
}

#[cfg(test)]
mod tests {
    use proptest::{collection::vec, prelude::*};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;
    use crate::{Arc2, Bezier, Curve2, Frame, Line, Point2, Point3};

    const LIMITS: MotionLimits = MotionLimits {
        speed: Vec3::new(200.0, 200.0, 10.0),
        acceleration: Vec3::new(1000.0, 1000.0, 100.0),
        jerk: MotionLimits::ANY_JERK,
        deviation: 0.01,
    };

    fn plan(curves: &[Curve3], speed: f64) -> SpeedPlan {
        plan_with(curves, speed, MotionLimits::ANY_JERK)
    }

    fn plan_with(curves: &[Curve3], speed: f64, jerk: Vec3) -> SpeedPlan {
        let legs: Vec<_> = curves.iter().map(|curve| Leg { curve, speed }).collect();
        let limits = MotionLimits { jerk, ..LIMITS };
        let plan = plan_speed(&legs, &limits, 1e-6).unwrap();
        let certificate = plan.certificate;
        assert!(certificate.jerk_use <= 1.0, "{certificate:?}");
        assert!(certificate.speed_use <= 1.0, "{certificate:?}");
        assert!(certificate.acceleration_use <= 1.0, "{certificate:?}");
        assert!(certificate.deviation <= LIMITS.deviation, "{certificate:?}");
        plan
    }

    fn polyline(points: &[Point3]) -> Vec<Curve3> {
        let pairs = points.windows(2);
        pairs.map(|p| Line::new(p[0], p[1]).into()).collect()
    }

    fn at(x: f64, y: f64) -> Point3 {
        Point3::new(x, y, 0.2)
    }

    #[test]
    fn a_line_accelerates_and_brakes() {
        // 100 mm at 50 mm/s take 2 s, plus 50 ms to reach the speed and to stop.
        let plan = plan(&polyline(&[at(0.0, 0.0), at(100.0, 0.0)]), 50.0);
        assert_eq!(plan.phases.len(), 3);
        assert_close!(plan.duration(), 2.05, 1e-5);
        // 1 mm is too short to reach 200 mm/s: 2 √(1 mm / 1000 mm/s²).
        let short = plan_speed(
            &[Leg {
                curve: &Line::new(at(0.0, 0.0), at(1.0, 0.0)).into(),
                speed: 200.0,
            }],
            &LIMITS,
            1e-6,
        );
        assert_close!(short.unwrap().duration(), 2.0 * 0.001_f64.sqrt(), 1e-5);
    }

    #[test]
    fn a_limited_jerk_takes_the_time_of_the_textbook() {
        let jerk = Vec3::new(20_000.0, 20_000.0, 1000.0);
        // As without it, and the time in which the acceleration grows, 1000 / 20000 s, at both ends.
        let line = polyline(&[at(0.0, 0.0), at(200.0, 0.0)]);
        let plan = plan_with(&line, 100.0, jerk);
        assert_close!(plan.duration(), 2.0 + 0.1 + 0.05, 1e-5);
        assert!(plan.certificate.jerk_use > 0.999);
        // A line of many short pieces does not stop the acceleration at each of them.
        let points: Vec<_> = (0..=1000).map(|i| at(0.2 * f64::from(i), 0.0)).collect();
        let pieces = plan_with(&polyline(&points), 100.0, jerk);
        assert_close!(pieces.duration(), plan.duration(), 1e-3);
        let stuck = MotionLimits {
            jerk: Vec3::new(1.0, 0.0, 1.0),
            ..LIMITS
        };
        assert!(plan_speed(&[], &stuck, 1e-6).is_err());
    }

    #[test]
    fn each_axis_has_its_own_limits() {
        let up = Line::new(Point3::ORIGIN, Point3::new(0.0, 0.0, 10.0));
        // 10 mm at 10 mm/s, plus 0.1 s to reach that speed with 100 mm/s².
        assert_close!(plan(&[up.into()], 200.0).duration(), 1.1, 1e-4);
        // Diagonally, both axes accelerate at once.
        let diagonal = Line::new(at(0.0, 0.0), at(1.0, 1.0));
        let expected = 2.0 * 0.001_f64.sqrt();
        assert_close!(plan(&[diagonal.into()], 200.0).duration(), expected, 1e-5);
    }

    #[test]
    fn corners_are_rounded_within_the_deviation() {
        let plan = plan(
            &polyline(&[at(0.0, 0.0), at(50.0, 0.0), at(50.0, 50.0)]),
            100.0,
        );
        let slowest = plan.phases.iter().rfind(|phase| phase.leg == 0).unwrap();
        // v² = 4 δ / (√2 · 1 / 1000 mm/s²), for 90 % of the deviation.
        let expected = (4.0 * 0.009 * 1000.0 / 2.0_f64.sqrt()).sqrt();
        assert_close!(slowest.end_speed, expected, 1e-3);
        assert!(plan.certificate.deviation > 0.0089);
    }

    #[test]
    fn a_circle_is_limited_by_its_curvature() {
        let circle = Arc2::circle(Point2::ORIGIN, 5.0).unwrap();
        let circle = Curve2::from(circle).lifted(&Frame::WORLD);
        let plan = plan(&[circle], 200.0);
        let fastest = plan
            .phases
            .iter()
            .map(|p| p.start_speed)
            .fold(0.0, f64::max);
        let physical = (1000.0_f64 * 5.0).sqrt();
        assert!(fastest <= physical && fastest > 0.8 * physical, "{fastest}");
    }

    #[test]
    fn tangent_curves_do_not_slow_down() {
        let line = Line::new(Point2::new(-50.0, -5.0), Point2::new(0.0, -5.0));
        let turn = -std::f64::consts::FRAC_PI_2;
        let arc = Arc2::new(Point2::ORIGIN, 5.0, turn, 1.0).unwrap();
        let curves = [Curve2::from(line), arc.into()].map(|c| c.lifted(&Frame::WORLD));
        let plan = plan(&curves, 20.0);
        let joint = plan.phases.iter().rfind(|phase| phase.leg == 0).unwrap();
        assert_close!(joint.end_speed, 20.0, 1e-9);
    }

    #[test]
    fn cusps_and_reversals_take_a_finite_time() {
        let cusp = Bezier::new([at(0.0, 0.0), at(10.0, 10.0), at(0.0, 10.0), at(10.0, 0.0)]);
        let time = plan(&[cusp.into()], 50.0).duration();
        assert!(time > 0.3 && time < 3.0, "{time}");
        let back = polyline(&[at(0.0, 0.0), at(10.0, 0.0), at(0.0, 0.0)]);
        let time = plan(&back, 50.0).duration();
        assert!(time > 0.4 && time < 0.6, "{time}");
    }

    #[test]
    fn curves_without_length_are_skipped() {
        let p = at(1.0, 2.0);
        assert_eq!(plan(&polyline(&[p, p]), 10.0).duration(), 0.0);
        assert_eq!(plan(&[], 10.0).duration(), 0.0);
    }

    #[test]
    fn errors_name_the_problem() {
        let line = Curve3::from(Line::new(at(0.0, 0.0), at(1.0, 0.0)));
        let far = Curve3::from(Line::new(at(2.0, 0.0), at(3.0, 0.0)));
        let leg = |curve, speed| Leg { curve, speed };
        let result = plan_speed(&[leg(&line, 0.0)], &LIMITS, 1e-6);
        assert_eq!(
            result,
            Err(KinematicsError::InvalidSpeed { leg: 0, speed: 0.0 })
        );
        let result = plan_speed(&[leg(&line, 1.0), leg(&far, 1.0)], &LIMITS, 1e-6);
        assert_eq!(
            result,
            Err(KinematicsError::Gap {
                leg: 1,
                distance: 1.0
            })
        );
        let endless = Curve3::from(Line::new(at(0.0, 0.0), at(f64::INFINITY, 0.0)));
        let result = plan_speed(&[leg(&endless, 1.0)], &LIMITS, 1e-6);
        assert_eq!(result, Err(KinematicsError::NotFinite { leg: 0 }));
        let stuck = MotionLimits {
            speed: Vec3::ZERO,
            ..LIMITS
        };
        assert!(plan_speed(&[], &stuck, 1e-6).is_err());
    }

    /// The real motion: the point of the path at each time, plus the correction at the
    /// corners.
    struct Motion<'a> {
        curves: &'a [Curve3],
        plan: SpeedPlan,
        /// Time, jump of the velocity and half of the time to spread it.
        corners: Vec<(f64, Vec3, f64)>,
    }

    impl<'a> Motion<'a> {
        fn new(curves: &'a [Curve3], plan: SpeedPlan) -> Self {
            let mut corners = Vec::new();
            let mut time = 0.0;
            for pair in plan.phases.windows(2) {
                time += pair[0].duration();
                if pair[0].leg != pair[1].leg {
                    let end = curves[pair[0].leg].derivative(1.0).normalized().unwrap();
                    let start = curves[pair[1].leg].derivative(0.0).normalized().unwrap();
                    let jump = (start - end) * pair[1].start_speed;
                    let a = LIMITS.acceleration;
                    let needed = [jump.x / a.x, jump.y / a.y, jump.z / a.z];
                    let half = needed.iter().fold(0.0, |m: f64, x| m.max(x.abs()));
                    corners.push((time, jump, half));
                }
            }
            Self {
                curves,
                plan,
                corners,
            }
        }

        fn on_path(&self, mut time: f64) -> Point3 {
            let mut along = 0.0;
            let mut leg = 0;
            for phase in &self.plan.phases {
                if phase.leg != leg {
                    (leg, along) = (phase.leg, 0.0);
                }
                if time <= phase.duration() {
                    let (start, end) = (phase.start_acceleration, phase.end_acceleration);
                    let bend = (end - start) * time / phase.duration() / 6.0;
                    along += time * (phase.start_speed + time * (start / 2.0 + bend));
                    break;
                }
                along += phase.length;
                time -= phase.duration();
            }
            let curve = &self.curves[leg];
            curve.point(curve.parameter_at_length(along, 1e-10))
        }

        fn position(&self, time: f64) -> Point3 {
            let start = self.on_path(time);
            self.corners.iter().fold(start, |point, &(at, jump, half)| {
                let since = time - at;
                if since.abs() >= half {
                    return point;
                }
                let smooth = (since + half) * (since + half) / (4.0 * half);
                point + jump * (smooth - since.max(0.0))
            })
        }
    }

    proptest! {
        #[test]
        fn the_motion_keeps_its_certificate(
            steps in vec((-20.0..20.0_f64, -20.0..20.0_f64, -1.0..1.0_f64), 2..5),
            bend in vec(proptest::option::of(-1.5..1.5_f64), 4),
            speed in 5.0..150.0_f64,
            jerk in prop_oneof![Just(f64::INFINITY), 1000.0..100_000.0_f64],
        ) {
            let mut points = vec![Point3::ORIGIN];
            for (x, y, z) in steps {
                points.push(points[points.len() - 1] + Vec3::new(x, y, z));
            }
            let chords = points.windows(2).zip(bend);
            let curves: Vec<Curve3> = chords.map(|(p, bend)| match bend {
                None => Line::new(p[0], p[1]).into(),
                Some(bend) => {
                    let along = (p[1] - p[0]) / 3.0;
                    let side = Vec3::new(-along.y, along.x, 0.0) * bend;
                    Bezier::new([p[0], p[0] + along + side, p[1] - along - side, p[1]]).into()
                }
            }).collect();
            let jerks = Vec3::new(jerk, jerk, jerk / 2.0);
            let plan = plan_with(&curves, speed, jerks);
            let certificate = plan.certificate;
            let total = plan.duration();
            if jerk.is_finite() {
                let mut acceleration = 0.0;
                for phase in &plan.phases {
                    let (start, end) = (phase.start_acceleration, phase.end_acceleration);
                    assert_close!(start, acceleration, 1e-3);
                    acceleration = end;
                    // Of the path, which is the fastest of its axes at most.
                    let used = (end - start).abs();
                    prop_assert!(used <= 2.0 * jerk * phase.duration() + 1e-6, "{phase:?}");
                }
                assert_close!(acceleration, 0.0, 1e-1);
            }
            // Where the plan follows a chord, this simulation still follows the curve, so its
            // acceleration is not that of the plan.
            let flat = FLAT_SHARE * LIMITS.deviation;
            let distances = curves.iter().map(|c| stretch::divide(0, c, flat, &mut Vec::new()));
            let has_chords = distances.fold(0.0, f64::max) > 0.0;
            let motion = Motion::new(&curves, plan);

            let h = 1e-4;
            for i in 1..200 {
                let time = f64::from(i) / 200.0 * total;
                let [a, b, c] = [time - h, time, time + h].map(|t| motion.position(t));
                let velocity = (c - a) / (2.0 * h);
                let acceleration = ((c - b) - (b - a)) / (h * h);
                let (v, l) = (velocity, LIMITS.speed);
                for (value, limit) in [(v.x, l.x), (v.y, l.y), (v.z, l.z)] {
                    prop_assert!(value.abs() <= limit * certificate.speed_use + 1e-3);
                }
                let (v, l) = (acceleration, LIMITS.acceleration);
                for (value, limit) in [(v.x, l.x), (v.y, l.y), (v.z, l.z)] {
                    let bound = limit * certificate.acceleration_use + 0.2;
                    let is_kept = has_chords || value.abs() <= bound;
                    prop_assert!(is_kept, "{value} {limit} {certificate:?}");
                }
                let distance = b.distance(motion.on_path(time));
                prop_assert!(distance <= certificate.deviation + 1e-8, "{distance}");
            }
        }

        #[test]
        fn any_curve_can_be_followed(curve in curve3(), speed in 1.0..200.0_f64) {
            let length = curve.length(1e-6);
            let plan = plan(std::slice::from_ref(&curve), speed);
            let planned: f64 = plan.phases.iter().map(|phase| phase.length).sum();
            assert_close!(planned, length, 1e-6 * length + LIMITS.deviation);
            prop_assert!(plan.duration() >= length / speed * (1.0 - 1e-6) - 1e-3);
            for phase in &plan.phases {
                let (from, to) = (phase.start_speed, phase.end_speed);
                let reached = from * from + 2.0 * phase.start_acceleration * phase.length;
                assert_close!(reached, to * to, 1e-6 * speed * speed);
            }
            for pair in plan.phases.windows(2) {
                assert_close!(pair[0].end_speed, pair[1].start_speed, 1e-9);
            }
        }
    }
}
