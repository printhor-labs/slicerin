//! Tables that turn the work and heads that tilt the tool, to reach it from several sides.

use std::f64::consts::{PI, TAU};

use serde::Serialize;

use super::JointLeg;
use crate::primitives::{Affine3, Point3, Rotation3, Vec3};

/// Below this, the sine of the angle between two directions is taken for zero.
const PARALLEL: f64 = 1e-9;

/// How far outside of its limits an angle may be because of rounding, in radians.
const ROUNDING: f64 = 1e-9;

/// An axis about which a machine turns the work.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct RotaryAxis {
    direction: Vec3,
    limits: [f64; 2],
}

/// Rotary axes that carry the work: the first one stands on the machine, and each one carries the
/// next. All of them meet in one point, and the spindle always points along Z.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub enum RotaryTable {
    /// One axis, such as a chuck.
    Single(RotaryAxis),
    /// An axis that tilts the table, and one on it that turns it.
    Double([RotaryAxis; 2]),
}

impl RotaryAxis {
    /// An axis along a direction of any length, with its smallest and largest angle in radians. A
    /// positive angle turns the work counter-clockwise when the axis points at the viewer. `None` if
    /// there is no direction, or no angle.
    pub fn new(direction: Vec3, limits: [f64; 2]) -> Option<Self> {
        let is_possible = limits.iter().all(|limit| limit.is_finite()) && limits[0] <= limits[1];
        let direction = direction.normalized().filter(|_| is_possible)?;
        Some(Self { direction, limits })
    }

    fn turn(&self, angle: f64) -> Rotation3 {
        Rotation3::from_axis_angle(self.direction, angle).unwrap_or(Rotation3::IDENTITY)
    }

    /// The angle nearest to zero that is a whole number of turns from this one and within the limits.
    fn within(&self, angle: f64) -> Option<f64> {
        let [low, high] = self.limits;
        let nearest = angle - TAU * (angle / TAU).round();
        // A half turn may have either sign because of rounding.
        let nearest = if nearest <= ROUNDING - PI {
            nearest + TAU
        } else {
            nearest
        };
        let reachable = [nearest, nearest - TAU, nearest + TAU].into_iter();
        let mut reachable =
            reachable.filter(|angle| (low - ROUNDING..=high + ROUNDING).contains(angle));
        reachable.next().map(|angle| angle.clamp(low, high))
    }

    /// The angle that turns one direction into another one with the same angle to the axis. Zero if
    /// they are parallel to the axis, because then every angle does.
    fn angle_between(&self, from: Vec3, to: Vec3) -> f64 {
        let flat = |vector: Vec3| vector - self.direction * vector.dot(self.direction);
        let (from, to) = (flat(from), flat(to));
        if from.norm().min(to.norm()) < PARALLEL {
            return 0.0;
        }
        libm::atan2(self.direction.dot(from.cross(to)), from.dot(to))
    }
}

impl RotaryTable {
    /// How the work is turned when the axes are at some angles, in radians. The second one is ignored
    /// if there is only one axis.
    ///
    /// The inner axis turns the work first, and the outer one turns both.
    ///
    /// # References
    ///
    /// - C.-H. She and R.-S. Lee (2000), *A Postprocessor Based on the Kinematics Model for General
    ///   Five-Axis Machine Tools*,
    ///   [doi:10.1016/S1526-6125(00)70021-1](https://doi.org/10.1016/S1526-6125(00)70021-1)
    pub fn rotation(&self, angles: [f64; 2]) -> Rotation3 {
        match self {
            Self::Single(axis) => axis.turn(angles[0]),
            Self::Double([outer, inner]) => outer.turn(angles[0]) * inner.turn(angles[1]),
        }
    }

