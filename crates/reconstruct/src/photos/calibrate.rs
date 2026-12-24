//! Where photos were taken and how their lens maps space to pixels, from the marks of the sheet.

use slicerin_kernel::{Point2, Point3, Rotation3, Vec2, Vec3};

use super::camera::{Lens, Pose};
use super::homography::Homography;
use super::markers::Mark;
use super::sheet;
use crate::samples::median;
use crate::symmetric::solve;

/// Fewer marks do not fix the place of a photo.
pub const FEWEST_MARKS: usize = 4;

/// What is known about the camera of a photo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub lens: Lens,
    pub pose: Pose,
    /// Typical distance of the corners of the marks from where they should be, in pixels.
    pub error: f64,
}

/// Numbers of the lens that all photos share, and those of each photo.
const SHARED: usize = 5;
const OWN: usize = 7;
const ALL: usize = SHARED + OWN;

/// The camera of one photo while it is improved.
#[derive(Debug, Clone, Copy)]
struct Photo {
    pose: Pose,
    /// The camera focuses again for each photo, which changes the size of the picture a little.
    zoom: f64,
}

type Corners = Vec<(Point3, Point2)>;

/// Finds the cameras of photos of the sheet that were taken with one lens. `size` is that of the
/// photos in pixels. The result has `None` for photos with too few marks, and is `None` as a whole
/// if no photo is usable.
///
/// The first values come from how the plane of the sheet looks in each photo. Then all numbers are
/// changed together until the corners of the marks are where the photos show them. Corners that are
/// far away, because something covers a part of them, hardly count.
///
/// # References
///
/// - Z. Zhang (2000), *A flexible new technique for camera calibration*,
///   [doi:10.1109/34.888718](https://doi.org/10.1109/34.888718)
/// - B. Triggs et al. (2000), *Bundle adjustment: a modern synthesis*,
///   [doi:10.1007/3-540-44480-7_21](https://doi.org/10.1007/3-540-44480-7_21)
pub fn cameras(marks: &[Vec<Mark>], size: [usize; 2]) -> Option<Vec<Option<Camera>>> {
    let center = Point2::new((size[0] as f64 - 1.0) / 2.0, (size[1] as f64 - 1.0) / 2.0);
    let longest = size[0].max(size[1]) as f64;
    let photos: Vec<Option<(Corners, Homography)>> = marks
        .iter()
        .map(|marks| {
            let all = marks.iter().flat_map(|mark| {
                let places = sheet::corners(mark.number).map(|p| Point3::new(p.x, p.y, 0.0));
                places.into_iter().zip(mark.corners)
            });
            let corners: Corners = all.collect();
            let flat = |(place, pixel): &(Point3, Point2)| (Point2::new(place.x, place.y), *pixel);
            let map = Homography::new(corners.iter().map(flat))?;
            (marks.len() >= FEWEST_MARKS).then_some((corners, map))
        })
        .collect();
    let known = || photos.iter().flatten();
    let focal = focal(known().map(|(_, map)| map), center, longest);
    let lens = Lens {
        focal: Vec2::new(focal, focal),
        center,
        bend: [0.0; 2],
    };
    let corners: Vec<&Corners> = known().map(|(corners, _)| corners).collect();
    let starts = known().map(|(_, map)| pose(map, &lens).map(|pose| Photo { pose, zoom: 1.0 }));
    let starts: Vec<Photo> = starts.collect::<Option<_>>()?;
    if starts.is_empty() {
        return None;
    }
    let (lens, found) = adjusted(lens, starts, &corners, longest);
    let mut found = found.into_iter().zip(corners).map(|(photo, corners)| {
        let lens = zoomed(&lens, photo.zoom);
        let errors = corners.iter().filter_map(|(place, pixel)| {
            Some(lens.pixel(photo.pose.seen(*place))?.distance(*pixel))
        });
        Camera {
            lens,
            pose: photo.pose,
            error: median(errors.collect()),
        }
    });
    Some(
        photos
            .iter()
            .map(|photo| photo.as_ref().and_then(|_| found.next()))
            .collect(),
    )
}

