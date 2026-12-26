//! The space that all photos agree on, from the outlines of the object in them.
//!
//! This does not need anything on the surface of the object that could be recognised, so it also works
//! for plain and shiny ones. It cannot see hollows that no outline shows.

use std::collections::{HashMap, HashSet};

use slicerin_kernel::{Bounds3, Point2, Point3, PointCloud, Vec3};

use super::clear::Looks;
use super::outline::Scene;
use super::pair::View;
use super::picture::Picture;
use super::sheet::HALF;
use crate::Stopped;
use crate::symmetric::eigen;

/// Places in a box, with a value for each.
struct Grid {
    low: Point3,
    step: f64,
    size: [usize; 3],
}

impl Grid {
    fn new(within: Bounds3, step: f64) -> Self {
        let size = within.size();
        Self {
            low: within.min(),
            step,
            size: [size.x, size.y, size.z].map(|length| (length / step).ceil() as usize + 1),
        }
    }

    fn len(&self) -> usize {
        self.size.iter().product()
    }

    fn node(&self, index: usize) -> [usize; 3] {
        let [x, y, _] = self.size;
        [index % x, index / x % y, index / (x * y)]
    }

    fn index(&self, [x, y, z]: [usize; 3]) -> usize {
        (z * self.size[1] + y) * self.size[0] + x
    }

    fn place(&self, index: usize) -> Point3 {
        let [x, y, z] = self.node(index).map(|part| part as f64 * self.step);
        self.low + Vec3::new(x, y, z)
    }

    /// The nodes next to one along the axes, with the axis and whether it is the next one.
    fn near(&self, index: usize) -> impl Iterator<Item = usize> {
        let node = self.node(index);
        (0..6).filter_map(move |way| {
            let mut other = node;
            let axis = way / 2;
            other[axis] = if way % 2 == 0 {
                node[axis].checked_sub(1)?
            } else {
                node[axis] + 1
            };
            (other[axis] < self.size[axis]).then(|| self.index(other))
        })
    }
}

/// The places above the sheet where something stands: at least a third of the photos would show the
/// sheet behind them, and hardly any does. It is up to a few mm too large.
///
/// # References
///
/// - K. N. Kutulakos, S. M. Seitz (2000), *A theory of shape by space carving*,
///   [doi:10.1023/A:1008191222954](https://doi.org/10.1023/A:1008191222954)
pub fn rough(views: &[View]) -> Option<(Vec<Point3>, f64)> {
    const STEP: f64 = 2.0;
    const HIGHEST: f64 = 250.0;
    let lowest = views.iter().map(|view| view.pose.position.z);
    let height = (0.9 * lowest.fold(f64::INFINITY, f64::min)).min(HIGHEST);
    let space = Bounds3::from_points([
        Point3::new(-HALF.x, -HALF.y, STEP),
        Point3::new(HALF.x, HALF.y, height.max(10.0)),
    ])?;
    let grid = Grid::new(space, STEP);
    let places: Vec<Point3> = (0..grid.len()).map(|index| grid.place(index)).collect();
    let looks = Looks::new(views, &places);
    let is_solid = |index: usize| {
        let (on_sheet, through) = (looks.on_sheet[index], looks.through[index]);
        3 * on_sheet as usize >= views.len() && on_sheet >= 4 && 10 * through <= on_sheet
    };
    // The largest part that is connected.
    let mut is_free: Vec<bool> = (0..grid.len()).map(is_solid).collect();
    let mut best: Vec<usize> = Vec::new();
    for start in 0..grid.len() {
        if !std::mem::take(&mut is_free[start]) {
            continue;
        }
        let mut part = vec![start];
        let mut done = 0;
        while let Some(index) = part.get(done).copied() {
            done += 1;
            for other in grid.near(index) {
                if std::mem::take(&mut is_free[other]) {
                    part.push(other);
                }
            }
        }
        if part.len() > best.len() {
            best = part;
        }
    }
    (best.len() >= 8).then(|| (best.iter().map(|index| places[*index]).collect(), STEP))
}