    /// The angles that turn a direction of the work upwards, towards the spindle, the smallest tilt
    /// first. Empty if the machine cannot do it.
    ///
    /// With two axes there are usually two ways. The inner axis has to bring the direction to where
    /// the outer one can lift it: to one of the two directions that have the right angles to both axes.
    ///
    /// Where the direction is parallel to the inner axis, its angle does not matter, so it is zero.
    /// Close to such a singular position a small change of the direction needs a large one of that
    /// angle. This is harmless as long as the axes stand still while the tool cuts.
    ///
    /// # References
    ///
    /// - [Paden–Kahan subproblems](https://en.wikipedia.org/wiki/Paden%E2%80%93Kahan_subproblems)
    /// - K. Sørby (2007), *Inverse kinematics of five-axis machines near singular configurations*,
    ///   [doi:10.1016/j.ijmachtools.2006.03.011](https://doi.org/10.1016/j.ijmachtools.2006.03.011)
    pub fn angles_for(&self, direction: Vec3) -> Vec<[f64; 2]> {
        let Some(direction) = direction.normalized() else {
            return Vec::new();
        };
        let mut found: Vec<[f64; 2]> = Vec::new();
        match self {
            Self::Single(axis) => {
                let is_possible =
                    (direction.dot(axis.direction) - axis.direction.z).abs() < PARALLEL;
                let angle = axis.within(axis.angle_between(direction, Vec3::Z));
                found.extend(angle.filter(|_| is_possible).map(|angle| [angle, 0.0]));
            }
            Self::Double([outer, inner]) => {
                let (u, v) = (outer.direction, inner.direction);
                let across = u.cross(v);
                let sine = across.norm_squared();
                if sine < PARALLEL {
                    return Vec::new();
                }
                // The direction between both turns is `a u + b v ± c (u × v)`.
                let (cosine, p, q) = (u.dot(v), u.z, v.dot(direction));
                let a = (p - cosine * q) / sine;
                let b = (q - cosine * p) / sine;
                let rest = (1.0 - a * a - b * b - 2.0 * a * b * cosine) / sine;
                if rest < -PARALLEL {
                    return Vec::new();
                }
                let c = rest.max(0.0).sqrt();
                for sign in [1.0, -1.0] {
                    let between = u * a + v * b + across * (c * sign);
                    let tilt = outer.within(outer.angle_between(between, Vec3::Z));
                    let turn = inner.within(inner.angle_between(direction, between));
                    if let (Some(tilt), Some(turn)) = (tilt, turn) {
                        let angles = [tilt, turn];
                        let is_known = found.iter().any(|known| {
                            (known[0] - tilt).abs().max((known[1] - turn).abs()) < ROUNDING
                        });
                        if !is_known {
                            found.push(angles);
                        }
                    }
                }
                let size = |angles: &[f64; 2]| {
                    // Rounding must not decide between two ways that are equally short.
                    let round = |angle: f64| (angle.abs() / 1e-6).round();
                    (round(angles[0]), round(angles[1]))
                };
                found.sort_by(|a, b| {
                    let ((a, c), (b, d)) = (size(a), size(b));
                    a.total_cmp(&b).then(c.total_cmp(&d))
                });
            }
        }
        found
    }
}

/// Which axes of a [`RotaryTable`] are not under the work but in the head, and tilt the tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum HeadAxes {
    /// The first one. The second one is a table that stands on the machine.
    First,
    /// All of them. The work stands still.
    All,
}

/// A head that tilts the tool about a pivot.
///
/// Seen from the tool, a head that tilts is the same as a table that turns the other way. So everything is planned in
/// a frame that tilts with the head, in which the tool always points along Z, with the same [`RotaryTable`]. Only
/// where the linear axes have to be is different: they carry the pivot.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct TiltingHead {
    /// The axes that it has.
    pub axes: HeadAxes,
    /// How far the tip of the tool is from the pivot, where the axes of the head meet, in mm.
    pub pivot: f64,
}

impl TiltingHead {
    /// How the frame of the head is turned back, so that the tool stands as in the machine.
    fn tilt(&self, table: &RotaryTable, angles: [f64; 2]) -> Rotation3 {
        let turned = match (self.axes, table) {
            (HeadAxes::First, RotaryTable::Double([outer, _])) => outer.turn(angles[0]),
            (HeadAxes::First | HeadAxes::All, _) => table.rotation(angles),
        };
        turned.inverse()
    }

    /// How the work itself is turned in the machine, compared with all angles at zero: only by the axes that the head
    /// does not have.
    pub fn turn_of_work(&self, table: &RotaryTable, angles: [f64; 2]) -> Rotation3 {
        match self.axes {
            HeadAxes::First => self.tilt(table, angles) * table.rotation(angles),
            HeadAxes::All => Rotation3::IDENTITY,
        }
    }

