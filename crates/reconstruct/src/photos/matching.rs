//! Which pixels of two pictures show the same place.
//!
//! Both pictures must be rectified: the same place is in the same row of both, some pixels further
//! to the left in the second one. This distance is the disparity.

use std::ops::Range;

use super::picture::Picture;

/// The disparity of each pixel of the first picture, in pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Disparities {
    pub width: usize,
    pub height: usize,
    /// Row by row. It is not a number where the second picture does not show the place, or where it
    /// is not clear.
    pub values: Vec<f32>,
}

impl Disparities {
    pub fn at(&self, x: usize, y: usize) -> Option<f32> {
        let value = self.values[y * self.width + x];
        (!value.is_nan()).then_some(value)
    }
}

/// Pixels to each side of the middle that are compared.
const REACH: [isize; 2] = [4, 3];
/// More than any two neighbourhoods can differ, for places outside of the second picture.
const OUTSIDE: u8 = 63;
/// The cost of a disparity that changes by one pixel, as on a slope, and by more, as at an edge.
/// The second one is smaller where the brightness changes, because objects end there.
const SLOPE: u16 = 7;
const EDGE: u16 = 86;
const LEAST_EDGE: u16 = 24;
/// Added at both ends of a row of costs, so that all have two neighbours.
const WALL: u16 = u16::MAX / 2;

/// Finds the disparity of each pixel by semi-global matching.
///
/// Neighbourhoods are compared by whether each pixel is brighter than the middle (census
/// transform), so that a different exposure does not matter. The cost of each disparity is added
/// along eight directions, with a penalty where it changes, and the one with the smallest sum is
/// chosen. Whole numbers make it equal on every computer. The result has fractions of a pixel, and
/// pixels that do not find each other from both sides are left out.
///
/// The disparities in `range` are tried. The memory is two bytes for each pixel and disparity.
///
/// Networks are more accurate on benchmarks, but their weights alone are larger than this whole
/// program; see `docs/decisions/0014-photos.md`.
///
/// # References
///
/// - H. Hirschmüller (2008), *Stereo processing by semiglobal matching and mutual information*,
///   [doi:10.1109/TPAMI.2007.1166](https://doi.org/10.1109/TPAMI.2007.1166)
/// - R. Zabih, J. Woodfill (1994), *Non-parametric local transforms for computing visual
///   correspondence*, [doi:10.1007/BFb0028345](https://doi.org/10.1007/BFb0028345)
/// - [Semi-global matching](https://en.wikipedia.org/wiki/Semi-global_matching)
pub fn disparities(first: &Picture, second: &Picture, range: Range<i32>) -> Disparities {
    let (width, height) = (first.width(), first.height());
    let count = range.len();
    let mut found = Disparities {
        width,
        height,
        values: vec![f32::NAN; width * height],
    };
    if count < 3 || second.height() != height {
        return found;
    }
    let costs = Costs {
        first,
        codes: [census(first), census(second)],
        second_width: second.width(),
        range: range.clone(),
    };
    let mut sums = vec![0_u16; width * height * count];
    costs.add_paths(&mut sums, false);
    costs.add_paths(&mut sums, true);

    let mut other = vec![(u16::MAX, 0_i32); second.width()];
    for (y, values) in found.values.chunks_exact_mut(width).enumerate() {
        let sums = &sums[y * width * count..][..width * count];
        // The best partner of each pixel of the second picture.
        other.fill((u16::MAX, 0));
        for (x, sums) in sums.chunks_exact(count).enumerate() {
            for (sum, d) in sums.iter().zip(range.clone()) {
                let partner = usize::try_from(x as i32 - d).ok();
                if let Some(best) = partner.and_then(|partner| other.get_mut(partner))
                    && *sum < best.0
                {
                    *best = (*sum, d);
                }
            }
        }
        for ((x, sums), value) in sums.chunks_exact(count).enumerate().zip(values) {
            let Some((best, d, fraction)) = lowest(sums) else {
                continue;
            };
            // If a disparity far away is almost as good, it is a guess.
            let is_clear = sums
                .iter()
                .enumerate()
                .all(|(i, sum)| i.abs_diff(best) < 2 || u32::from(*sum) * 97 > u32::from(d) * 100);
            let whole = range.start + best as i32;
            let partner = usize::try_from(x as i32 - whole).ok();
            let back = partner.and_then(|partner| other.get(partner));
            if is_clear && back.is_some_and(|(_, back)| back.abs_diff(whole) <= 1) {
                *value = whole as f32 + fraction;
            }
        }
    }
    without_flat_areas(&mut found, first);
    without_specks(&mut found);
    found
}

