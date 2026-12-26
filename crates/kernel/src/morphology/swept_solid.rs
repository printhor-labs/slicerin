//! Solids that an area leaves behind when it moves, and the basic shapes.

use crate::boolean::{Side, triangulate};
use crate::geometry::NO_SURFACE;
use std::collections::HashMap;

use crate::geometry::{
    Arc2, Curve, Curve2, Line, Path2, Region2, Solid, SolidError, Surface, Surfaces,
};
use crate::primitives::{
    ExactPoint2, Frame, Plane, Point2, Point3, Rotation2, Tolerance, Vec2, Vec3,
};
use crate::topology::FillRule;

/// An area divided into triangles, and the segments around it with the material on their left.
pub(super) struct Profile {
    pub points: Vec<Point2>,
    pub triangles: Vec<[u32; 3]>,
    pub border: Vec<[u32; 2]>,
    /// The curves around it.
    curves: Vec<Curve2>,
    /// The curve of each segment of the border.
    sources: Vec<Option<usize>>,
}

impl Profile {
    /// Curves become segments at most `error` mm away.
    pub fn new(region: &Region2, error: f64) -> Self {
        let (mut points, mut sides) = (Vec::new(), Vec::new());
        let mut curves: Vec<Curve2> = Vec::new();
        let mut known = HashMap::new();
        let key = |point: Point2| [point.x + 0.0, point.y + 0.0].map(f64::to_bits);
        for path in region.loops() {
            // The same points as in the whole path, whose last one is the first again.
            let mut last = path.start();
            for curve in path.curves() {
                for sample in &curve.flatten(error)[1..] {
                    known.insert([key(last), key(sample.point)], curves.len());
                    known.insert([key(last), key(path.start())], curves.len());
                    last = sample.point;
                }
                curves.push(curve.clone());
            }
            let mut corners = path.flatten(error);
            corners.pop(); // The start again.
            let (first, count) = (points.len() as u32, corners.len() as u32);
            points.extend(corners.into_iter().map(ExactPoint2::from));
            sides.extend((0..count).map(|i| Side {
                ends: [first + i, first + (i + 1) % count],
                winding: 1,
            }));
        }
        let result = triangulate(points, &sides);
        // The border is taken from the triangles, so that both always fit.
        let all = result
            .triangles
            .iter()
            .flat_map(|&[a, b, c]| [[a, b], [b, c], [c, a]]);
        let mut edges: Vec<[u32; 2]> = all.collect();
        edges.sort_unstable();
        let is_border = |&&[start, end]: &&[u32; 2]| edges.binary_search(&[end, start]).is_err();
        let points: Vec<Point2> = result.points.iter().map(ExactPoint2::to_point).collect();
        let border: Vec<[u32; 2]> = edges.iter().filter(is_border).copied().collect();
        let source = |ends: &[u32; 2]| {
            let ends = ends.map(|end| key(points[end as usize]));
            known.get(&ends).copied()
        };
        Self {
            sources: border.iter().map(source).collect(),
            points,
            border,
            triangles: result.triangles,
            curves,
        }
    }

    /// The numbers of the surfaces that the curves make, for each segment of the border.
    fn surfaces(&self, all: &mut Surfaces, make: impl Fn(&Curve2) -> Option<Surface>) -> Vec<u32> {
        let made = self.curves.iter().map(|curve| all.add(make(curve)));
        let made: Vec<u32> = made.collect();
        let number = |source: &Option<usize>| source.map_or(NO_SURFACE, |source| made[source]);
        self.sources.iter().map(number).collect()
    }

    /// The triangles after placing their corners in space.
    fn placed(&self, place: impl Fn(Point2) -> Point3) -> impl Iterator<Item = [Point3; 3]> {
        let corner = move |point: u32| place(self.points[point as usize]);
        self.triangles
            .iter()
            .map(move |triangle| triangle.map(&corner))
    }
}

fn turned([a, b, c]: [Point3; 3]) -> [Point3; 3] {
    [a, c, b]
}

/// Two triangles for a face with four corners, which run counter-clockwise.
pub(super) fn halves([a, b, c, d]: [Point3; 4]) -> [[Point3; 3]; 2] {
    [[a, b, c], [a, c, d]]
}

/// A closed polygon.
pub(super) fn polygon(corners: &[Vec2]) -> Path2 {
    let next = corners.iter().cycle().skip(1);
    let lines = corners
        .iter()
        .zip(next)
        .map(|(&start, &end)| Line::new(Point2::ORIGIN + start, Point2::ORIGIN + end).into());
    Path2::new(lines.collect(), 0.0).expect("each side starts where the previous one ends")
}

