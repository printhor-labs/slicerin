//! Which pixels of a photo show the object, and not the sheet or what is around it.

use slicerin_kernel::{Bounds2, Bounds3, Point2, Point3, Vec2};

use super::camera::{Lens, Pose};
use super::cut::{Cut, STEPS};
use super::pair::View;
use super::photo::halved_colour;
use super::picture::Picture;
use super::sheet::{HALF, is_black};

/// Numbers of the cut for each unit of evidence.
const UNIT: f64 = 100.0;

/// What a pixel would show without the object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ground {
    White,
    Black,
    /// Next to an edge of a mark, so that a small error decides.
    Edge,
    /// Beside the marks: the margin, the table or the room.
    Other,
}

/// The part of a photo around the object, with half of its pixels in each direction or less.
pub struct Scene {
    lens: Lens,
    pose: Pose,
    /// The first pixel of the part, and its size.
    corner: [usize; 2],
    size: [usize; 2],
    picture: Picture,
    colour: Vec<[u8; 2]>,
    ground: Vec<Ground>,
}

/// How often each colour appears, as a part of all.
struct Colours(Vec<f32>);

/// Steps of the brightness, and of each of both colours.
const LIGHTS: usize = 32;
const TINTS: usize = 32;

fn bin(light: f32, [blue, red]: [u8; 2]) -> usize {
    let light = (light / 8.0) as usize;
    let tint = |value: u8| usize::from(value) * TINTS / 256;
    (light.min(LIGHTS - 1) * TINTS + tint(blue)) * TINTS + tint(red)
}

impl Colours {
    /// The colours of some pixels. Neighbouring ones are mixed, because few pixels do not have them
    /// all.
    ///
    /// # References
    ///
    /// - [Colour histogram](https://en.wikipedia.org/wiki/Color_histogram)
    /// - [Kernel density estimation](https://en.wikipedia.org/wiki/Kernel_density_estimation)
    fn new(bins: impl Iterator<Item = usize>) -> Self {
        /// As if so many pixels had any of the colours that are usual in a photo.
        const UNKNOWN: f32 = 50.0;
        const USUAL: f32 = 500.0;
        let mut counts = vec![0.0_f32; LIGHTS * TINTS * TINTS];
        let mut sum = UNKNOWN;
        for bin in bins {
            counts[bin] += 1.0;
            sum += 1.0;
        }
        for step in [1, TINTS, TINTS * TINTS] {
            let old = counts.clone();
            for (index, count) in counts.iter_mut().enumerate() {
                let place = index / step % TINTS;
                let before = if place > 0 {
                    old[index - step]
                } else {
                    old[index]
                };
                let after = if place + 1 < TINTS {
                    old[index + step]
                } else {
                    old[index]
                };
                *count = (before + 2.0 * old[index] + after) / 4.0;
            }
        }
        for count in &mut counts {
            *count = (*count + UNKNOWN / USUAL) / sum;
        }
        Self(counts)
    }
}

impl Scene {
    /// The part of a photo that shows a box, with a half of its pixels in each direction, or with a
    /// quarter. `None` if it does not show it.
    pub fn new(view: &View, object: Bounds3, is_small: bool) -> Option<Self> {
        let mut lens = view.lens.scaled(0.5);
        let (mut picture, mut colour) = view.photo.small();
        if is_small {
            lens = lens.scaled(0.5);
            let size = [picture.width(), picture.height()];
            picture = picture.halved();
            colour = halved_colour(&colour, size, [picture.width(), picture.height()]);
        }
        let whole = [picture.width(), picture.height()];
        let (low, high) = (object.min(), object.max());
        let corners = (0..8).filter_map(|corner| {
            let part = |bit: usize, ends: [f64; 2]| ends[corner >> bit & 1];
            let point = Point3::new(
                part(0, [low.x, high.x]),
                part(1, [low.y, high.y]),
                part(2, [low.z, high.z]),
            );
            lens.pixel(view.pose.seen(point))
        });
        let shown = Bounds2::from_points(corners)?;
        // Some of the surroundings are needed to learn how they look.
        let margin = 0.15 * shown.size().max_norm() + 4.0;
        let clamped = |value: f64, most: usize| value.clamp(0.0, most as f64) as usize;
        let first = [
            clamped(shown.min().x - margin, whole[0]),
            clamped(shown.min().y - margin, whole[1]),
        ];
        let last = [
            clamped(shown.max().x + margin, whole[0]),
            clamped(shown.max().y + margin, whole[1]),
        ];
        let size = [
            last[0].saturating_sub(first[0]),
            last[1].saturating_sub(first[1]),
        ];
        if size[0] < 8 || size[1] < 8 {
            return None;
        }
        let part = Picture::from_fn(size[0], size[1], |x, y| {
            picture.row(y + first[1])[x + first[0]]
        });
        let places = (0..size[1]).flat_map(|y| (0..size[0]).map(move |x| [x, y]));
        let colours = places
            .clone()
            .map(|[x, y]| colour[(y + first[1]) * whole[0] + x + first[0]]);
        let mut scene = Self {
            lens,
            pose: view.pose,
            corner: first,
            size,
            colour: colours.collect(),
            picture: part,
            ground: Vec::new(),
        };
        let back = view.pose.rotation.inverse();
        let seen: Vec<Ground> = places
            .map(|[x, y]| {
                let pixel = Point2::new((x + first[0]) as f64, (y + first[1]) as f64);
                let way = back * lens.way(pixel);
                if way.z >= 0.0 {
                    return Ground::Other;
                }
                let place = view.pose.position + way * (view.pose.position.z / -way.z);
                if place.x.abs() > HALF.x || place.y.abs() > HALF.y {
                    Ground::Other
                } else if is_black(Point2::new(place.x, place.y)) {
                    Ground::Black
                } else {
                    Ground::White
                }
            })
            .collect();
        scene.ground = (0..seen.len())
            .map(|index| {
                let mut near = scene.near(index).map(|(_, other)| seen[other]);
                if near.all(|other| other == seen[index]) {
                    seen[index]
                } else {
                    Ground::Edge
                }
            })
            .collect();
        Some(scene)
    }