fn zoomed(lens: &Lens, zoom: f64) -> Lens {
    Lens {
        focal: lens.focal * zoom,
        ..*lens
    }
}

/// The focal length in pixels with which the directions of X and Y of the sheet are at right angles
/// and equally long in all photos.
///
/// # References
///
/// - Z. Zhang (2000), *A flexible new technique for camera calibration*,
///   [doi:10.1109/34.888718](https://doi.org/10.1109/34.888718)
fn focal<'a>(maps: impl Iterator<Item = &'a Homography>, center: Point2, longest: f64) -> f64 {
    let (mut products, mut squares) = (0.0, 0.0);
    for map in maps {
        let [x, y, _] = map.columns().map(|column| {
            // Relative to the middle, and with the longest side as the unit.
            let shift = center - Point2::ORIGIN;
            Vec3::new(
                column.x - shift.x * column.z,
                column.y - shift.y * column.z,
                column.z * longest,
            )
        });
        let size = x.norm_squared() + y.norm_squared();
        if size.is_nan() || size <= 0.0 {
            continue;
        }
        // Each one is `flat / focal² + deep = 0`.
        let flat = |a: Vec3, b: Vec3| (a.x * b.x + a.y * b.y) / size;
        let deep = |a: Vec3, b: Vec3| a.z * b.z / size;
        for (flat, deep) in [
            (flat(x, y), deep(x, y)),
            (flat(x, x) - flat(y, y), deep(x, x) - deep(y, y)),
        ] {
            products -= flat * deep;
            squares += flat * flat;
        }
    }
    let ratio = (squares / products).sqrt();
    // Between a very wide lens and a long one. Photos from straight above say nothing about it.
    let usual = 0.75;
    longest
        * if ratio.is_finite() {
            ratio.clamp(0.4, 5.0)
        } else {
            usual
        }
}

/// Where the camera is if it sees the sheet like this.
fn pose(map: &Homography, lens: &Lens) -> Option<Pose> {
    let shift = lens.center - Point2::ORIGIN;
    let [x, y, middle] = map.columns().map(|column| {
        let flat = Vec2::new(column.x - shift.x * column.z, column.y - shift.y * column.z);
        Vec3::new(flat.x / lens.focal.x, flat.y / lens.focal.y, column.z)
    });
    // The sheet is in front of the camera.
    let size = (x.norm() * y.norm()).sqrt() * if middle.z < 0.0 { -1.0 } else { 1.0 };
    let (x, y, middle) = (x / size, y / size, middle / size);
    let up = x.cross(y).normalized()?;
    // The same error on both sides makes them stand at right angles.
    let between = (x.normalized()? + y.normalized()?).normalized()?;
    let aside = up.cross(between);
    let axes = [
        (between - aside).normalized()?,
        (between + aside).normalized()?,
        up,
    ];
    let rotation = Rotation3::from_axes(axes)?;
    Some(Pose {
        position: Point3::ORIGIN - rotation.inverse() * middle,
        rotation,
    })
}

fn moved_lens(lens: &Lens, change: &[f64; SHARED], longest: f64) -> Lens {
    Lens {
        focal: lens.focal * (1.0 + change[0]),
        center: lens.center + Vec2::new(change[1], change[2]) * longest,
        bend: [lens.bend[0] + change[3], lens.bend[1] + change[4]],
    }
}

fn moved_photo(photo: &Photo, change: &[f64; OWN], far: f64) -> Photo {
    let turn = Vec3::new(change[0], change[1], change[2]);
    let rotation = Rotation3::from_axis_angle(turn, turn.norm())
        .map_or(photo.pose.rotation, |turn| turn * photo.pose.rotation);
    let step = Vec3::new(change[3], change[4], change[5]) * far;
    Photo {
        pose: Pose {
            position: photo.pose.position + step,
            rotation,
        },
        zoom: photo.zoom * (1.0 + change[6]),
    }
}

