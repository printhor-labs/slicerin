//! XYZ: a point in each line, as text.
//!
//! There is no standard. A line has three coordinates, often followed by a colour, an intensity or a
//! normal, separated by spaces, tabs, commas or semicolons. Lines with text, such as a title, are
//! allowed before the first point, and comments anywhere. PTS and ASC files are the same.
//!
//! # References
//!
//! - [Point cloud](https://en.wikipedia.org/wiki/Point_cloud)

use slicerin_kernel::{Point3, PointCloud, Vec3};
use thiserror::Error;

use crate::Limits;

/// Lines before the first point.
const MAX_TITLE: usize = 20;
/// Most numbers of a line that are looked at.
const MAX_COLUMNS: usize = 16;

/// Why a file is not a list of points.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum XyzError {
    /// A line has no point.
    #[error("line {line}: expected three coordinates")]
    Syntax {
        /// The line, starting with one.
        line: usize,
    },
    /// The file has no points at all.
    #[error("the file has no points")]
    Empty,
    /// The file has more points than allowed.
    #[error("the file has more than {limit} points, the maximum allowed")]
    TooManyPoints {
        /// The limit.
        limit: usize,
    },
}

/// Reads the points. The last three numbers of each line are normals if there are at least six,
/// and in all lines they are a direction of length one.
///
/// ```
/// use slicerin_formats::{Limits, xyz};
///
/// let cloud = xyz::read(b"# scan\n0 0 0\n1, 2, 3\n", &Limits::default()).unwrap();
/// assert_eq!(cloud.points.len(), 2);
/// ```
///
/// # References
///
/// - [Point cloud](https://en.wikipedia.org/wiki/Point_cloud)
pub fn read(bytes: &[u8], limits: &Limits) -> Result<PointCloud, XyzError> {
    let mut cloud = PointCloud::default();
    let mut has_normals = true;
    for (index, line) in bytes.split(|&byte| byte == b'\n').enumerate() {
        let line = line.trim_ascii();
        if line.is_empty() || line.starts_with(b"#") || line.starts_with(b"//") {
            continue;
        }
        let mut numbers = [0.0_f64; MAX_COLUMNS];
        let mut count = 0;
        for (word, place) in words(line).zip(&mut numbers) {
            let Some(number) = std::str::from_utf8(word).ok().and_then(|w| w.parse().ok()) else {
                break;
            };
            *place = number;
            count += 1;
        }
        let [x, y, z, ..] = numbers;
        if count < 3 {
            if cloud.points.is_empty() && index < MAX_TITLE {
                continue; // A title, or the number of points.
            }
            return Err(XyzError::Syntax { line: index + 1 });
        }
        if !(x.is_finite() && y.is_finite() && z.is_finite()) {
            continue; // Nothing was measured there.
        }
        if cloud.points.len() == limits.max_points {
            let limit = limits.max_points;
            return Err(XyzError::TooManyPoints { limit });
        }
        cloud.points.push(Point3::new(x, y, z));
        if has_normals {
            let [x, y, z] = [3, 2, 1].map(|back| numbers[count - back]);
            let normal = Vec3::new(x, y, z);
            has_normals = count >= 6 && (normal.norm() - 1.0).abs() < 0.01;
            cloud.normals.push(normal);
        }
    }
    if cloud.points.is_empty() {
        return Err(XyzError::Empty);
    }
    if !has_normals {
        cloud.normals = Vec::new();
    }
    Ok(cloud)
}

fn words(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    let is_space = |byte: &u8| byte.is_ascii_whitespace() || matches!(byte, b',' | b';');
    let words = line.split(is_space);
    words.filter(|word| !word.is_empty())
}

#[cfg(test)]
mod tests {
    use proptest::{collection::vec, prelude::*};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    fn read_all(text: &str) -> Result<PointCloud, XyzError> {
        read(text.as_bytes(), &Limits::default())
    }

    #[test]
    fn titles_colours_and_separators_are_allowed() {
        let text = "X Y Z R G B\n3\n0 0 0 255 1 2\r\n1;2;3;0;0;0\n\n// end\n-1e1,\t.5, 2 name\n";
        let cloud = read_all(text).unwrap();
        let points = [[0.0, 0.0, 0.0], [1.0, 2.0, 3.0], [-10.0, 0.5, 2.0]];
        assert_eq!(cloud.points, points.map(|[x, y, z]| Point3::new(x, y, z)));
        assert_eq!(cloud.normals, []);
    }

    #[test]
    fn normals_are_recognised() {
        let cloud = read_all("0 0 0 1 0 0\n1 1 1 0 0.6 -0.8\n").unwrap();
        assert_eq!(cloud.normals, [Vec3::X, Vec3::new(0.0, 0.6, -0.8)]);
        let cloud = read_all("0 0 0 9 9 9 0 0 1\n").unwrap();
        assert_eq!(cloud.normals, [Vec3::Z]);
    }

    #[test]
    fn errors_say_where() {
        assert_eq!(read_all("0 0 0\n1 2\n"), Err(XyzError::Syntax { line: 2 }));
        assert_eq!(read_all("no points here"), Err(XyzError::Empty));
        let limits = Limits {
            max_points: 1,
            ..Limits::default()
        };
        let error = XyzError::TooManyPoints { limit: 1 };
        assert_eq!(read(b"0 0 0\n1 1 1", &limits), Err(error));
    }

    proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in vec(any::<u8>(), 0..200), text in "[0-9., \n#e-]*") {
            let _ = read(&bytes, &Limits::default());
            let _ = read_all(&text);
        }
    }
}