/// The place of the smallest sum, that sum, and how far the minimum is from it, up to half a pixel.
///
/// The costs grow linearly on both sides of the minimum, so two lines with opposite slopes are used
/// instead of a parabola, which would prefer whole numbers.
fn lowest(sums: &[u16]) -> Option<(usize, u16, f32)> {
    let (best, sum) = sums.iter().enumerate().min_by_key(|(_, sum)| **sum)?;
    // At the ends, the real one may be outside.
    let before = f32::from(*sums.get(best.checked_sub(1)?)?);
    let after = f32::from(*sums.get(best + 1)?);
    let slope = 2.0 * (before.max(after) - f32::from(*sum));
    let fraction = if slope > 0.0 {
        (before - after) / slope
    } else {
        0.0
    };
    Some((best, *sum, fraction))
}

/// For each pixel, a bit for each one around it that says whether it is darker.
///
/// # References
///
/// - [Census transform](https://en.wikipedia.org/wiki/Census_transform)
fn census(picture: &Picture) -> Vec<u64> {
    let (width, height) = (picture.width(), picture.height());
    let mut codes = Vec::with_capacity(width * height);
    for y in 0..height as isize {
        for (x, middle) in (0..).zip(picture.row(y as usize)) {
            let mut code = 0_u64;
            for dy in -REACH[1]..=REACH[1] {
                for dx in -REACH[0]..=REACH[0] {
                    if (dx, dy) != (0, 0) {
                        code = code << 1 | u64::from(picture.near(x + dx, y + dy) < *middle);
                    }
                }
            }
            codes.push(code);
        }
    }
    codes
}

struct Costs<'a> {
    first: &'a Picture,
    codes: [Vec<u64>; 2],
    second_width: usize,
    range: Range<i32>,
}

/// The costs along a path up to one pixel, with a wall at both ends, and the smallest one.
#[derive(Clone)]
struct Path {
    costs: Vec<u16>,
    least: u16,
}

impl Costs<'_> {
    /// How much the neighbourhoods differ for each disparity.
    fn compare(&self, x: usize, y: usize, costs: &mut [u8]) {
        let code = self.codes[0][y * self.first.width() + x];
        let others = &self.codes[1][y * self.second_width..][..self.second_width];
        for (cost, d) in costs.iter_mut().zip(self.range.clone()) {
            let partner = usize::try_from(x as i32 - d).ok();
            let partner = partner.and_then(|partner| others.get(partner));
            *cost = partner.map_or(OUTSIDE, |other| (code ^ other).count_ones() as u8);
        }
    }

    /// Adds the costs along the four directions that come from pixels visited before, from the
    /// first pixel to the last one or the other way round.
    fn add_paths(&self, sums: &mut [u16], is_backwards: bool) {
        let (width, height) = (self.first.width(), self.first.height());
        let count = self.range.len();
        let start = Path {
            costs: vec![WALL; count + 2],
            least: 0,
        };
        // For the three directions from the row before: the paths there, and here.
        let mut before = vec![vec![start.clone(); width]; 3];
        let mut here = before.clone();
        let mut costs = vec![0_u8; count];
        let turned = |i: usize, size: usize| if is_backwards { size - 1 - i } else { i };
        let way: isize = if is_backwards { -1 } else { 1 };
        for j in 0..height {
            let y = turned(j, height);
            let mut along = [start.clone(), start.clone()];
            for i in 0..width {
                let x = turned(i, width);
                self.compare(x, y, &mut costs);
                let sums = &mut sums[(y * width + x) * count..][..count];
                let brightness = self.first.row(y)[x];
                let edge = |dx: isize, dy: isize| {
                    let other = self.first.near(x as isize - dx, y as isize - dy);
                    let change = (brightness - other).abs() as u16;
                    (EDGE - (4 * change).min(EDGE - LEAST_EDGE)).max(LEAST_EDGE)
                };
                let (from, to) = if i % 2 == 0 { (0, 1) } else { (1, 0) };
                let [a, b] = &mut along;
                let (last, next) = if from < to { (&*a, b) } else { (&*b, a) };
                let last = (i > 0).then_some(last);
                extend(last, &costs, edge(way, 0), next, sums);
                for (direction, (before, here)) in before.iter().zip(&mut here).enumerate() {
                    let dx = direction as isize - 1;
                    let from = x.checked_add_signed(-dx).filter(|_| j > 0);
                    let last = from.and_then(|from| before.get(from));
                    extend(last, &costs, edge(dx, way), &mut here[x], sums);
                }
            }
            std::mem::swap(&mut before, &mut here);
        }
    }
}