    /// The neighbours of a pixel, with the numbers of the steps to them.
    fn near(&self, index: usize) -> impl Iterator<Item = (usize, usize)> {
        let [width, height] = self.size;
        let (x, y) = (index % width, index / width);
        STEPS
            .iter()
            .enumerate()
            .filter_map(move |(step, [dx, dy])| {
                let (x, y) = (x.wrapping_add_signed(*dx), y.wrapping_add_signed(*dy));
                (x < width && y < height).then_some((step, y * width + x))
            })
    }

    /// The pixel of this part that shows a point, and how many mm one pixel is there.
    pub fn pixel(&self, point: Point3) -> Option<(Point2, f64)> {
        let seen = self.pose.seen(point);
        let corner = Vec2::new(self.corner[0] as f64, self.corner[1] as f64);
        let pixel = self.lens.pixel(seen)? - corner;
        Some((pixel, seen.z / self.lens.focal.x))
    }

    /// The width and height of this part.
    pub fn size(&self) -> [usize; 2] {
        self.size
    }

    /// The pixels that show the object, among those where `may_be` says that it is possible.
    ///
    /// The photo itself tells how paper, ink, shadows and everything else look in this light: these are
    /// the colours of the pixels where the object cannot be, separately for white and black places of
    /// the sheet. What does not look like that is the object, whose colours are learned as well. Then
    /// the picture is cut where this fits best and where the picture has edges. An edge that the
    /// sheet has there anyway does not count.
    ///
    /// # References
    ///
    /// - C. Rother, V. Kolmogorov, A. Blake (2004), *"GrabCut"*,
    ///   [doi:10.1145/1015706.1015720](https://doi.org/10.1145/1015706.1015720)
    /// - [Image segmentation: graph partitioning](https://en.wikipedia.org/wiki/Image_segmentation)
    pub fn outline(&self, may_be: &[bool]) -> Vec<bool> {
        /// How often the colours are learned again.
        const ROUNDS: usize = 3;
        /// So much more likely the first pixels of the object are not the ground.
        const STRANGE: f32 = 1.0 / 3000.0;
        let bins: Vec<usize> = (0..may_be.len())
            .map(|index| bin(self.brightness(index), self.colour[index]))
            .collect();
        let mut is_object: Vec<bool> = Vec::new();
        for _ in 0..ROUNDS {
            let is_ground = |index: usize| {
                !may_be[index] || is_object.get(index).is_some_and(|is_object| !is_object)
            };
            let ground = |kinds: &[Ground]| {
                let pixels = 0..bins.len();
                let pixels = pixels.filter(|i| is_ground(*i) && kinds.contains(&self.ground[*i]));
                Colours::new(pixels.map(|index| bins[index]))
            };
            let white = ground(&[Ground::White]);
            let black = ground(&[Ground::Black]);
            let edge = ground(&[Ground::Edge, Ground::White, Ground::Black]);
            let other = ground(&[Ground::Other]);
            let as_ground = |index: usize| {
                let colours = match self.ground[index] {
                    Ground::White => &white,
                    Ground::Black => &black,
                    Ground::Edge => &edge,
                    Ground::Other => &other,
                };
                colours.0[bins[index]]
            };
            let pixels = (0..bins.len()).filter(|index| {
                may_be[*index]
                    && match is_object.get(*index) {
                        Some(is_object) => *is_object,
                        None => as_ground(*index) < STRANGE,
                    }
            });
            let object = Colours::new(pixels.map(|index| bins[index]));
            let wish = (0..bins.len()).map(|index| {
                if !may_be[index] {
                    return -1_000_000;
                }
                let ratio = object.0[bins[index]] / as_ground(index);
                let evidence = libm::log(f64::from(ratio)).clamp(-5.0, 5.0);
                (UNIT * evidence) as i32
            });
            let wish = wish.collect();
            is_object = self.divided(wish);
        }
        self.fill(&mut is_object);
        is_object
    }