/// The pixels that show one of the balls with this radius around some points.
fn shown(scene: &Scene, points: &[Point3], radius: f64) -> Vec<bool> {
    let [width, height] = scene.size();
    let mut result = vec![false; width * height];
    for point in points {
        let Some((pixel, size)) = scene.pixel(*point) else {
            continue;
        };
        let reach = radius / size;
        let ends = |middle: f64, most: usize| {
            let clamped = |value: f64| value.clamp(0.0, most as f64) as usize;
            clamped((middle - reach).ceil())..clamped((middle + reach).floor() + 1.0)
        };
        for y in ends(pixel.y, height) {
            for x in ends(pixel.x, width) {
                if pixel.distance(Point2::new(x as f64, y as f64)) <= reach {
                    result[y * width + x] = true;
                }
            }
        }
    }
    result
}

/// The squares of the distances to the nearest pixel that is marked, in pixels.
///
/// # References
///
/// - P. F. Felzenszwalb, D. P. Huttenlocher (2012), *Distance Transforms of Sampled Functions*,
///   [doi:10.4086/toc.2012.v008a019](https://doi.org/10.4086/toc.2012.v008a019)
fn distances(width: usize, is_marked: impl Iterator<Item = bool>) -> Vec<f32> {
    const FAR: f32 = 1e9;
    let mut values: Vec<f32> = is_marked.map(|is| if is { 0.0 } else { FAR }).collect();
    let height = values.len() / width;
    let mut line = Vec::new();
    // The parabolas that are lowest somewhere, and where each one begins to be.
    let (mut lowest, mut starts): (Vec<usize>, Vec<f32>) = (Vec::new(), Vec::new());
    let mut along = |first: usize, step: usize, count: usize| {
        line.clear();
        line.extend((0..count).map(|i| values[first + i * step]));
        lowest.clear();
        starts.clear();
        for (i, value) in line.iter().enumerate() {
            let mut start = f32::NEG_INFINITY;
            while let Some(&last) = lowest.last() {
                let squares = (i * i - last * last) as f32;
                start = (value - line[last] + squares) / (2 * (i - last)) as f32;
                if start > starts[lowest.len() - 1] {
                    break;
                }
                lowest.pop();
                starts.pop();
                start = f32::NEG_INFINITY;
            }
            lowest.push(i);
            starts.push(start);
        }
        let mut current = 0;
        for i in 0..count {
            while starts
                .get(current + 1)
                .is_some_and(|start| *start < i as f32)
            {
                current += 1;
            }
            let far = i.abs_diff(lowest[current]) as f32;
            values[first + i * step] = far * far + line[lowest[current]];
        }
    };
    for x in 0..width {
        along(x, width, height);
    }
    for y in 0..height {
        along(y * width, 1, width);
    }
    values
}

/// The distance of each pixel from the edge of the object, positive inside.
fn depths(width: usize, is_object: &[bool]) -> Vec<f32> {
    let inside = distances(width, is_object.iter().map(|is| !is));
    let outside = distances(width, is_object.iter().copied());
    let pairs = inside.into_iter().zip(outside);
    // The edge is between two pixels.
    pairs
        .map(|(inside, outside)| {
            if inside > 0.0 {
                inside.sqrt() - 0.5
            } else {
                0.5 - outside.sqrt()
            }
        })
        .collect()
}

/// A photo with the distances from the outline of the object in it.
struct Outlined {
    scene: Scene,
    /// In pixels, positive inside.
    depths: Picture,
}

impl Outlined {
    fn new(scene: Scene, may_be: &[bool]) -> Self {
        /// How far the edge is smoothed, as a part of the picture.
        const SMOOTH: f64 = 0.007;
        let is_object = scene.outline(may_be);
        let [width, height] = scene.size();
        let depths = depths(width, &is_object);
        let depths = Picture::from_fn(width, height, |x, y| depths[y * width + x]);
        // Shiny objects show the marks in their surface, which makes small teeth in the outline.
        let far = SMOOTH * width.max(height) as f64;
        Self {
            depths: depths.blurred(far),
            scene,
        }
    }

    /// How deep inside the outline a point is, in mm. `None` if the photo does not show it.
    fn depth(&self, point: Point3) -> Option<f64> {
        let (pixel, size) = self.scene.pixel(point)?;
        self.depths.at(pixel).map(|depth| f64::from(depth) * size)
    }
}

/// The space inside all outlines of an object.
pub struct Hull {
    /// Points on its surface with their directions.
    pub cloud: PointCloud,
    /// Distance between the points, in mm.
    pub step: f64,
    outlined: Vec<Outlined>,
}

