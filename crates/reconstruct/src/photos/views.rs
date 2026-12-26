//! Points that several pairs of photos agree on.

use std::collections::HashMap;

use slicerin_kernel::{Bounds3, Point3, PointCloud, Vec3};

use super::matching::Disparities;
use super::pair::{Pair, View};
use crate::Stopped;
use crate::samples::median;

/// Points on the surface of an object, from photos of it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Measured {
    /// The points, with directions towards the cameras that saw them.
    pub cloud: PointCloud,
    /// Typical distance of a point from the real surface, in mm. It follows from how far the pairs
    /// that see it disagree.
    pub error: f64,
    /// Distance between neighbouring points where the surface was measured completely, in mm.
    pub spacing: f64,
    /// Pairs of photos that were compared.
    pub pairs: usize,
}

/// Errors in pixels up to which two pairs show the same point.
const AGREE: f32 = 1.0;

/// Measures the surface of an object in a box from photos with known cameras.
///
/// Each photo is compared with its neighbours. A point is kept if another pair also finds it and if
/// not more pairs look through it. Then it is the mean of all of them, each one weighted by how
/// exactly it can measure the distance.
///
/// # References
///
/// - S. M. Seitz et al. (2006), *A comparison and evaluation of multi-view stereo reconstruction
///   algorithms*, [doi:10.1109/CVPR.2006.19](https://doi.org/10.1109/CVPR.2006.19)
/// - M. Goesele, B. Curless, S. M. Seitz (2006), *Multi-View Stereo Revisited*,
///   [doi:10.1109/CVPR.2006.199](https://doi.org/10.1109/CVPR.2006.199)
pub fn measure(
    views: &[View],
    object: Bounds3,
    most: usize,
    report: &mut dyn FnMut(f64) -> Result<(), Stopped>,
) -> Result<Measured, Stopped> {
    let chosen = neighbours(views, object.center());
    let mut maps: Vec<(Pair, Disparities)> = Vec::new();
    for (number, numbers) in chosen.iter().enumerate() {
        report(0.8 * number as f64 / chosen.len() as f64)?;
        let pair = numbers.map(|number| &views[number]);
        if let Some(found) = Pair::new(pair, object, most) {
            let disparities = found.matched(pair);
            maps.push((found, disparities));
        }
    }
    /// Size of the cells of the cloud, in pixels.
    const CELL: f64 = 2.0;
    let mut measured = Measured {
        pairs: maps.len(),
        ..Measured::default()
    };
    let pixels = maps.iter().map(|(pair, _)| pair.pixel(object.center()));
    measured.spacing = CELL * median(pixels.collect());
    let mut cells = Cells::new(measured.spacing);
    for (number, (pair, map)) in maps.iter().enumerate() {
        report(0.8 + 0.2 * number as f64 / maps.len() as f64)?;
        for y in 0..map.height {
            for x in 0..map.width {
                let Some(disparity) = map.at(x, y) else {
                    continue;
                };
                let (point, error) = pair.point(x, y, disparity);
                if !object.contains(point) {
                    continue;
                }
                if let Some((point, error)) = confirmed(&maps, number, point, error) {
                    let middle = pair.positions[0].midpoint(pair.positions[1]);
                    let way = (middle - point).normalized().unwrap_or(Vec3::ZERO);
                    cells.add(point, way, error);
                }
            }
        }
    }
    drop(maps);
    let errors;
    (measured.cloud, errors) = cells.finish();
    measured.error = median(errors);
    Ok(measured)
}

/// The points in small cells, of which only the means are kept, so that the memory depends on the
/// size of the object and not on the number of photos.
struct Cells {
    size: f64,
    numbers: HashMap<[i64; 3], usize>,
    /// The sums of places, directions and errors, and how many there are.
    sums: Vec<(Vec3, Vec3, f64, f64)>,
}

impl Cells {
    fn new(size: f64) -> Self {
        Self {
            size,
            numbers: HashMap::new(),
            sums: Vec::new(),
        }
    }