    /// Fills small holes, and larger ones that do not show both the paper and the ink of the sheet, such as
    /// a dark eye that looks like a mark.
    fn fill(&self, is_object: &mut [bool]) {
        /// The largest holes of both kinds, as parts of the object.
        const LARGEST: [f64; 2] = [0.002, 0.03];
        /// The part of a hole that must have each colour.
        const SHOWN: usize = 10;
        let count = is_object.iter().filter(|is_object| **is_object).count();
        let largest = LARGEST.map(|part| (part * count as f64) as usize);
        let mut is_done = is_object.to_vec();
        for start in 0..is_done.len() {
            if std::mem::replace(&mut is_done[start], true) {
                continue;
            }
            let mut hole = vec![start];
            let mut next = 0;
            while let Some(index) = hole.get(next).copied() {
                next += 1;
                for (_, other) in self.near(index) {
                    if !std::mem::replace(&mut is_done[other], true) {
                        hole.push(other);
                    }
                }
            }
            let is_sheet = [Ground::White, Ground::Black].iter().all(|kind| {
                let shown = hole.iter().filter(|index| self.ground[**index] == *kind);
                SHOWN * shown.count() >= hole.len()
            });
            if hole.len() <= largest[usize::from(!is_sheet)] {
                for index in hole {
                    is_object[index] = true;
                }
            }
        }
    }

    fn brightness(&self, index: usize) -> f32 {
        self.picture.row(index / self.size[0])[index % self.size[0]]
    }

    fn divided(&self, wish: Vec<i32>) -> Vec<bool> {
        /// What it costs to cut between two pixels that look the same, and always.
        const COST: f64 = 3.0 * UNIT;
        const LEAST: f64 = 0.05;
        let difference = |a: usize, b: usize| {
            let light = f64::from(self.brightness(a) - self.brightness(b));
            let [blue, red] = [0, 1]
                .map(|part| f64::from(self.colour[a][part]) - f64::from(self.colour[b][part]));
            // Colours differ less than brightness.
            light * light + 4.0 * (blue * blue + red * red)
        };
        let is_known = |a: usize, b: usize| {
            // Both sides of an edge of the sheet differ without an object.
            self.ground[a] == Ground::Edge && self.ground[b] == Ground::Edge
        };
        let (mut sum, mut count) = (0.0, 0.0);
        for index in 0..wish.len() {
            for (_, other) in self.near(index).filter(|(step, _)| *step > 3) {
                if !is_known(index, other) {
                    sum += difference(index, other);
                    count += 1.0;
                }
            }
        }
        let usual = 2.0 * sum / f64::max(count, 1.0) + 1.0;
        let link = |a: usize, b: usize, step: usize| {
            let alike = if is_known(a, b) {
                1.0
            } else {
                libm::exp(-difference(a, b) / usual).max(LEAST)
            };
            let [dx, dy] = STEPS[step];
            let far = if dx != 0 && dy != 0 {
                std::f64::consts::SQRT_2
            } else {
                1.0
            };
            (COST * alike / far) as i32
        };
        Cut::new(self.size[0], wish, link).solve()
    }

    /// For looking at the result.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub fn shown(&self, is_object: &[bool]) -> image::RgbImage {
        let [width, height] = self.size;
        image::RgbImage::from_fn(width as u32, height as u32, |x, y| {
            let index = y as usize * width + x as usize;
            let light = f64::from(self.brightness(index));
            let [cb, cr] = self.colour[index].map(|value| f64::from(value) - 128.0);
            let rgb = [
                light + 1.402 * cr,
                light - 0.344 * cb - 0.714 * cr,
                light + 1.772 * cb,
            ];
            let is_border = self
                .near(index)
                .any(|(_, other)| is_object[other] != is_object[index]);
            if is_border {
                image::Rgb([0, 255, 0])
            } else {
                let part = if is_object[index] { 1.0 } else { 0.5 };
                image::Rgb(rgb.map(|value| (value * part).clamp(0.0, 255.0) as u8))
            }
        })
    }
}
