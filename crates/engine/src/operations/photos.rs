//! Whether photos of an object are good, while they are taken.
//!
//! [`look_at_photo`] reads one photo and keeps only what is needed of it, a [`PhotoLook`].
//! [`check_looks`] compares all of them, so that a new photo never needs the others again.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::Monitor;
use slicerin_formats::photo;
use slicerin_kernel::Vec3;
use slicerin_reconstruct::{COMPARABLE, Photo, PhotoUse, Sight, stands};

use super::{Bytes, Effect, NamedFile, Operation};
use crate::error::OperationError;
use crate::session::Session;

/// Photos that usually show an object well.
const ENOUGH: usize = 20;
/// Photos from high up that are needed to see the top.
const ENOUGH_ABOVE: usize = 4;
/// From this angle above the table a photo is one from above, in degrees.
const ABOVE: f64 = 48.0;
/// A step around the object that is larger than this leaves a gap, in degrees. The photos on both
/// sides of it could still be compared, but nothing would confirm them.
const LARGEST_STEP: f64 = 28.0;
/// The best step from one photo to the next, in degrees.
const BEST_STEP: f64 = 15.0;
/// Up to which part of the best step a new photo shows little more than those that are there.
const LEAST_STEP: f64 = 0.7;

/// Tells whether photos of an object on the printed sheet are good, before it is made of them: which
/// ones are blurred or show too little of the sheet, how they fit to each other, and from where
/// others are missing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckPhotos {
    /// The photos (JPEG or PNG), in the order in which they were taken.
    pub photos: Vec<NamedFile>,
}

/// What a check of photos found.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct PhotoCheck {
    /// Each photo, in their order.
    pub photos: Vec<CheckedPhoto>,
    /// How many of them can be used.
    pub good: usize,
    /// How many of these look down from above, at more than 48° above the table.
    pub from_above: usize,
    /// The sides around the object from which photos are missing.
    pub gaps: Vec<PhotoGap>,
    /// Whether they are enough for a good result.
    pub is_enough: bool,
    /// What to do next.
    pub next: PhotoStep,
}

/// How good a photo is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CheckedPhoto {
    /// Name of the file.
    pub file: String,
    /// How good it is.
    pub verdict: PhotoVerdict,
    /// The same as a sentence.
    pub message: String,
    /// Where the camera was, if that is known.
    pub place: Option<PhotoPlace>,
    /// The smallest angle between it and another photo that can be used, in degrees.
    pub nearest_deg: Option<f64>,
}

/// From which side a photo was taken, seen from the middle of the sheet.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PhotoPlace {
    /// The direction around the object, from 0 to 360 degrees. Zero is the right side of the
    /// sheet, and 90 its upper edge.
    pub around_deg: f64,
    /// The angle above the table, in degrees. 90 is straight from above.
    pub up_deg: f64,
}

/// A part of the circle around the object without photos.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PhotoGap {
    /// Where it starts, in degrees around the object as in `around_deg`.
    pub from_deg: f64,
    /// How wide it is, in degrees. It goes on to larger angles.
    pub width_deg: f64,
}

/// How good a photo is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PhotoVerdict {
    /// It fits to the others.
    Good,
    /// It is fine, but shows almost the same as an earlier one.
    Repeated,
    /// It is fine, but so far from all others that nothing can be compared with it yet.
    Apart,
    /// The camera moved, or it was out of focus.
    Blurred,
    /// It shows too few marks of the printed sheet.
    FewMarks,
    /// The marks are not where they should be: the sheet is bent, or the camera zoomed.
    Unclear,
    /// The file is not a photo that can be read.
    Unreadable,
}

impl PhotoVerdict {
    /// Whether the photo helps to make the object. Others should be taken again.
    pub fn is_usable(self) -> bool {
        matches!(self, Self::Good | Self::Repeated | Self::Apart)
    }
}

impl fmt::Display for PhotoVerdict {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Good => "It fits to the others.",
            Self::Repeated => "It is almost the same as another one.",
            Self::Apart => "It is far from the others: take one in between.",
            Self::Blurred => "It is blurred: hold the camera still.",
            Self::FewMarks => "It shows too few marks: more of the sheet must be visible.",
            Self::Unclear => {
                "Its marks do not fit to the others: the sheet must be flat, and do not zoom."
            }
            Self::Unreadable => "It cannot be read.",
        })
    }
}

/// What to do while photos are taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PhotoStep {
    /// Take the first one.
    #[default]
    Start,
    /// Take the next one a step further around the object.
    GoAround,
    /// All sides are there. Take some from higher up.
    GoUp,
    /// More photos make it better, from any side.
    Add,
    /// There are enough photos.
    Finish,
}