    fn add(&mut self, point: Point3, way: Vec3, error: f64) {
        let key = [point.x, point.y, point.z].map(|value| (value / self.size).floor() as i64);
        let number = *self.numbers.entry(key).or_insert(self.sums.len());
        if number == self.sums.len() {
            self.sums.push((Vec3::ZERO, Vec3::ZERO, 0.0, 0.0));
        }
        let (points, ways, errors, count) = &mut self.sums[number];
        *points += point - Point3::ORIGIN;
        *ways += way;
        *errors += error;
        *count += 1.0;
    }

    fn finish(self) -> (PointCloud, Vec<f64>) {
        let sums = self.sums.iter();
        let points = sums
            .clone()
            .map(|(point, _, _, count)| Point3::ORIGIN + *point / *count);
        let cloud = PointCloud {
            points: points.collect(),
            normals: sums.clone().map(|(_, way, _, _)| *way).collect(),
        };
        (
            cloud,
            sums.map(|(_, _, error, count)| error / count).collect(),
        )
    }
}

/// The mean of a point and those of other pairs that show it, and its standard error.
///
/// # References
///
/// - [Standard error](https://en.wikipedia.org/wiki/Standard_error)
fn confirmed(
    maps: &[(Pair, Disparities)],
    own: usize,
    point: Point3,
    error: f64,
) -> Option<(Point3, f64)> {
    let weight = 1.0 / (error * error);
    let (mut weights, mut shift, mut squares) = (weight, Vec3::ZERO, 0.0);
    let (mut agree, mut against) = (0, 0);
    for (number, (pair, map)) in maps.iter().enumerate() {
        if number == own {
            continue;
        }
        let Some((x, y, expected)) = pair.seen(point) else {
            continue;
        };
        let Some(found) = map.at(x, y) else {
            continue;
        };
        if (found - expected).abs() <= AGREE {
            let (other, error) = pair.point(x, y, found);
            // Only along the line of sight, because the pixel is not exactly that of the point.
            let way = (point - pair.positions[0]).normalized()?;
            let along = way * way.dot(other - point);
            let weight = 1.0 / (error * error);
            weights += weight;
            shift += along * weight;
            squares += along.norm_squared();
            agree += 1;
        } else if found < expected {
            // It sees something behind the point.
            against += 1;
        }
    }
    (agree > 0 && agree >= against).then(|| {
        // A difference has the error of both, and the mean of several has less than each of them.
        let count = f64::from(agree + 1);
        let error = (squares / f64::from(agree) / (2.0 * count)).sqrt();
        (point + shift / weights, error)
    })
}

/// The smallest, the best and the largest angle between two photos that are compared, in radians:
/// about 4°, 15° and 35°.
pub const ANGLES: [f64; 3] = [0.07, 0.26, 0.6];