pub(super) fn area(path: Path2, tolerance: &Tolerance) -> Result<Region2, SolidError> {
    let resolved = Region2::from_loops(&[path], FillRule::NonZero, tolerance);
    Ok(resolved.map_err(|_| SolidError::Empty)?.region)
}

impl Solid {
    /// The solid between an area on the XY plane and the same area at some height in mm, which
    /// may be negative.
    ///
    /// Curves become segments at most `fit` away from them.
    ///
    /// # References
    ///
    /// - [Extrusion](https://en.wikipedia.org/wiki/Extrusion)
    /// - [Prism](https://en.wikipedia.org/wiki/Prism_(geometry))
    pub fn extrusion(
        region: &Region2,
        height: f64,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        tolerance.validate()?;
        if height.abs() <= tolerance.grid {
            return Err(SolidError::Empty);
        }
        let profile = Profile::new(region, tolerance.fit);
        let (low, high) = (height.min(0.0), height.max(0.0));
        let at = |z: f64| move |point: Point2| Point3::new(point.x, point.y, z);
        let mut surface: Vec<[Point3; 3]> = profile.placed(at(low)).map(turned).collect();
        surface.extend(profile.placed(at(high)));
        let mut surfaces = Surfaces::default();
        for z in [low, high] {
            let plane = Plane::from_normal(Point3::new(0.0, 0.0, z), Vec3::Z);
            let number = surfaces.add(plane.map(Surface::Plane));
            surfaces.push(number, profile.triangles.len());
        }
        let walls = profile.surfaces(&mut surfaces, |curve| Surface::extruded(curve, [low, high]));
        for (ends, wall) in profile.border.iter().zip(walls) {
            surfaces.push(wall, 2);
            let [start, end] = ends.map(|end| profile.points[end as usize]);
            let (bottom, top) = (at(low), at(high));
            surface.extend(halves([bottom(start), bottom(end), top(end), top(start)]));
        }
        Ok(Self::from_faces(&surface, &surfaces, tolerance)?.solid)
    }

    /// The solid that an area covers when it turns about the Z axis, counter-clockwise seen
    /// from above. X of the area is the distance from the axis, and Y becomes Z. What is on the
    /// other side of the axis is left out.
    ///
    /// `angle` is in radians. Its sign does not matter, and from a full turn on, the solid is
    /// closed. Circles become segments at most `fit` away from them.
    ///
    /// # References
    ///
    /// - [Solid of revolution](https://en.wikipedia.org/wiki/Solid_of_revolution)
    pub fn revolution(
        region: &Region2,
        angle: f64,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        use std::f64::consts::TAU;
        tolerance.validate()?;
        let bounds = region.bounds(tolerance.fit).ok_or(SolidError::Empty)?;
        let (low, high) = (bounds.min(), bounds.max());
        let mut region = region.clone();
        if low.x < 0.0 {
            // Corners at the axis must be exactly on it, and booleans keep whole numbers.
            let corner = |x: f64, y: f64| Vec2::new(x, y);
            let half = [
                corner(0.0, low.y - 1.0),
                corner(high.x.max(0.0) + 1.0, low.y - 1.0),
                corner(high.x.max(0.0) + 1.0, high.y + 1.0),
                corner(0.0, high.y + 1.0),
            ];
            let half = area(polygon(&half), tolerance)?;
            let kept = region.intersection(&half, tolerance);
            region = kept.map_err(|_| SolidError::Empty)?.region;
        }
        // Both the area and the circles are approximated, so each has half of the error.
        let error = tolerance.fit / 2.0;
        let mut profile = Profile::new(&region, error);
        for point in &mut profile.points {
            if point.x <= tolerance.grid {
                point.x = 0.0;
            }
        }

        let angle = angle.abs().min(TAU);
        let is_full = angle >= TAU;
        let circle = Arc2::new(Point2::ORIGIN, high.x, 0.0, angle).ok_or(SolidError::Empty)?;
        let circle = Curve2::from(circle);
        let steps = (circle.flatten(error).len() - 1).max(if is_full { 3 } else { 1 });
        let turns: Vec<Rotation2> = (0..=steps)
            .map(|step| {
                let step = if is_full { step % steps } else { step };
                Rotation2::from_angle(angle * step as f64 / steps as f64)
            })
            .collect();
        let at = |turn: Rotation2| {
            move |point: Point2| {
                let place = turn * Vec2::new(point.x, 0.0);
                Point3::new(place.x, place.y, point.y)
            }
        };
        let mut surface = Vec::new();
        let mut surfaces = Surfaces::default();
        let walls = profile.surfaces(&mut surfaces, Surface::revolved);
        for pair in turns.windows(2) {
            let (before, after) = (at(pair[0]), at(pair[1]));
            for (ends, &wall) in profile.border.iter().zip(&walls) {
                let [start, end] = ends.map(|end| profile.points[end as usize]);
                // At the axis one of the triangles has no area.
                let sides = halves([before(start), after(start), after(end), before(end)]);
                let before = surface.len();
                surface.extend(
                    sides
                        .into_iter()
                        .filter(|[a, b, c]| a != b && b != c && c != a),
                );
                surfaces.push(wall, surface.len() - before);
            }
        }
        if !is_full {
            surface.extend(profile.placed(at(turns[0])));
            surface.extend(profile.placed(at(turns[steps])).map(turned));
            for turn in [turns[0], turns[steps]] {
                let along = turn.direction();
                let normal = Vec3::new(along.y, -along.x, 0.0);
                let plane = Plane::from_normal(Point3::ORIGIN, normal).map(Surface::Plane);
                let number = surfaces.add(plane);
                surfaces.push(number, profile.triangles.len());
            }
        }
        Ok(Self::from_faces(&surface, &surfaces, tolerance)?.solid)
    }

