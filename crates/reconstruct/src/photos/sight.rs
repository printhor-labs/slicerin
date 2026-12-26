//! What a photo shows of the sheet, which tells whether it is good before all others are there.

use std::collections::BTreeMap;

use slicerin_kernel::{Point2, Point3, Vec3};

use super::calibrate::{Camera, cameras};
use super::markers::{Mark, marks};
use super::object::{PhotoUse, judged};
use super::photo::Photo;
use super::picture::Picture;
use super::sheet::MARKS;
use super::views::ANGLES;
use crate::samples::median;

/// Two photos can only be compared if the angle between them is in this range, in radians.
pub const COMPARABLE: [f64; 2] = [ANGLES[0], ANGLES[2]];

/// What is found in a photo. It is small, so that it can be kept instead of the photo.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sight {
    /// Number of columns and rows, with the longer side first.
    pub size: [usize; 2],
    /// The number of its lens, see [`Photo::new`].
    pub lens: u32,
    /// The marks of the sheet: their numbers, and their corners in pixels.
    pub marks: Vec<(usize, [[f64; 2]; 4])>,
    /// Over how many pixels a sharp edge is spread. It is zero if there are no marks.
    pub blur: f64,
}

/// Where a photo was taken and what it is good for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stand {
    /// Whether a reconstruction would use it.
    pub usable: PhotoUse,
    /// Whether it is blurred, so that details are lost.
    pub is_blurred: bool,
    /// From the middle of the sheet to the camera, in mm. X goes to the right of the sheet, Y to
    /// its upper edge and Z up.
    pub way: Option<Vec3>,
}

impl Sight {
    /// Looks for the marks of a photo.
    pub fn of(mut photo: Photo) -> Self {
        level(&mut photo);
        Self::in_photo(&photo)
    }

    /// The same for one that [`level`] has turned.
    pub(super) fn in_photo(photo: &Photo) -> Self {
        let picture = photo.picture();
        let found = marks(&picture);
        Self {
            size: [photo.width(), photo.height()],
            lens: photo.lens(),
            blur: blur(&picture, &found),
            marks: found
                .iter()
                .map(|mark| (mark.number, mark.corners.map(|corner| [corner.x, corner.y])))
                .collect(),
        }
    }

    /// Its marks, without those that cannot be there.
    fn marks(&self) -> Vec<Mark> {
        let known = self.marks.iter().filter(|(number, corners)| {
            *number < MARKS && corners.iter().flatten().all(|value| value.is_finite())
        });
        known
            .map(|(number, corners)| Mark {
                number: *number,
                corners: corners.map(|[x, y]| Point2::new(x, y)),
            })
            .collect()
    }

    /// An edge that is spread over more pixels than this is not sharp. The points are measured
    /// with about 600 pixels along the object, which fills a third of a photo or more.
    fn most_blur(&self) -> f64 {
        (0.0035 * self.size[0] as f64).max(3.5)
    }
}

/// Photos that were taken with the phone upright may be stored so. Then their pixels are turned,
/// but the camera is the same.
pub(super) fn level(photo: &mut Photo) {
    if photo.height() > photo.width() {
        photo.turn();
    }
}

/// The cameras of photos, where they are known. Those of the same lens are calculated together.
pub(super) fn located(sights: &[Sight]) -> Vec<Option<Camera>> {
    let mut groups: BTreeMap<([usize; 2], u32), Vec<usize>> = BTreeMap::new();
    for (number, sight) in sights.iter().enumerate() {
        let key = (sight.size, sight.lens);
        groups.entry(key).or_default().push(number);
    }
    let mut known: Vec<Option<Camera>> = vec![None; sights.len()];
    for ((size, _), numbers) in groups {
        let marks: Vec<_> = numbers.iter().map(|i| sights[*i].marks()).collect();
        if let Some(cameras) = cameras(&marks, size) {
            for (number, camera) in numbers.into_iter().zip(cameras) {
                known[number] = camera;
            }
        }
    }
    known
}

/// Tells where photos were taken, and which of them a reconstruction would use. The more there are,
/// the better the lens is known.
pub fn stands(sights: &[Sight]) -> Vec<Stand> {
    let cameras = located(sights).into_iter();
    let stands = cameras.zip(sights).map(|(camera, sight)| Stand {
        usable: judged(camera.as_ref(), sight),
        is_blurred: sight.blur > sight.most_blur(),
        way: camera.map(|camera| camera.pose.position - Point3::ORIGIN),
    });
    stands.collect()
}

