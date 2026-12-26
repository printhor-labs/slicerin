//! Where photos show the sheet, there is no object in front of it.

use slicerin_kernel::{Point2, Point3};

use super::pair::View;
use super::sheet::{HALF, is_black};

/// Distance between the places of the sheet that are compared, in mm.
const STEP: f64 = 1.0;
/// Half of the side of the square that is compared, in steps. It is as large as two cells of a
/// mark.
const REACH: usize = 2;

/// The places of the sheet that one photo shows without anything in front of them.
struct Clear {
    camera: Point3,
    /// `None` for places that are not in the photo.
    is_clear: Vec<Option<bool>>,
}

fn size() -> [usize; 2] {
    [HALF.x, HALF.y].map(|half| (2.0 * half / STEP) as usize + 1)
}

fn place([x, y]: [usize; 2]) -> Point2 {
    Point2::new(x as f64 * STEP - HALF.x, y as f64 * STEP - HALF.y)
}

/// How the sheet looks when it is seen with little detail: the black part around each place.
fn expected() -> Vec<f64> {
    let [width, height] = size();
    let mut values = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let middle = place([x, y]);
            let parts = (0..9).filter(|part| {
                let [dx, dy] =
                    [part % 3, part / 3].map(|step| (f64::from(step) - 1.0) * STEP / 3.0);
                is_black(Point2::new(middle.x + dx, middle.y + dy))
            });
            values.push(parts.count() as f64 / 9.0);
        }
    }
    values
}

/// Whether nothing is in front of a place of one colour, such as the paper between two marks: that is so
/// if nothing is in front of the places around it.
fn surrounded(known: &[Option<bool>], index: usize) -> bool {
    /// Farther than from the middle between two marks to their edges, in steps.
    const FAR: usize = 4;
    let [width, height] = size();
    let (x, y) = (index % width, index / width);
    let mut count = [0_usize; 2];
    for y in y.saturating_sub(FAR)..=(y + FAR).min(height - 1) {
        for x in x.saturating_sub(FAR)..=(x + FAR).min(width - 1) {
            if let Some(is_clear) = known[y * width + x] {
                count[usize::from(is_clear)] += 1;
            }
        }
    }
    let [covered, clear] = count;
    clear > 9 * covered
}

impl Clear {
    /// Compares the photo with the sheet, square by square. How bright the light is does not
    /// matter.
    ///
    /// # References
    ///
    /// - [Cross-correlation](https://en.wikipedia.org/wiki/Cross-correlation#Zero-normalized_cross-correlation_(ZNCC))
    fn new(view: &View, expected: &[f64]) -> Self {
        /// The smallest correlation of the sheet with itself. If a tenth of the square is covered
        /// by something, it is less.
        const ALIKE: f64 = 0.9;
        let picture = view.photo.picture();
        let [width, height] = size();
        let mut seen = Vec::with_capacity(expected.len());
        for y in 0..height {
            for x in 0..width {
                let place = place([x, y]);
                let pixel = view
                    .lens
                    .pixel(view.pose.seen(Point3::new(place.x, place.y, 0.0)));
                seen.push(pixel.and_then(|pixel| picture.at(pixel)).map(f64::from));
            }
        }
        let correlation = |x: usize, y: usize| {
            let (mut count, mut a_sum, mut b_sum) = (0.0, 0.0, 0.0);
            let (mut a_squares, mut b_squares, mut products) = (0.0, 0.0, 0.0);
            for y in y - REACH..=y + REACH {
                for x in x - REACH..=x + REACH {
                    let index = y * width + x;
                    // Black is dark.
                    let (a, b) = (-expected[index], seen[index]?);
                    count += 1.0;
                    a_sum += a;
                    b_sum += b;
                    a_squares += a * a;
                    b_squares += b * b;
                    products += a * b;
                }
            }
            let spread = |squares: f64, sum: f64| squares / count - sum * sum / (count * count);
            let (a, b) = (spread(a_squares, a_sum), spread(b_squares, b_sum));
            // A square of one colour says nothing.
            let common = products / count - a_sum * b_sum / (count * count);
            (a > 0.03 && b > 20.0).then(|| common / (a * b).sqrt())
        };
        let mut known = vec![None; expected.len()];
        for y in REACH..height - REACH {
            for x in REACH..width - REACH {
                known[y * width + x] = correlation(x, y).map(|alike| alike > ALIKE);
            }
        }
        let is_clear = (0..known.len())
            .map(|index| {
                seen[index]?;
                Some(known[index].unwrap_or_else(|| surrounded(&known, index)))
            })
            .collect();
        Self {
            camera: view.pose.position,
            is_clear,
        }
    }

    /// Whether the photo shows the sheet where it would show this point. `None` if that place is beside
    /// the marks or the photo.
    fn looks_through(&self, point: Point3) -> Option<bool> {
        let way = point - self.camera;
        if way.z >= 0.0 {
            return None;
        }
        let ground = self.camera + way * (self.camera.z / -way.z);
        let [width, height] = size();
        let index = [(ground.x + HALF.x) / STEP, (ground.y + HALF.y) / STEP].map(f64::round);
        let is_inside = index.iter().all(|value| *value >= 0.0)
            && index[0] < width as f64
            && index[1] < height as f64;
        if is_inside {
            self.is_clear[index[1] as usize * width + index[0] as usize]
        } else {
            None
        }
    }
}

/// For some points, how many photos would show the sheet behind them if they were free, and how many
/// do.
pub struct Looks {
    pub on_sheet: Vec<u32>,
    pub through: Vec<u32>,
}

impl Looks {
    pub fn new(views: &[View], points: &[Point3]) -> Self {
        let expected = expected();
        let mut looks = Self {
            on_sheet: vec![0; points.len()],
            through: vec![0; points.len()],
        };
        for view in views {
            let clear = Clear::new(view, &expected);
            for (index, point) in points.iter().enumerate() {
                if let Some(is_through) = clear.looks_through(*point) {
                    looks.on_sheet[index] += 1;
                    looks.through[index] += u32::from(is_through);
                }
            }
        }
        looks
    }
}

/// Which points may belong to the object: those that at most one photo looks through.
///
/// # References
///
/// - K. N. Kutulakos, S. M. Seitz (2000), *A theory of shape by space carving*,
///   [doi:10.1023/A:1008191222954](https://doi.org/10.1023/A:1008191222954)
pub fn solid_points(views: &[View], points: &[Point3]) -> Vec<bool> {
    let looks = Looks::new(views, points);
    looks.through.into_iter().map(|count| count < 2).collect()
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::photos::{scene, sheet};

    #[test]
    fn the_sheet_is_seen_beside_the_object() {
        let views = [0.0, 40.0, 80.0, 120.0, 160.0].map(|around| {
            let pose = scene::pose(around, 40.0, 230.0);
            scene::photo(scene::lens(), pose, &sheet::brightness)
        });
        let on_it = [
            Point3::new(22.0, 0.0, 10.0),
            Point3::new(0.0, 15.0, 1.0),
            Point3::new(0.0, 0.0, 20.0),
            Point3::new(4.0, 0.0, 40.0),
        ];
        assert_eq!(solid_points(&views, &on_it), [true; 4]);
        let beside = (0..20).map(|i| Point3::new(-30.0 + 3.0 * f64::from(i), -24.0, 1.0));
        let beside: Vec<Point3> = beside.collect();
        let left = solid_points(&views, &beside)
            .into_iter()
            .filter(|is_solid| *is_solid);
        assert!(left.count() < 10);
    }
}