    /// From a place of the tip in the frame that tilts with the head to where the linear axes are. These count the place
    /// of the tip as if the head were upright, so with all angles at zero both are the same.
    ///
    /// The tip is at `c + T (p - c)` in the machine, with the tilt `T` and the point `c` about which the frame turns. The
    /// pivot is at a distance `l` from it along the tool, `T z`, and the axes show the place `l` below the pivot.
    ///
    /// # References
    ///
    /// - C.-H. She and R.-S. Lee (2000), *A Postprocessor Based on the Kinematics Model for General
    ///   Five-Axis Machine Tools*,
    ///   [doi:10.1016/S1526-6125(00)70021-1](https://doi.org/10.1016/S1526-6125(00)70021-1)
    pub fn place(&self, table: &RotaryTable, center: Point3, angles: [f64; 2]) -> Affine3 {
        let tilt = self.tilt(table, angles);
        let shift = (tilt * Vec3::Z - Vec3::Z) * self.pivot;
        Affine3::translation(shift) * Affine3::rotation_about(center, tilt)
    }
}

/// Where all axes of a machine with a table are: the tip of the tool, and the angles of the table in radians.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct TablePosition {
    /// The tip, in the coordinates of the machine, which do not turn. With a [`TiltingHead`], in the frame that tilts
    /// with it.
    pub tip: Point3,
    /// The angles, as in [`RotaryTable::rotation`].
    pub angles: [f64; 2],
}

/// A movement in which all axes begin and end together, each one at a constant speed. This is what a
/// controller does with one line of G-code.
///
/// Seen from the work, the tip then does not follow a straight line, and the tool leans more or less.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct TableMotion {
    table: RotaryTable,
    center: Point3,
    from: TablePosition,
    to: TablePosition,
    head: Option<TiltingHead>,
}

impl RotaryTable {
    /// Where all axes must be so that the tip is at a place of the work and the tool has a direction, both in the
    /// coordinates of the work with all angles at zero. The angles are those nearest to other ones, as in
    /// [`angles_near`](Self::angles_near). `None` if the machine cannot do it.
    pub fn reach(
        &self,
        center: Point3,
        tip: Point3,
        axis: Vec3,
        near: [f64; 2],
    ) -> Option<TablePosition> {
        let angles = self.angles_near(axis, near)?;
        let tip = center + self.rotation(angles) * (tip - center);
        Some(TablePosition { tip, angles })
    }

    /// The angles that turn a direction of the work upwards and are nearest to other angles, so that a tool can go
    /// on without a detour. An axis may go on beyond a full turn, as far as its limits allow. `None` if the
    /// machine cannot do it.
    ///
    /// Where the direction is parallel to the inner axis, that axis stays where it is.
    ///
    /// # References
    ///
    /// - K. Sørby (2007), *Inverse kinematics of five-axis machines near singular configurations*,
    ///   [doi:10.1016/j.ijmachtools.2006.03.011](https://doi.org/10.1016/j.ijmachtools.2006.03.011)
    pub fn angles_near(&self, direction: Vec3, angles: [f64; 2]) -> Option<[f64; 2]> {
        let axes = match self {
            Self::Single(axis) => [Some(axis), None],
            Self::Double([outer, inner]) => [Some(outer), Some(inner)],
        };
        let direction = direction.normalized()?;
        let is_singular =
            axes[1].is_some_and(|inner| direction.cross(inner.direction).norm() < PARALLEL);
        let found = self.angles_for(direction).into_iter().map(|mut found| {
            if is_singular {
                found[1] = angles[1];
            }
            for ((angle, near), axis) in found.iter_mut().zip(angles).zip(axes) {
                let Some(axis) = axis else { continue };
                let turns = ((near - *angle) / TAU).round();
                // The nearest one may be beyond a limit, and then the one before it is the best.
                let [low, high] = axis.limits;
                let fewest = ((low - ROUNDING - *angle) / TAU).ceil();
                let most = ((high + ROUNDING - *angle) / TAU).floor();
                *angle = (*angle + TAU * turns.min(most).max(fewest)).clamp(low, high);
            }
            found
        });
        let way = |found: &[f64; 2]| {
            let [a, b] = [0, 1].map(|index| (found[index] - angles[index]).abs());
            a.max(b)
        };
        found.min_by(|a, b| way(a).total_cmp(&way(b)))
    }
}