/// The pairs of photos to compare: each one with those that see the object from a slightly
/// different side.
///
/// A small angle makes the distance uncertain, and with a large one the photos look too different.
fn neighbours(views: &[View], object: Point3) -> Vec<[usize; 2]> {
    /// Neighbours of each photo.
    const MOST: usize = 3;
    let ways: Vec<Vec3> = views
        .iter()
        .map(|view| view.pose.position - object)
        .collect();
    let mut chosen = Vec::new();
    for (i, way) in ways.iter().enumerate() {
        let others = ways.iter().enumerate().filter(|(j, _)| *j != i);
        let mut others: Vec<(f64, usize)> = others
            .map(|(j, other)| (way.angle_to(*other), j))
            .filter(|(angle, _)| *angle > ANGLES[0] && *angle < ANGLES[2])
            .map(|(angle, j)| ((angle - ANGLES[1]).abs(), j))
            .collect();
        others.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        chosen.extend(
            others
                .iter()
                .take(MOST)
                .map(|(_, j)| [i.min(*j), i.max(*j)]),
        );
    }
    chosen.sort_unstable();
    chosen.dedup();
    chosen
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::photos::camera::{Lens, Pose};
    use crate::photos::photo::Photo;
    use crate::{Options, reconstruct};
    use slicerin_kernel::{Point2, Rotation3, Tolerance, Vec2};

    /// Real photos with known cameras: `temple` or `dino` of the Middlebury multi-view benchmark.
    /// `MVIEW` is the folder of a set, and `MVIEW_OUT` the PLY file for its points.
    #[test]
    #[ignore = "needs the photos of the benchmark"]
    #[allow(clippy::print_stdout)]
    fn multi_view() {
        use std::fmt::Write as _;
        let folder = std::path::PathBuf::from(std::env::var("MVIEW").unwrap());
        let list = std::fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().path());
        let list = list
            .into_iter()
            .find(|p| p.to_string_lossy().ends_with("_par.txt"))
            .unwrap();
        let mut views = Vec::new();
        for line in std::fs::read_to_string(list).unwrap().lines().skip(1) {
            let mut words = line.split_whitespace();
            let picture = image::open(folder.join(words.next().unwrap()))
                .unwrap()
                .to_luma8();
            let v: Vec<f64> = words.map(|word| word.parse().unwrap()).collect();
            let row = |i: usize| Vec3::new(v[9 + 3 * i], v[10 + 3 * i], v[11 + 3 * i]);
            let axes = [row(0), row(1), row(2)];
            let rotation = Rotation3::from_axes(axes).unwrap().inverse();
            let shift = Vec3::new(v[18], v[19], v[20]) * 1000.0;
            let (width, height) = (picture.width() as usize, picture.height() as usize);
            let values = picture.into_raw();
            views.push(View {
                photo: Photo::new(width, height, values, 0).unwrap(),
                lens: Lens {
                    focal: Vec2::new(v[0], v[4]),
                    center: Point2::new(v[2], v[5]),
                    bend: [0.0; 2],
                },
                pose: Pose {
                    position: Point3::ORIGIN - rotation.inverse() * shift,
                    rotation,
                },
            });
        }
        let is_dino = folder.to_string_lossy().contains("dino");
        let bounds = if is_dino {
            [[-21.897, 21.126, -17.845], [50.897, 108.227, 55.495]]
        } else {
            [[-23.121, -38.009, -91.940], [78.626, 121.636, -17.395]]
        };
        let corners = bounds.map(|[x, y, z]| Point3::new(x, y, z));
        let object = Bounds3::from_points(corners)
            .unwrap()
            .expanded(3.0)
            .unwrap();
        let start = std::time::Instant::now();
        let measured = measure(&views, object, 600, &mut |_| Ok(())).unwrap();
        println!(
            "{} pairs, {} points, error {:.3} mm, {:.1} s",
            measured.pairs,
            measured.cloud.points.len(),
            measured.error,
            start.elapsed().as_secs_f64()
        );
        println!("box {:?} of {bounds:?}", measured.cloud.bounds());
        let made = reconstruct(
            &[measured.cloud],
            &Options {
                detail: Some(3.5 * measured.error),
                ..Options::default()
            },
            &Tolerance::default(),
            &mut |_| Ok(()),
        )
        .unwrap();
        let report = made.report;
        println!(
            "noise {:.3}, detail {:.3}, within {:.3} and {:.3}, guessed {:.3}, box {:?}",
            report.noise,
            report.detail,
            report.usual_distance,
            report.largest_distance,
            report.guessed,
            made.solid.bounds()
        );
        if let Ok(out) = std::env::var("MVIEW_OUT") {
            let mesh = made.solid.mesh();
            let mut text = format!(
                "ply\nformat ascii 1.0\nelement vertex {}\nproperty float x\nproperty float y\nproperty float z\nelement face {}\nproperty list uchar int vertex_indices\nend_header\n",
                mesh.vertices().len(),
                mesh.triangles().len()
            );
            for p in mesh.vertices() {
                writeln!(text, "{} {} {}", p.x, p.y, p.z).unwrap();
            }
            for [a, b, c] in mesh.triangles() {
                writeln!(text, "3 {a} {b} {c}").unwrap();
            }
            std::fs::write(out, text).unwrap();
        }
    }
}