impl Hull {
    /// Whether a point is in all outlines, or at most this many mm beside one.
    pub fn contains(&self, point: Point3, slack: f64) -> bool {
        let depths = self.outlined.iter().filter_map(|one| one.depth(point));
        depths.fold(f64::INFINITY, f64::min) >= -slack
    }

    /// Completes measured points with those of the outlines, where too few were measured. Returns the
    /// points and which part of them comes from the outlines.
    ///
    /// The surface is measured where neighbouring points are close together. Single points on a plain
    /// surface are usually reflections, which move with the camera. Between a measured place and the
    /// camera there is nothing, so the outlines do not count there: it is a hollow that they do not
    /// show.
    pub fn complete(&self, measured: &PointCloud, spacing: f64) -> (PointCloud, f64) {
        /// Side of the cells in which the points are counted, in distances between points.
        const CELL: f64 = 8.0;
        /// The part of a flat piece of surface in a cell that must have points.
        const COVERED: f64 = 0.4;
        /// How far they may be from a plane, in distances between points.
        const ROUGH: f64 = 0.4;
        /// How many of the 26 cells around must also be measured.
        const AROUND: usize = 3;
        let size = (CELL * spacing).max(2.0 * self.step);
        let key =
            |point: Point3| [point.x, point.y, point.z].map(|value| (value / size).floor() as i64);
        let mut cells: HashMap<[i64; 3], Vec<Point3>> = HashMap::new();
        for point in &measured.points {
            cells.entry(key(*point)).or_default().push(*point);
        }
        let enough = COVERED * (size / spacing) * (size / spacing);
        let flat = |points: &Vec<Point3>| {
            points.len() as f64 >= enough && roughness(points) <= ROUGH * spacing
        };
        let flat_cells = cells.iter().filter(|(_, points)| flat(points));
        let mut covered: HashSet<[i64; 3]> = flat_cells.map(|(key, _)| *key).collect();
        // A piece of surface goes on in the cells around, and a reflection does not.
        for _ in 0..2 {
            let goes_on = |[x, y, z]: &[i64; 3]| {
                let near = (0..27).map(|i| [x + i % 3 - 1, y + i / 3 % 3 - 1, z + i / 9 - 1]);
                near.filter(|near| covered.contains(near)).count() > AROUND
            };
            covered = covered.iter().filter(|key| goes_on(key)).copied().collect();
        }
        // A surface that only touches a cell has few points there, but many next to it.
        let is_covered = |point: Point3| {
            (0..8).any(|shift| {
                let part = |bit: usize| if shift >> bit & 1 == 0 { -0.5 } else { 0.5 };
                let near = point + Vec3::new(part(0), part(1), part(2)) * size;
                covered.contains(&key(near))
            })
        };
        let mut result = PointCloud::default();
        let mut is_free: HashSet<[i64; 3]> = HashSet::new();
        let far = self
            .cloud
            .bounds()
            .map_or(0.0, |bounds| bounds.size().norm());
        for (point, way) in measured.points.iter().zip(&measured.normals) {
            if !is_covered(*point) || !self.contains(*point, spacing) {
                continue;
            }
            result.points.push(*point);
            result.normals.push(*way);
            let way = way.normalized().unwrap_or(Vec3::ZERO);
            let steps = (far / (0.5 * size)) as usize;
            for step in 0..=steps {
                let place = *point + way * (0.5 * size * step as f64);
                if step > 2 && !self.contains(place, size) {
                    break;
                }
                is_free.insert(key(place));
            }
        }
        let own = result.points.len();
        for (point, normal) in self.cloud.points.iter().zip(&self.cloud.normals) {
            if !is_free.contains(&key(*point)) {
                result.points.push(*point);
                result.normals.push(*normal);
            }
        }
        let part = 1.0 - own as f64 / result.points.len().max(1) as f64;
        (result, part)
    }
}