impl RotaryTable {
    /// Whether the axes can be at some angles, in radians.
    pub fn allows(&self, angles: [f64; 2]) -> bool {
        let is_within = |axis: &RotaryAxis, angle: f64| {
            let [low, high] = axis.limits;
            (low - ROUNDING..=high + ROUNDING).contains(&angle)
        };
        match self {
            Self::Single(axis) => is_within(axis, angles[0]),
            Self::Double([outer, inner]) => {
                is_within(outer, angles[0]) && is_within(inner, angles[1])
            }
        }
    }
}

impl TableMotion {
    /// The machine that moves.
    pub fn table(&self) -> &RotaryTable {
        &self.table
    }

    /// The movement for [`plan_joints`](super::plan_joints), if it is to take some seconds.
    pub fn leg(&self, seconds: f64) -> JointLeg {
        let way = self.linear(self.to) - self.linear(self.from);
        let [a, b] = [0, 1].map(|index| self.to.angles[index] - self.from.angles[index]);
        JointLeg {
            way: [way.x, way.y, way.z, a, b],
            seconds,
            far: self.far().max(self.pivot()),
        }
    }

    /// A movement of a machine whose rotary axes meet at `center`.
    pub fn new(table: RotaryTable, center: Point3, from: TablePosition, to: TablePosition) -> Self {
        Self {
            table,
            center,
            from,
            to,
            head: None,
        }
    }

    /// The same movement of a machine with a head that tilts. Then the linear axes move the pivot straight on, and
    /// not the tip.
    pub fn with_head(self, head: Option<TiltingHead>) -> Self {
        Self { head, ..self }
    }

    /// The head that tilts, if there is one.
    pub fn head(&self) -> Option<TiltingHead> {
        self.head
    }

    /// Where all axes are, from 0 (start) to 1 (end), with the tip in the frame of a [`TablePosition`].
    pub fn position(&self, share: f64) -> TablePosition {
        let axes = self.axes(share);
        let Some(head) = &self.head else {
            return axes;
        };
        // The ends are known without rounding.
        if share <= 0.0 {
            return self.from;
        }
        if share >= 1.0 {
            return self.to;
        }
        let place = head.place(&self.table, self.center, axes.angles);
        let tip = place.inverse().map_or(self.to.tip, |back| back * axes.tip);
        TablePosition { tip, ..axes }
    }

    /// What the machine has to do: the place of its linear axes and the angles. These are what goes straight on.
    pub fn axes(&self, share: f64) -> TablePosition {
        let [from, to] = [self.from, self.to].map(|end| self.linear(end));
        let angle = |index: usize| {
            let (from, to) = (self.from.angles[index], self.to.angles[index]);
            from + (to - from) * share
        };
        TablePosition {
            tip: from.lerp(to, share),
            angles: [angle(0), angle(1)],
        }
    }

    fn linear(&self, end: TablePosition) -> Point3 {
        match &self.head {
            Some(head) => head.place(&self.table, self.center, end.angles) * end.tip,
            None => end.tip,
        }
    }

    /// How far the linear axes go, in mm.
    fn way(&self) -> f64 {
        self.linear(self.from).distance(self.linear(self.to))
    }

    /// How much the axes under the work and those in the head turn, in radians.
    fn turnings(&self) -> [f64; 2] {
        let turn = |index: usize| (self.to.angles[index] - self.from.angles[index]).abs();
        let (first, second) = match self.table {
            RotaryTable::Single(_) => (turn(0), 0.0),
            RotaryTable::Double(_) => (turn(0), turn(1)),
        };
        match (self.head.map(|head| head.axes), &self.table) {
            (None, _) => [first + second, 0.0],
            (Some(HeadAxes::First), RotaryTable::Double(_)) => [second, first],
            (Some(_), _) => [0.0, first + second],
        }
    }

    fn pivot(&self) -> f64 {
        self.head.map_or(0.0, |head| head.pivot)
    }

    /// How the work itself is turned in the machine, compared with all angles at zero. What a head turns does not
    /// count.
    pub fn turn_of_work(&self, share: f64) -> Rotation3 {
        let angles = self.position(share).angles;
        self.head.map_or_else(
            || self.table.rotation(angles),
            |head| head.turn_of_work(&self.table, angles),
        )
    }