/// How far the focal length of a photo usually is from that of all, as a part of it.
const FOCUS: f64 = 0.004;

fn miss(lens: &Lens, photo: &Photo, place: Point3, pixel: Point2) -> Option<Vec2> {
    Some(zoomed(lens, photo.zoom).pixel(photo.pose.seen(place))? - pixel)
}

/// The sum that becomes smallest. Distances far above `usual` count only a little more than others.
fn cost(
    lens: &Lens,
    photos: &[Photo],
    corners: &[&Corners],
    usual: f64,
    (middle, longest): (Point2, f64),
) -> f64 {
    let each = photos.iter().zip(corners).map(|(photo, corners)| {
        let misses = corners.iter().map(|(place, pixel)| {
            let square =
                miss(lens, photo, *place, *pixel).map_or(f64::INFINITY, Vec2::norm_squared);
            libm::log1p(square / (usual * usual))
        });
        let focus = (photo.zoom - 1.0) / FOCUS;
        misses.sum::<f64>() + focus * focus
    });
    each.sum::<f64>()
        + unusual(lens, middle, longest)
            .iter()
            .map(|part| part * part)
            .sum::<f64>()
}

/// How unusual the middle and the bend of a lens are, each as a part of what is usual. It only
/// matters if the photos say little about them.
fn unusual(lens: &Lens, middle: Point2, longest: f64) -> [f64; SHARED] {
    let shift = (lens.center - middle) / (USUAL[1] * longest);
    [
        0.0,
        shift.x,
        shift.y,
        lens.bend[0] / USUAL[3],
        lens.bend[1] / USUAL[4],
    ]
}

/// What is usual for the numbers of a lens: the focal length and its middle as parts of the longest
/// side of the photo, and the bend.
const USUAL: [f64; SHARED] = [f64::INFINITY, 0.02, 0.02, 0.2, 0.5];

/// Least squares for all numbers, in steps. The photos only depend on each other through the lens,
/// so each one is solved by itself first.
///
/// # References
///
/// - B. Triggs et al. (2000), *Bundle adjustment: a modern synthesis*,
///   [doi:10.1007/3-540-44480-7_21](https://doi.org/10.1007/3-540-44480-7_21)
/// - D. W. Marquardt (1963), *An algorithm for least-squares estimation of nonlinear parameters*,
///   [doi:10.1137/0111030](https://doi.org/10.1137/0111030)
/// - [Schur complement](https://en.wikipedia.org/wiki/Schur_complement)
fn adjusted(
    mut lens: Lens,
    mut photos: Vec<Photo>,
    corners: &[&Corners],
    longest: f64,
) -> (Lens, Vec<Photo>) {
    const ROUNDS: usize = 60;
    let middle = lens.center;
    let mut damping = 1e-3;
    for round in 0..ROUNDS {
        let misses = photos.iter().zip(corners).flat_map(|(photo, corners)| {
            let lens = &lens;
            corners
                .iter()
                .filter_map(move |(place, pixel)| Some(miss(lens, photo, *place, *pixel)?.norm()))
        });
        // The smallest that is possible for the corners of a mark.
        let usual = (2.0 * median(misses.collect())).max(0.1);
        let before = cost(&lens, &photos, corners, usual, (middle, longest));
        let equations = Equations::new(&lens, &photos, corners, usual, (middle, longest));
        let mut is_better = false;
        let mut gain = 0.0;
        while damping < 1e9 {
            if let Some((shared, own)) = equations.solved(damping) {
                let new_lens = moved_lens(&lens, &shared, longest);
                let moved = photos.iter().zip(corners).zip(&own);
                let new_photos: Vec<Photo> = moved
                    .map(|((photo, corners), change)| {
                        moved_photo(photo, change, distance(photo, corners))
                    })
                    .collect();
                let after = cost(&new_lens, &new_photos, corners, usual, (middle, longest));
                if after <= before {
                    (lens, photos) = (new_lens, new_photos);
                    gain = before - after;
                    is_better = true;
                    damping = (damping / 10.0).max(1e-12);
                    break;
                }
            }
            damping *= 10.0;
        }
        if !is_better || (round > 5 && gain < 1e-9 * before) {
            break;
        }
    }
    (lens, photos)
}