impl fmt::Display for PhotoStep {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Start => "Take the first photo from about 30° above the table.",
            Self::GoAround => "Go on around the object, a small step for each photo.",
            Self::GoUp => "Now go around once more, looking down from higher up.",
            Self::Add => "All sides are there. Some more photos in between make it better.",
            Self::Finish => "These photos are enough. You can make the part.",
        })
    }
}

/// What was found in a photo. It takes the place of the photo in all later checks.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PhotoLook {
    /// `None` if it cannot be read.
    seen: Option<Seen>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Seen {
    size: [usize; 2],
    lens: u32,
    marks: Vec<(usize, [[f64; 2]; 4])>,
    blur: f64,
}

/// A small picture of a photo.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SmallPicture {
    /// Number of columns.
    pub width: usize,
    /// Number of rows.
    pub height: usize,
    /// Red, green and blue of each pixel, row by row from the top.
    pub rgb: Bytes,
}

/// Reads a photo. This takes up to a second. The picture has at most `longest` pixels on each side,
/// and is `None` if the photo cannot be read.
pub fn look_at_photo(content: &[u8], longest: u32) -> (PhotoLook, Option<SmallPicture>) {
    let Ok((read, small)) = photo::read_with_thumbnail(content, longest) else {
        return (PhotoLook::default(), None);
    };
    let look = look_at_pixels(read.width, read.height, read.brightness, read.lens);
    let small = SmallPicture {
        width: small.width,
        height: small.height,
        rgb: Bytes(small.rgb),
    };
    (look, Some(small))
}

/// The same for the picture of a camera that is running, one byte of brightness for each pixel.
pub fn look_at_frame(width: usize, height: usize, brightness: Vec<u8>) -> PhotoLook {
    look_at_pixels(width, height, brightness, 0)
}

fn look_at_pixels(width: usize, height: usize, brightness: Vec<u8>, lens: u32) -> PhotoLook {
    let photo = Photo::new(width, height, brightness, lens);
    PhotoLook {
        seen: photo.map(Sight::of).map(|sight| Seen {
            size: sight.size,
            lens: sight.lens,
            marks: sight.marks,
            blur: sight.blur,
        }),
    }
}

/// Compares photos with each other.
pub fn check_looks(looks: &[(String, PhotoLook)]) -> PhotoCheck {
    let sights: Vec<Sight> = looks
        .iter()
        .map(|(_, look)| match &look.seen {
            Some(seen) => Sight {
                size: seen.size,
                lens: seen.lens,
                marks: seen.marks.clone(),
                blur: seen.blur,
            },
            None => Sight::default(),
        })
        .collect();
    let mut photos: Vec<CheckedPhoto> = Vec::with_capacity(looks.len());
    for ((file, look), stand) in looks.iter().zip(stands(&sights)) {
        let verdict = match stand.usable {
            _ if look.seen.is_none() => PhotoVerdict::Unreadable,
            // A blurred one often has too few marks because of that.
            _ if stand.is_blurred => PhotoVerdict::Blurred,
            PhotoUse::TooFewMarks(_) => PhotoVerdict::FewMarks,
            PhotoUse::Unclear(_) => PhotoVerdict::Unclear,
            PhotoUse::Used(_) => PhotoVerdict::Good,
        };
        photos.push(CheckedPhoto {
            file: file.clone(),
            verdict,
            message: String::new(),
            place: stand.way.map(PhotoPlace::of),
            nearest_deg: None,
        });
    }
    compare(photos)
}

impl PhotoCheck {
    /// What remains if a photo is taken away.
    pub fn without(&self, index: usize) -> Self {
        let mut photos = self.photos.clone();
        if index < photos.len() {
            photos.remove(index);
        }
        compare(photos)
    }

    /// Whether what the camera shows now would be a good next photo, given a check of it alone.
    pub fn hint(&self, now: &CheckedPhoto) -> PhotoHint {
        let Some(place) = now.place.filter(|_| now.verdict.is_usable()) else {
            return PhotoHint::Problem(now.verdict);
        };
        let nearest = self
            .usable()
            .filter_map(|photo| photo.place)
            .map(|other| place.angle_to(other))
            .fold(f64::INFINITY, f64::min);
        if nearest < LEAST_STEP * BEST_STEP {
            PhotoHint::MoveOn
        } else if nearest.is_finite() && nearest > COMPARABLE[1].to_degrees() {
            PhotoHint::GoBack
        } else {
            PhotoHint::Take
        }
    }

    fn usable(&self) -> impl Iterator<Item = &CheckedPhoto> {
        self.photos.iter().filter(|photo| photo.verdict.is_usable())
    }
}

/// Whether to take a photo now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhotoHint {
    /// It would be a good one.
    Take,
    /// It would show almost the same as one that is there.
    MoveOn,
    /// It would be too far from those that are there.
    GoBack,
    /// It could not be used.
    Problem(PhotoVerdict),
}