    /// The tip and the direction of the tool as seen from the work, in its coordinates with all angles at zero.
    pub fn seen_from_work(&self, share: f64) -> (Point3, Vec3) {
        let position = self.position(share);
        let back = self.table.rotation(position.angles).inverse();
        let tip = self.center + back * (position.tip - self.center);
        (tip, back * Vec3::Z)
    }

    /// Places of the pivot of the head, as the work sees them. Between two of them it is at most `tolerance` mm from the
    /// straight line. Empty without a head.
    ///
    /// The pivot goes straight on in the machine. A table that turns by `w` below it makes that an arc, which leaves
    /// its chord like the way of a tip that does not tilt; see [`deviation`](Self::deviation).
    pub fn pivots(&self, tolerance: f64) -> Vec<Point3> {
        if self.head.is_none() {
            return Vec::new();
        }
        let up = Vec3::Z * self.pivot();
        let far = [self.from, self.to].map(|end| (self.linear(end) + up).distance(self.center));
        let [work, _] = self.turnings();
        let off = work * (work * far[0].max(far[1]) + 2.0 * self.way()) / 8.0;
        let count = (off / tolerance).sqrt().ceil().clamp(1.0, 1e4) as u32;
        let shares = (0..=count).map(|index| f64::from(index) / f64::from(count));
        let places = shares.map(|share| {
            let (tip, axis) = self.seen_from_work(share);
            tip + axis * self.pivot()
        });
        places.collect()
    }

    /// How much the axes turn, in radians: no direction of the work turns by more.
    pub fn turning(&self) -> f64 {
        let [work, tool] = self.turnings();
        work + tool
    }

    /// The largest distance of the tip from the point where the axes meet, in mm.
    fn far(&self) -> f64 {
        // The distance is a convex function, so it is largest at one of the ends.
        let ends = [self.from.tip, self.to.tip].map(|tip| tip.distance(self.center));
        let [_, tool] = self.turnings();
        // A tip that tilts leaves the straight line by no more than this.
        ends[0].max(ends[1]) + tool * tool * self.pivot() / 8.0
    }

    /// No point of a tool that reaches `reach` mm from its tip moves by more than this compared with the
    /// work, in mm.
    ///
    /// The tip follows a curve whose second derivative is at most `m`, eight times the
    /// [`deviation`](Self::deviation). So its speed is nowhere more than `m / 2` above the mean, which is the
    /// distance between both ends.
    ///
    /// # References
    ///
    /// - [Mean value theorem](https://en.wikipedia.org/wiki/Mean_value_theorem#Mean_value_theorem_for_vector-valued_functions)
    pub fn rate(&self, reach: f64) -> f64 {
        let [work, tool] = self.turnings();
        let direct = self.way() + tool * self.pivot() + work * self.far();
        let ends = [0.0, 1.0].map(|share| self.seen_from_work(share).0);
        let tip = ends[0].distance(ends[1]) + 4.0 * self.deviation();
        tip.min(direct) + self.turning() * reach
    }