/// About how far the sheet is away, so that all numbers have a similar size.
fn distance(photo: &Photo, corners: &Corners) -> f64 {
    let middle = Point3::mean(corners.iter().map(|corner| corner.0));
    middle
        .map_or(1.0, |middle| middle.distance(photo.pose.position))
        .max(1.0)
}

/// The equations for the best change.
struct Equations {
    shared: [[f64; SHARED]; SHARED],
    shared_right: [f64; SHARED],
    photos: Vec<PhotoEquations>,
}

struct PhotoEquations {
    own: [[f64; OWN]; OWN],
    right: [f64; OWN],
    /// A row for each number of the lens.
    both: [[f64; OWN]; SHARED],
}

impl Equations {
    fn new(
        lens: &Lens,
        photos: &[Photo],
        corners: &[&Corners],
        usual: f64,
        (middle, longest): (Point2, f64),
    ) -> Self {
        /// Change of each number to find out how the pixels move.
        const STEP: f64 = 1e-6;
        let mut shared = [[0.0; SHARED]; SHARED];
        let mut shared_right = [0.0; SHARED];
        let changed = |sign: f64| {
            let lenses: [Lens; SHARED] = std::array::from_fn(|i| {
                let mut change = [0.0; SHARED];
                change[i] = sign * STEP;
                moved_lens(lens, &change, longest)
            });
            lenses
        };
        let lenses = [changed(1.0), changed(-1.0)];
        let mut equations = Vec::with_capacity(photos.len());
        for (photo, corners) in photos.iter().zip(corners) {
            let far = distance(photo, corners);
            let changed = |sign: f64| {
                let photos: [Photo; OWN] = std::array::from_fn(|i| {
                    let mut change = [0.0; OWN];
                    change[i] = sign * STEP;
                    moved_photo(photo, &change, far)
                });
                photos
            };
            let photos = [changed(1.0), changed(-1.0)];
            let mut sums = [[0.0; ALL]; ALL];
            let mut right = [0.0; ALL];
            for (place, pixel) in corners.iter() {
                let Some(here) = miss(lens, photo, *place, *pixel) else {
                    continue;
                };
                let at = |side: usize, i: usize| {
                    if i < SHARED {
                        miss(&lenses[side][i], photo, *place, *pixel)
                    } else {
                        miss(lens, &photos[side][i - SHARED], *place, *pixel)
                    }
                };
                let slopes: [Vec2; ALL] = std::array::from_fn(|i| match (at(0, i), at(1, i)) {
                    (Some(a), Some(b)) => (a - b) / (2.0 * STEP),
                    _ => Vec2::ZERO,
                });
                let weight = 1.0 / (usual * usual + here.norm_squared());
                for i in 0..ALL {
                    right[i] -= weight * slopes[i].dot(here);
                    for j in 0..ALL {
                        sums[i][j] += weight * slopes[i].dot(slopes[j]);
                    }
                }
            }
            let zoom = ALL - 1;
            sums[zoom][zoom] += photo.zoom * photo.zoom / (FOCUS * FOCUS);
            right[zoom] -= photo.zoom * (photo.zoom - 1.0) / (FOCUS * FOCUS);
            for i in 0..SHARED {
                shared_right[i] += right[i];
                for j in 0..SHARED {
                    shared[i][j] += sums[i][j];
                }
            }
            equations.push(PhotoEquations {
                own: std::array::from_fn(|i| std::array::from_fn(|j| sums[SHARED + i][SHARED + j])),
                right: std::array::from_fn(|i| right[SHARED + i]),
                both: std::array::from_fn(|i| std::array::from_fn(|j| sums[i][SHARED + j])),
            });
        }
        let far = unusual(lens, middle, longest);
        for (i, (far, usual)) in far.into_iter().zip(USUAL).enumerate() {
            // The middle changes in parts of the longest side, so its unit is the same.
            shared[i][i] += 1.0 / (usual * usual);
            shared_right[i] -= far / usual;
        }
        Self {
            shared,
            shared_right,
            photos: equations,
        }
    }