/// Finds the outlines of an object in all photos, and the space inside all of them.
///
/// First the object is only known roughly. This tells each photo where it can be, and the outlines
/// give a better shape, which does the same once more.
///
/// # References
///
/// - A. Laurentini (1994), *The visual hull concept for silhouette-based image understanding*,
///   [doi:10.1109/34.273735](https://doi.org/10.1109/34.273735)
pub fn hull(
    views: &[View],
    rough: &[Point3],
    step: f64,
    report: &mut dyn FnMut(f64) -> Result<(), Stopped>,
) -> Result<Option<Hull>, Stopped> {
    /// Cells along the longest side, each time.
    const CELLS: [f64; 2] = [70.0, 160.0];
    let mut points = rough.to_vec();
    let mut radius = 1.2 * step;
    for (round, cells) in CELLS.into_iter().enumerate() {
        let Some(object) = Bounds3::from_points(points.iter().copied()) else {
            return Ok(None);
        };
        let object = object.expanded(radius + 1.0).unwrap_or(object);
        let is_last = round + 1 == CELLS.len();
        let mut outlined = Vec::with_capacity(views.len());
        for (number, view) in views.iter().enumerate() {
            let part = (number as f64 / views.len() as f64 + round as f64) / CELLS.len() as f64;
            report(part)?;
            if let Some(scene) = Scene::new(view, object, !is_last) {
                let may_be = shown(&scene, &points, radius);
                outlined.push(Outlined::new(scene, &may_be));
            }
        }
        #[cfg(all(test, not(target_arch = "wasm32")))]
        if let Ok(folder) = std::env::var("OUTLINES") {
            for (number, one) in outlined.iter().enumerate() {
                let [width, height] = one.scene.size();
                let is = (0..width * height).map(|i| one.depths.row(i / width)[i % width] > 0.0);
                let picture = one.scene.shown(&is.collect::<Vec<_>>());
                let name = format!("{folder}/outline-{round}-{number:02}.png");
                picture.save(name).expect("the folder exists");
            }
        }
        let step = object.size().max_norm() / cells;
        let grid = Grid::new(
            Bounds3::from_points([
                Point3::new(object.min().x, object.min().y, 0.0),
                object.max(),
            ])
            .unwrap_or(object),
            step,
        );
        let values: Vec<f32> = (0..grid.len())
            .map(|index| {
                let place = grid.place(index);
                let mut depths: Vec<f64> =
                    outlined.iter().filter_map(|one| one.depth(place)).collect();
                depths.sort_by(f64::total_cmp);
                // At first, one photo may be wrong.
                let depth = depths.get(usize::from(!is_last));
                depth.map_or(-1.0, |depth| *depth as f32)
            })
            .collect();
        if is_last {
            let cloud = surface(&grid, &values);
            return Ok((!cloud.points.is_empty()).then_some(Hull {
                cloud,
                step,
                outlined,
            }));
        }
        points = (0..grid.len())
            .filter(|index| values[*index] > 0.0)
            .map(|index| grid.place(index))
            .collect();
        radius = 1.2 * step + 0.01 * object.size().max_norm();
    }
    Ok(None)
}

/// The typical distance of some points from the plane through them.
///
/// # References
///
/// - [Principal component analysis](https://en.wikipedia.org/wiki/Principal_component_analysis)
fn roughness(points: &[Point3]) -> f64 {
    let middle = Point3::mean(points.iter().copied()).unwrap_or(Point3::ORIGIN);
    let mut spread = [[0.0; 3]; 3];
    for point in points {
        let way = *point - middle;
        let way = [way.x, way.y, way.z];
        for (row, a) in spread.iter_mut().zip(way) {
            for (entry, b) in row.iter_mut().zip(way) {
                *entry += a * b;
            }
        }
    }
    let [(least, _), ..] = eigen(spread);
    (least.max(0.0) / points.len().max(1) as f64).sqrt()
}

/// The points where the value is zero between two nodes, with the directions in which it falls.
fn surface(grid: &Grid, values: &[f32]) -> PointCloud {
    let slope = |index: usize| {
        let node = grid.node(index);
        let along = |axis: usize| {
            let (mut low, mut high) = (node, node);
            low[axis] = node[axis].saturating_sub(1);
            high[axis] = (node[axis] + 1).min(grid.size[axis] - 1);
            f64::from(values[grid.index(high)] - values[grid.index(low)])
        };
        Vec3::new(along(0), along(1), along(2))
    };
    let mut cloud = PointCloud::default();
    for index in 0..grid.len() {
        for other in grid.near(index).filter(|other| *other > index) {
            let [a, b] = [index, other].map(|index| f64::from(values[index]));
            if (a > 0.0) != (b > 0.0) {
                let share = a / (a - b);
                let (start, end) = (grid.place(index), grid.place(other));
                cloud.points.push(start + (end - start) * share);
                let way = slope(index) * (1.0 - share) + slope(other) * share;
                cloud.normals.push(-way);
            }
        }
    }
    cloud
}