/// Continues a path by one pixel, and adds its costs to the sums.
fn extend(last: Option<&Path>, costs: &[u8], edge: u16, next: &mut Path, sums: &mut [u16]) {
    let count = costs.len();
    let Some(last) = last else {
        for ((next, cost), sum) in next.costs[1..].iter_mut().zip(costs).zip(sums) {
            *next = u16::from(*cost);
            *sum += u16::from(*cost);
        }
        next.least = costs.iter().copied().min().map_or(0, u16::from);
        return;
    };
    let jump = last.least + edge;
    let (lower, same, higher) = (
        &last.costs[..count],
        &last.costs[1..=count],
        &last.costs[2..count + 2],
    );
    let out = &mut next.costs[1..=count];
    let mut least = u16::MAX;
    for i in 0..count {
        let near = lower[i].min(higher[i]) + SLOPE;
        let best = same[i].min(near).min(jump) - last.least + u16::from(costs[i]);
        out[i] = best;
        sums[i] += best;
        least = least.min(best);
    }
    next.least = least;
}

/// Leaves out pixels around which the brightness hardly changes. They look like all others there,
/// and what the noise of the camera seems to say is not true.
fn without_flat_areas(found: &mut Disparities, picture: &Picture) {
    /// Smallest standard deviation, out of 255.
    const LEAST: f32 = 1.5;
    // Next to an edge, the whole neighbourhood has contrast. The nearest pixels must have some too,
    // or the object would become wider.
    let deviation = |x: isize, y: isize, reach: [isize; 2]| {
        let count = ((2 * reach[0] + 1) * (2 * reach[1] + 1)) as f32;
        let middle = picture.near(x, y);
        let (mut sum, mut squares) = (0.0, 0.0);
        for dy in -reach[1]..=reach[1] {
            for dx in -reach[0]..=reach[0] {
                let change = picture.near(x + dx, y + dy) - middle;
                sum += change;
                squares += change * change;
            }
        }
        (squares / count - (sum / count) * (sum / count))
            .max(0.0)
            .sqrt()
    };
    for (index, value) in found.values.iter_mut().enumerate() {
        let (x, y) = (
            (index % found.width) as isize,
            (index / found.width) as isize,
        );
        let is_flat = || {
            let wide = deviation(x, y, REACH);
            wide < LEAST || deviation(x, y, [1, 1]) < 0.1 * wide
        };
        if !value.is_nan() && is_flat() {
            *value = f32::NAN;
        }
    }
}