    /// A box on the XY plane, with its middle on the Z axis.
    ///
    /// # References
    ///
    /// - [Rectangular cuboid](https://en.wikipedia.org/wiki/Rectangular_cuboid)
    pub fn cuboid(size: [f64; 3], tolerance: &Tolerance) -> Result<Self, SolidError> {
        let [width, depth, height] = size;
        let (x, y) = (width / 2.0, depth / 2.0);
        let base = [[-x, -y], [x, -y], [x, y], [-x, y]].map(|[x, y]| Vec2::new(x, y));
        Self::extrusion(&area(polygon(&base), tolerance)?, height, tolerance)
    }

    /// The part of the solid behind a plane: the side to which its normal does not point.
    ///
    /// # References
    ///
    /// - [Half-space](https://en.wikipedia.org/wiki/Half-space_(geometry))
    pub fn behind(&self, plane: Plane, tolerance: &Tolerance) -> Result<Self, SolidError> {
        // A box in front of the plane that is certainly large enough.
        let center = self.bounds().center();
        let reach = self.bounds().size().norm() + 1.0;
        let front = plane.signed_distance(center) + reach;
        if front <= 0.0 {
            return Ok(self.clone());
        }
        let frame = Frame::from_normal(plane.project(center), plane.normal());
        let frame = frame.ok_or(SolidError::Empty)?;
        let block = Self::cuboid([2.0 * reach, 2.0 * reach, front], tolerance)?;
        let block = block.transformed(frame.to_affine(), tolerance)?;
        self.difference(&block, tolerance)
    }

    /// A cylinder around the Z axis that stands on the XY plane, or a cone if its radii are
    /// different. One of them may be zero.
    ///
    /// # References
    ///
    /// - [Cylinder](https://en.wikipedia.org/wiki/Cylinder)
    /// - [Frustum](https://en.wikipedia.org/wiki/Frustum)
    pub fn cone(
        bottom_radius: f64,
        top_radius: f64,
        height: f64,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        let corners = [
            [0.0, 0.0],
            [bottom_radius, 0.0],
            [top_radius, height],
            [0.0, height],
        ];
        let half = polygon(&corners.map(|[x, y]| Vec2::new(x, y)));
        Self::revolution(&area(half, tolerance)?, std::f64::consts::TAU, tolerance)
    }

    /// A ball around the origin.
    ///
    /// # References
    ///
    /// - [Ball](https://en.wikipedia.org/wiki/Ball_(mathematics))
    pub fn ball(radius: f64, tolerance: &Tolerance) -> Result<Self, SolidError> {
        use std::f64::consts::{FRAC_PI_2, PI};
        let arc = Arc2::new(Point2::ORIGIN, radius, -FRAC_PI_2, PI).ok_or(SolidError::Empty)?;
        let (low, high) = (Point2::new(0.0, -radius), Point2::new(0.0, radius));
        let half = Path2::new(vec![arc.into(), Line::new(high, low).into()], tolerance.fit);
        let half = area(half.map_err(|_| SolidError::Empty)?, tolerance)?;
        Self::revolution(&half, std::f64::consts::TAU, tolerance)
    }

    /// A ring around the Z axis. `radius` is that of the circle in its middle, and
    /// `thickness` the radius of the circle that turns.
    ///
    /// # References
    ///
    /// - [Torus](https://en.wikipedia.org/wiki/Torus)
    pub fn ring(radius: f64, thickness: f64, tolerance: &Tolerance) -> Result<Self, SolidError> {
        let circle = Arc2::circle(Point2::new(radius, 0.0), thickness).ok_or(SolidError::Empty)?;
        let circle = area(Curve2::from(circle).into(), tolerance)?;
        Self::revolution(&circle, std::f64::consts::TAU, tolerance)
    }
}