    /// A bound for how far the tip is from the straight line between its ends as seen from the work, in mm, at
    /// the same share of the movement.
    ///
    /// The place of the tip is a product of rotations with a point that moves straight on. With the turning `w`,
    /// the way `v` and the largest distance `r`, its second derivative is at most `w² r + 2 w v`, and the
    /// error of a linear interpolation is at most an eighth of that.
    ///
    /// A head that turns by `u` with the pivot at a distance `l` moves the tip about the pivot. This adds `u l` to
    /// the speed of that point, and `u² l` to its second derivative.
    ///
    /// # References
    ///
    /// - [Linear interpolation](https://en.wikipedia.org/wiki/Linear_interpolation)
    /// - K. Sørby (2007), *Inverse kinematics of five-axis machines near singular configurations*,
    ///   [doi:10.1016/j.ijmachtools.2006.03.011](https://doi.org/10.1016/j.ijmachtools.2006.03.011)
    pub fn deviation(&self) -> f64 {
        let [work, tool] = self.turnings();
        let speed = self.way() + tool * self.pivot();
        (work * (work * self.far() + 2.0 * speed) + tool * tool * self.pivot()) / 8.0
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::FRAC_PI_2;

    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    fn trunnion(tilt: [f64; 2]) -> RotaryTable {
        RotaryTable::Double([
            RotaryAxis::new(Vec3::X, tilt).unwrap(),
            RotaryAxis::new(Vec3::Z, [-TAU, TAU]).unwrap(),
        ])
    }

    fn is_up(vector: Vec3) -> bool {
        (vector - Vec3::Z).norm() < 1e-9
    }

    #[test]
    fn the_sides_of_a_block_come_up() {
        let table = trunnion([0.0, 2.0]);
        assert_eq!(table.angles_for(Vec3::Z), [[0.0, 0.0]]);
        for side in [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y] {
            let angles = table.angles_for(side);
            assert_eq!(angles.len(), 1, "{angles:?}");
            assert!((angles[0][0] - FRAC_PI_2).abs() < 1e-12);
            assert!(is_up(table.rotation(angles[0]) * side));
        }
        // The lower side needs half a turn, which this one cannot do.
        assert!(table.angles_for(-Vec3::Z).is_empty());
        assert_eq!(trunnion([-2.0, 2.0]).angles_for(Vec3::Y).len(), 2);
    }

    #[test]
    fn a_chuck_only_reaches_what_is_across_it() {
        let chuck = RotaryTable::Single(RotaryAxis::new(Vec3::X, [-TAU, TAU]).unwrap());
        for side in [
            Vec3::Y,
            -Vec3::Y,
            Vec3::Z,
            -Vec3::Z,
            Vec3::new(0.0, 1.0, 2.0),
        ] {
            let angles = chuck.angles_for(side);
            assert!(is_up(
                chuck.rotation(angles[0]) * side.normalized().unwrap()
            ));
        }
        assert!((chuck.angles_for(-Vec3::Z)[0][0] - PI).abs() < 1e-12);
        assert!(chuck.angles_for(Vec3::X).is_empty());
        assert!(chuck.angles_for(Vec3::new(0.1, 0.0, 1.0)).is_empty());
    }

    /// A tool of 60 mm below a pivot, tilted by a quarter of a turn: the pivot is beside the tip.
    #[test]
    fn a_head_carries_its_pivot() {
        let table = trunnion([-2.0, 2.0]);
        let center = Point3::new(1.0, 2.0, 3.0);
        let tip = Point3::new(1.0, 2.0, 30.0);
        for axes in [HeadAxes::First, HeadAxes::All] {
            let head = TiltingHead { axes, pivot: 60.0 };
            let upright = TablePosition {
                tip,
                angles: [0.0; 2],
            };
            let tilted = TablePosition {
                tip,
                angles: [FRAC_PI_2, 0.0],
            };
            let motion = TableMotion::new(table, center, upright, tilted).with_head(Some(head));
            assert!(motion.axes(0.0).tip.distance(tip) < 1e-12);
            // The work would turn by +90° about X, so the head turns by -90°, and the tool points along +Y.
            let there = motion.axes(1.0).tip;
            assert!(
                there.distance(Point3::new(1.0, 2.0 + 27.0 + 60.0, 3.0 - 60.0)) < 1e-9,
                "{there:?}"
            );
            let (seen, axis) = motion.seen_from_work(1.0);
            assert!(
                seen.distance(Point3::new(1.0, 29.0, 3.0)) < 1e-9,
                "{seen:?}"
            );
            assert!((axis - Vec3::Y).norm() < 1e-9);
            // A tool that only tilts goes along an arc about the pivot, and not straight on.
            assert!(motion.deviation() > 10.0);
        }
    }

    #[test]
    fn impossible_axes_are_refused() {
        assert_eq!(RotaryAxis::new(Vec3::ZERO, [0.0, 1.0]), None);
        assert_eq!(RotaryAxis::new(Vec3::X, [1.0, 0.0]), None);
        assert_eq!(RotaryAxis::new(Vec3::X, [0.0, f64::INFINITY]), None);
    }

    #[test]
    fn a_table_goes_on_turning() {
        let table = trunnion([-0.1, 2.0]);
        let lean = |angle: f64| Vec3::new(libm::cos(angle), libm::sin(angle), 1.0);
        let mut angles = table.angles_for(lean(0.0))[0];
        let start = angles[1];
        // Most of a turn and a half in small steps, without going back.
        for step in 1..=90 {
            let next = table
                .angles_near(lean(0.1 * f64::from(step)), angles)
                .unwrap();
            assert!(
                (next[1] - angles[1]).abs() < 0.11 || step > 45,
                "{step} {next:?}"
            );
            assert!((next[0] - angles[0]).abs() < 1e-9);
            angles = next;
        }
        assert!((angles[1] - start).abs() < 2.0 * TAU);
        // Straight up, the table may stay as it is, but it has to stay within its limits.
        assert_eq!(table.angles_near(Vec3::Z, [0.3, 1.7]), Some([0.0, 1.7]));
        assert_eq!(table.angles_near(-Vec3::Z, [0.0, 0.0]), None);
        let up = |turn| table.rotation([0.3, turn]).inverse() * Vec3::Z;
        let near = table.angles_near(up(6.0), [0.3, 6.1]).unwrap();
        assert!((near[1] - 6.0).abs() < 1e-9, "{near:?}");
        let beyond = table.angles_near(up(6.5), [0.3, 6.2]).unwrap();
        assert!((beyond[1] - (6.5 - TAU)).abs() < 1e-9, "{beyond:?}");
    }

    proptest! {
        /// The bounds are also not much too large, or a path would be divided for nothing.
        #[test]
        fn the_way_seen_from_the_work_is_bounded(
            tips in proptest::array::uniform6(-50.0..50.0_f64),
            angles in proptest::array::uniform4(-1.5..1.5_f64),
            reach in 0.0..60.0_f64,
            head in 0..3_u8,
        ) {
            let table = trunnion([-2.0, 2.0]);
            let position = |tip: &[f64], angles: [f64; 2]| TablePosition {
                tip: Point3::new(tip[0], tip[1], tip[2]),
                angles,
            };
            let from = position(&tips[..3], [angles[0], angles[1]]);
            let to = position(&tips[3..], [angles[2], angles[3]]);
            let center = Point3::new(1.0, 2.0, -3.0);
            let axes = [None, Some(HeadAxes::First), Some(HeadAxes::All)][usize::from(head)];
            let head = axes.map(|axes| TiltingHead { axes, pivot: 180.0 });
            let motion = TableMotion::new(table, center, from, to).with_head(head);
            let (start, end) = (motion.seen_from_work(0.0).0, motion.seen_from_work(1.0).0);
            let mut before = motion.seen_from_work(0.0);
            if let Some(there) = table.reach(center, start, motion.seen_from_work(0.0).1, from.angles) {
                let again = TableMotion::new(table, center, there, there).seen_from_work(0.5);
                prop_assert!(again.0.distance(start) < 1e-6);
            }
            for index in 1..=50 {
                let share = f64::from(index) / 50.0;
                let (tip, axis) = motion.seen_from_work(share);
                let off = tip.distance(start.lerp(end, share));
                prop_assert!(off <= motion.deviation() + 1e-9, "{off} {}", motion.deviation());
                for height in [0.0, reach] {
                    let way = (tip + axis * height).distance(before.0 + before.1 * height);
                    prop_assert!(way <= motion.rate(reach) / 50.0 + 1e-9);
                }
                prop_assert!((axis - before.1).norm() <= motion.turning() / 50.0 + 1e-9);
                before = (tip, axis);
            }
        }

        /// Also for axes that are not at a right angle.
        #[test]
        fn all_angles_that_are_found_are_right(
            direction in proptest::array::uniform3(-1.0..1.0_f64),
            lean in -0.6..0.6_f64,
        ) {
            let direction = Vec3::new(direction[0], direction[1], direction[2]);
            prop_assume!(direction.norm() > 0.1);
            let direction = direction.normalized().unwrap();
            let turning = |axis| RotaryAxis::new(axis, [-TAU, TAU]).unwrap();
            let table = RotaryTable::Double([
                turning(Vec3::X),
                turning(Vec3::new(lean, 0.0, 1.0)),
            ]);
            let found = table.angles_for(direction);
            if lean == 0.0 {
                prop_assert!(!found.is_empty());
            }
            for angles in found {
                prop_assert!((table.rotation(angles) * direction - Vec3::Z).norm() < 1e-6);
            }
        }
    }
}