    fn solved(&self, damping: f64) -> Option<([f64; SHARED], Vec<[f64; OWN]>)> {
        let mut shared = damped(self.shared, damping);
        let mut shared_right = self.shared_right;
        let mut parts = Vec::with_capacity(self.photos.len());
        for photo in &self.photos {
            let own = damped(photo.own, damping);
            let alone = solve(own, photo.right)?;
            let mut each = [[0.0; OWN]; SHARED];
            for (each, both) in each.iter_mut().zip(photo.both) {
                *each = solve(own, both)?;
            }
            for i in 0..SHARED {
                shared_right[i] -= dot(&photo.both[i], &alone);
                for j in 0..SHARED {
                    shared[i][j] -= dot(&photo.both[i], &each[j]);
                }
            }
            parts.push((alone, each));
        }
        let change = solve(shared, shared_right)?;
        let own = parts.into_iter().map(|(alone, each)| {
            std::array::from_fn(|i| {
                alone[i] - (0..SHARED).map(|j| each[j][i] * change[j]).sum::<f64>()
            })
        });
        Some((change, own.collect()))
    }
}

fn dot(a: &[f64; OWN], b: &[f64; OWN]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

fn damped<const N: usize>(mut matrix: [[f64; N]; N], damping: f64) -> [[f64; N]; N] {
    for (i, row) in matrix.iter_mut().enumerate() {
        row[i] *= 1.0 + damping;
    }
    matrix
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::photos::{markers, scene};

    #[test]
    fn cameras_are_found() {
        let real = scene::lens();
        let places: Vec<(f64, f64)> = (0..8)
            .map(|i| (f64::from(i) * 45.0, if i % 2 == 0 { 35.0 } else { 60.0 }))
            .collect();
        let mut views = Vec::new();
        for (i, (around, up)) in places.iter().enumerate() {
            let lens = zoomed(&real, if i % 3 == 0 { 1.004 } else { 0.998 });
            views.push(scene::photo(
                lens,
                scene::pose(*around, *up, 330.0),
                &sheet::brightness,
            ));
        }
        let marks: Vec<Vec<Mark>> = views
            .iter()
            .map(|view| markers::marks(&view.photo.picture()))
            .collect();
        let found = cameras(&marks, [640, 480]).unwrap();
        for (view, camera) in views.iter().zip(&found) {
            let camera = camera.unwrap();
            // What matters is where points of the object are seen.
            let mut worst: f64 = 0.0;
            for corner in 0..8 {
                let half = |bit: i32, half: f64| if corner >> bit & 1 == 0 { -half } else { half };
                let corner = Point3::new(half(0, 22.0), half(1, 15.0), 20.0 + half(2, 20.0));
                let real = view.lens.pixel(view.pose.seen(corner)).unwrap();
                let seen = camera.lens.pixel(camera.pose.seen(corner)).unwrap();
                worst = worst.max(real.distance(seen));
            }
            assert!(worst < 0.3 && camera.error < 0.25);
        }
    }

    #[test]
    fn photos_without_the_sheet_have_no_camera() {
        assert_eq!(cameras(&[Vec::new(), Vec::new()], [640, 480]), None);
    }
}