/// Over how many pixels the edges of the marks are spread: the contrast divided by the largest
/// slope across the edge. The marks are printed with sharp edges, so it is the camera that blurs
/// them, whatever the object looks like. A photo that was moved is only blurred in one direction,
/// so the worse half of the edges counts.
///
/// # References
///
/// - P. Marziliano et al. (2002), *A no-reference perceptual blur metric*,
///   [doi:10.1109/ICIP.2002.1038902](https://doi.org/10.1109/ICIP.2002.1038902)
fn blur(picture: &Picture, marks: &[Mark]) -> f64 {
    /// Distance between two values across the edge, in pixels.
    const STEP: f64 = 0.5;
    let mut across: [Vec<f64>; 2] = [Vec::new(), Vec::new()];
    for mark in marks {
        for side in 0..4 {
            let (from, to) = (mark.corners[side], mark.corners[(side + 1) % 4]);
            let Some(way) = (to - from).normalized() else {
                continue;
            };
            let out = way.perpendicular();
            // Up to the middle of the black border and as far to the outside.
            let reach = (from.distance(to) / 14.0).max(3.0);
            let count = (2.0 * reach / STEP) as i32;
            for part in [0.3, 0.5, 0.7] {
                let middle = from.lerp(to, part);
                let values = (0..=count)
                    .map(|i| picture.at(middle + out * (f64::from(i) * STEP - reach)))
                    .collect::<Option<Vec<f32>>>();
                let Some(values) = values else { continue };
                let low = values.iter().copied().fold(f32::INFINITY, f32::min);
                let high = values.iter().copied().fold(0.0, f32::max);
                // Two steps make a pixel, which hides the noise.
                let slopes = values.windows(3).map(|three| (three[2] - three[0]).abs());
                let slope = slopes.fold(0.0, f32::max);
                if slope > 0.0 && high - low > 20.0 {
                    let is_flat = way.x.abs() > way.y.abs();
                    across[usize::from(is_flat)].push(f64::from((high - low) / slope));
                }
            }
        }
    }
    let [upright, flat] = across.map(|widths| {
        if widths.is_empty() {
            0.0
        } else {
            median(widths)
        }
    });
    upright.max(flat)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::photos::{scene, sheet};

    fn photo(around: f64, up: f64) -> Photo {
        let pose = scene::pose(around, up, 240.0);
        scene::photo(scene::lens(), pose, &sheet::brightness).photo
    }

    /// The mean of some pixels in a row, as if the camera had moved.
    fn moved(photo: &Photo, pixels: isize) -> Photo {
        let picture = photo.picture();
        let row = |y: usize| {
            let picture = &picture;
            (0..photo.width() as isize).map(move |x| {
                let sum: f32 = (0..pixels).map(|i| picture.near(x + i, y as isize)).sum();
                (sum / pixels as f32) as u8
            })
        };
        let brightness = (0..photo.height()).flat_map(row).collect();
        Photo::new(photo.width(), photo.height(), brightness, 0).unwrap()
    }

    #[test]
    fn a_photo_tells_where_it_was_taken() {
        for (around, up) in [(0.0, 32.0), (100.0, 32.0), (250.0, 60.0)] {
            // Alone, and with others.
            let one = Sight::of(photo(around, up));
            let more = [one.clone(), Sight::of(photo(around + 20.0, up))];
            for sights in [&more[..1], &more] {
                let stand = stands(sights)[0];
                assert!(matches!(stand.usable, PhotoUse::Used(_)), "{stand:?}");
                assert!(!stand.is_blurred, "{}", one.blur);
                let real = scene::pose(around, up, 240.0).position - Point3::ORIGIN;
                let angle = stand.way.unwrap().angle_to(real).to_degrees();
                assert!(angle < 2.0, "{angle}");
            }
        }
    }

    #[test]
    fn a_moved_photo_is_blurred() {
        let sharp = photo(30.0, 40.0);
        let blurs = [1, 3, 6].map(|pixels| Sight::of(moved(&sharp, pixels)));
        assert!(blurs[0].blur < blurs[1].blur && blurs[1].blur < blurs[2].blur);
        assert!(!stands(&blurs[..1])[0].is_blurred);
        assert!(stands(&blurs[2..])[0].is_blurred, "{}", blurs[2].blur);
    }

    #[test]
    fn a_photo_of_something_else_is_not_usable() {
        let sight = Sight::of(Photo::new(64, 48, vec![128; 64 * 48], 0).unwrap());
        let [stand] = stands(&[sight])[..] else {
            panic!("one photo")
        };
        assert_eq!(stand.usable, PhotoUse::TooFewMarks(0));
        assert_eq!(stand.way, None);
        assert!(!stand.is_blurred);
    }
}