impl fmt::Display for PhotoHint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Take => "Good. Hold it still.",
            Self::MoveOn => "Move a little around the object.",
            Self::GoBack => "Too far. Go back towards the last photo.",
            Self::Problem(PhotoVerdict::Blurred) => "Hold the camera still.",
            Self::Problem(PhotoVerdict::FewMarks) => {
                "Show the sheet with marks, with the object in the middle."
            }
            Self::Problem(_) => "The marks are not clear: the sheet must be flat.",
        })
    }
}

impl PhotoPlace {
    fn of(way: Vec3) -> Self {
        let flat = libm::hypot(way.x, way.y);
        Self {
            around_deg: libm::atan2(way.y, way.x).to_degrees().rem_euclid(360.0),
            up_deg: libm::atan2(way.z, flat).to_degrees(),
        }
    }

    fn way(self) -> Vec3 {
        let (around, up) = (self.around_deg.to_radians(), self.up_deg.to_radians());
        let flat = libm::cos(up);
        Vec3::new(
            flat * libm::cos(around),
            flat * libm::sin(around),
            libm::sin(up),
        )
    }

    /// The angle between two photos, seen from the object, in degrees.
    pub fn angle_to(self, other: Self) -> f64 {
        self.way().angle_to(other.way()).to_degrees()
    }
}

/// Finds out how photos fit to each other, whose places are known.
fn compare(mut photos: Vec<CheckedPhoto>) -> PhotoCheck {
    let [closest, farthest] = COMPARABLE.map(f64::to_degrees);
    let places: Vec<Option<PhotoPlace>> = photos
        .iter()
        .map(|photo| photo.place.filter(|_| photo.verdict.is_usable()))
        .collect();
    for (index, photo) in photos.iter_mut().enumerate() {
        photo.nearest_deg = None;
        if let Some(place) = places[index] {
            let others = places.iter().enumerate().filter(|(i, _)| *i != index);
            let angles = others.filter_map(|(i, other)| Some((i, place.angle_to((*other)?))));
            let nearest = angles.clone().map(|(_, angle)| angle).reduce(f64::min);
            photo.nearest_deg = nearest;
            photo.verdict = if angles
                .clone()
                .any(|(i, angle)| i < index && angle < closest)
            {
                PhotoVerdict::Repeated
            } else if nearest.is_some_and(|angle| angle > farthest) {
                PhotoVerdict::Apart
            } else {
                PhotoVerdict::Good
            };
        }
        photo.message = photo.verdict.to_string();
    }
    let places: Vec<PhotoPlace> = places.into_iter().flatten().collect();
    let good = places.len();
    let from_above = places.iter().filter(|place| place.up_deg > ABOVE).count();
    let gaps = gaps(&places);
    let next = if good == 0 {
        PhotoStep::Start
    } else if !gaps.is_empty() {
        PhotoStep::GoAround
    } else if from_above < ENOUGH_ABOVE {
        PhotoStep::GoUp
    } else if good < ENOUGH {
        PhotoStep::Add
    } else {
        PhotoStep::Finish
    };
    PhotoCheck {
        photos,
        good,
        from_above,
        gaps,
        is_enough: next == PhotoStep::Finish,
        next,
    }
}

/// The parts of the circle without photos. Those from almost straight above show all sides a
/// little, but none of them well, so they do not count.
fn gaps(places: &[PhotoPlace]) -> Vec<PhotoGap> {
    const STEEP: f64 = 75.0;
    let sides = places.iter().filter(|place| place.up_deg < STEEP);
    let mut around: Vec<f64> = sides.map(|place| place.around_deg).collect();
    around.sort_by(f64::total_cmp);
    let Some(first) = around.first() else {
        return Vec::new();
    };
    let ends = around[1..].iter().copied().chain([first + 360.0]);
    let steps = around.iter().zip(ends).map(|(from, to)| PhotoGap {
        from_deg: *from,
        width_deg: to - from,
    });
    steps.filter(|gap| gap.width_deg > LARGEST_STEP).collect()
}

impl Operation for CheckPhotos {
    type Response = PhotoCheck;
    const NAME: &'static str = "check_photos";
    const SUMMARY: &'static str = "Tells whether photos of an object on the printed sheet are good enough to make a part of them: which ones to take again, and from which sides photos are missing.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, _: &mut Session, monitor: &dyn Monitor) -> Result<PhotoCheck, OperationError> {
        let mut looks = Vec::with_capacity(self.photos.len());
        for (index, photo) in self.photos.iter().enumerate() {
            if monitor.is_cancelled() {
                return Err(OperationError::Cancelled);
            }
            monitor.progress(index as f64 / self.photos.len() as f64);
            looks.push((photo.name.clone(), look_at_photo(&photo.content.0, 0).0));
        }
        Ok(check_looks(&looks))
    }
}