/// Leaves out small groups of pixels that are apart from everything around them.
fn without_specks(found: &mut Disparities) {
    const SMALLEST: usize = 60;
    const STEP: f32 = 1.5;
    let (width, height) = (found.width, found.height);
    let mut groups = crate::samples::Groups::new(width * height);
    for y in 0..height {
        for x in 0..width {
            let here = y * width + x;
            for (is_inside, other) in [(x + 1 < width, here + 1), (y + 1 < height, here + width)] {
                if is_inside && (found.values[here] - found.values[other]).abs() <= STEP {
                    groups.join(here, other);
                }
            }
        }
    }
    let roots: Vec<usize> = (0..width * height)
        .map(|index| groups.find(index))
        .collect();
    let mut sizes = vec![0_usize; width * height];
    roots.iter().for_each(|root| sizes[*root] += 1);
    for (value, root) in found.values.iter_mut().zip(roots) {
        if sizes[root] < SMALLEST {
            *value = f32::NAN;
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    /// A surface with spots of random brightness, `shift` pixels to the left.
    fn spots(shift: impl Fn(usize, usize) -> f64) -> Picture {
        let value = |x: i64, y: i64| {
            let mixed = (x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) as u32;
            // Several rounds, or places far apart would look alike.
            let mixed = (mixed ^ mixed >> 15).wrapping_mul(0x2c1b_3c6d);
            let mixed = (mixed ^ mixed >> 12).wrapping_mul(0x297a_2d39);
            ((mixed ^ mixed >> 15) >> 24) as f32
        };
        Picture::from_fn(160, 100, |x, y| {
            let place = (x as f64 + shift(x, y)) / 2.0;
            let (first, part) = (place.floor(), place.fract() as f32);
            let y = y as i64 / 2;
            let (a, b) = (value(first as i64, y), value(first as i64 + 1, y));
            a + (b - a) * part
        })
    }

    #[test]
    fn a_step_and_a_fraction_are_found() {
        // The square in the middle is nearer.
        let is_near = |x: usize, y: usize| (60..100).contains(&x) && (30..70).contains(&y);
        let first = spots(|_, _| 0.0);
        let second = spots(|x, y| if is_near(x + 12, y) { 12.0 } else { 4.4 });
        let found = disparities(&first, &second, 0..24);
        let near = found.at(80, 50).unwrap();
        let far = found.at(130, 20).unwrap();
        assert!((near - 12.0).abs() < 0.3, "{near}");
        assert!((far - 4.4).abs() < 0.3, "{far}");
        let known = found.values.iter().filter(|value| !value.is_nan()).count();
        assert!(known * 10 > found.values.len() * 8, "{known}");
    }

    #[test]
    fn brightness_does_not_matter_and_nothing_is_invented() {
        let first = spots(|_, _| 0.0);
        let second = spots(|_, _| 6.0);
        let darker = Picture::from_fn(160, 100, |x, y| second.row(y)[x] * 0.5 + 20.0);
        let expected = disparities(&first, &second, 0..16);
        let found = disparities(&first, &darker, 0..16);
        let bits =
            |found: &Disparities| found.values.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert!(bits(&found) == bits(&expected));
        // A picture of something else.
        let other = spots(|_, _| 5000.0);
        let found = disparities(&first, &other, 0..16);
        let known = found.values.iter().filter(|value| !value.is_nan()).count();
        // Other pairs do not confirm these.
        assert!(known * 6 < found.values.len(), "{known}");
    }

    /// Measures the error with the pictures of the Middlebury benchmark, version 3, a quarter of
    /// the full size. `MIDDLEBURY` is a folder with the contents of `MiddEval3-data-Q.zip` and
    /// `MiddEval3-GT0-Q.zip`, from <https://vision.middlebury.edu/stereo/submit3/>.
    ///
    /// - D. Scharstein et al. (2014), *High-resolution stereo datasets with subpixel-accurate ground
    ///   truth*, [doi:10.1007/978-3-319-11752-2_3](https://doi.org/10.1007/978-3-319-11752-2_3)
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "needs the files of the benchmark"]
    #[allow(clippy::print_stdout)]
    fn middlebury() {
        use std::path::Path;
        let folder = std::env::var("MIDDLEBURY").unwrap();
        let folder = Path::new(&folder).join("MiddEval3/trainingQ");
        let read = |path: &Path| {
            let picture = image::open(path).unwrap().to_luma8();
            let (width, height) = (picture.width() as usize, picture.height() as usize);
            let values = picture.into_raw().into_iter().map(f32::from).collect();
            {
                let values: Vec<f32> = values;
                Picture::from_fn(width, height, |x, y| values[y * width + x])
            }
        };
        let mut scenes: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        scenes.sort();
        let mut sums = [0.0; 5];
        for scene in &scenes {
            let [first, second] = ["im0.png", "im1.png"].map(|name| read(&scene.join(name)));
            let seen = read(&scene.join("mask0nocc.png"));
            let text = std::fs::read_to_string(scene.join("calib.txt")).unwrap();
            let most = text.lines().find_map(|line| line.strip_prefix("ndisp="));
            let truth = std::fs::read(scene.join("disp0GT.pfm")).unwrap();
            let numbers = &truth[truth.len() - 4 * first.width() * first.height()..];
            let truth: Vec<f32> = numbers
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect();
            let start = std::time::Instant::now();
            let found = disparities(&first, &second, 0..most.unwrap().parse().unwrap());
            let time = start.elapsed().as_secs_f64();
            // Pixels that both pictures show, those with a result, and errors above 0.5, 1 and 2.
            let mut counts = [0_usize; 5];
            for y in 0..first.height() {
                for x in 0..first.width() {
                    let real = truth[(first.height() - 1 - y) * first.width() + x];
                    if seen.row(y)[x] < 255.0 || !real.is_finite() {
                        continue;
                    }
                    counts[0] += 1;
                    if let Some(value) = found.at(x, y) {
                        counts[1] += 1;
                        for (count, limit) in counts[2..].iter_mut().zip([0.5, 1.0, 2.0]) {
                            *count += usize::from((value - real).abs() > limit);
                        }
                    }
                }
            }
            let known = counts[1] as f64;
            let row = [
                known / counts[0] as f64,
                counts[2] as f64 / known,
                counts[3] as f64 / known,
                counts[4] as f64 / known,
                time,
            ];
            sums.iter_mut()
                .zip(row)
                .for_each(|(sum, value)| *sum += value / scenes.len() as f64);
            let name = scene.file_name().unwrap().to_string_lossy();
            println!(
                "{name:12} known {:.3}, wrong by 0.5: {:.3}, 1: {:.3}, 2: {:.3}, {:.2} s",
                row[0], row[1], row[2], row[3], row[4]
            );
        }
        println!("mean {sums:.3?}");
        assert!(sums[0] > 0.6 && sums[3] < 0.15);
    }
}
