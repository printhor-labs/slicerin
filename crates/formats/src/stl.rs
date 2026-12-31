//! STL: a list of triangles, as text or binary.
//!
//! A binary file has a header of 80 bytes, the number of triangles, and 50 bytes for each
//! one: the normal, three corners and two unused bytes. All numbers are little-endian.
//!
//! The normals are ignored. They follow from the order of the corners, and many programs
//! write them wrong.
//!
//! # References
//!
//! - [STL](https://en.wikipedia.org/wiki/STL_(file_format))

use std::str;

use slicerin_kernel::{Point3, Vec3};
use thiserror::Error;

use crate::Limits;

const HEADER_SIZE: usize = 80;
/// The header and the number of triangles.
const PREFIX_SIZE: usize = HEADER_SIZE + 4;
const TRIANGLE_SIZE: usize = 50;
/// Longest part of an unexpected word that an error repeats, in characters.
const MAX_QUOTE: usize = 24;

/// Why a file is not a valid STL.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StlError {
    /// The file is too short to be binary and does not start like text.
    #[error("the file is not an STL: it has {size} bytes and does not start with \"solid\"")]
    NotStl {
        /// Size of the file.
        size: usize,
    },
    /// A binary file ends before its last triangle.
    #[error(
        "the file is incomplete: {triangles} triangles need {expected} bytes, but it has {size}"
    )]
    Truncated {
        /// Number of triangles according to the file.
        triangles: u32,
        /// Size that the file should have.
        expected: u64,
        /// Size of the file.
        size: usize,
    },
    /// The file has more triangles than allowed.
    #[error("the file has more than {limit} triangles, the maximum allowed")]
    TooManyTriangles {
        /// The limit.
        limit: usize,
    },
    /// A text file has something else than it should.
    #[error("line {line}: expected {expected}, found {found}")]
    Syntax {
        /// The line, starting with one.
        line: usize,
        /// What should be there.
        expected: &'static str,
        /// What is there.
        found: String,
    },
    /// A coordinate of a binary file is infinite or NaN.
    #[error("triangle {index} has a coordinate that is not a finite number")]
    NotFinite {
        /// Position of the triangle, starting with zero.
        index: usize,
    },
}

/// Reads the corners of all triangles, counter-clockwise when seen from outside.
///
/// Many binary files start with "solid" like text files do. So a file is binary if its
/// size matches its number of triangles, whatever it starts with. Bytes after the last
/// triangle of a binary file are ignored.
///
/// ```
/// use slicerin_formats::{Limits, stl};
///
/// let text = "solid sheet
///   facet normal 0 0 1
///     outer loop
///       vertex 0 0 0
///       vertex 1 0 0
///       vertex 0 1 0
///     endloop
///   endfacet
/// endsolid sheet";
/// let triangles = stl::read(text.as_bytes(), &Limits::default()).unwrap();
/// assert_eq!(triangles.len(), 1);
/// ```
///
/// # References
///
/// - [STL](https://en.wikipedia.org/wiki/STL_(file_format))
pub fn read(bytes: &[u8], limits: &Limits) -> Result<Vec<[Point3; 3]>, StlError> {
    let size = bytes.len();
    let count = bytes[HEADER_SIZE.min(size)..].first_chunk();
    let count = count.map(|&bytes| u32::from_le_bytes(bytes));
    let expected_size = |count: u32| PREFIX_SIZE as u64 + u64::from(count) * TRIANGLE_SIZE as u64;
    let is_text = starts_with_solid(bytes);
    match count {
        Some(count) if expected_size(count) == size as u64 => read_binary(bytes, count, limits),
        _ if is_text => Text::new(bytes).read(limits),
        None => Err(StlError::NotStl { size }),
        Some(count) if expected_size(count) < size as u64 => read_binary(bytes, count, limits),
        Some(triangles) => Err(StlError::Truncated {
            triangles,
            expected: expected_size(triangles),
            size,
        }),
    }
}

fn starts_with_solid(bytes: &[u8]) -> bool {
    let start = bytes.trim_ascii_start().first_chunk::<5>();
    start.is_some_and(|word| word.eq_ignore_ascii_case(b"solid"))
}

/// Reads a binary file that is known to be large enough.
fn read_binary(bytes: &[u8], count: u32, limits: &Limits) -> Result<Vec<[Point3; 3]>, StlError> {
    let count = count as usize;
    if count > limits.max_triangles {
        let limit = limits.max_triangles;
        return Err(StlError::TooManyTriangles { limit });
    }
    let (records, _) = bytes[PREFIX_SIZE..].as_chunks::<TRIANGLE_SIZE>();
    let mut triangles = Vec::with_capacity(count);
    for (index, record) in records[..count].iter().enumerate() {
        let (numbers, _) = record.as_chunks::<4>();
        let number = |i: usize| f64::from(f32::from_le_bytes(numbers[i]));
        // The first three numbers are the normal.
        let corners = [3, 6, 9].map(|i| Point3::new(number(i), number(i + 1), number(i + 2)));
        if !corners.iter().all(|point| is_finite(*point)) {
            return Err(StlError::NotFinite { index });
        }
        triangles.push(corners);
    }
    Ok(triangles)
}

fn is_finite(point: Point3) -> bool {
    point.x.is_finite() && point.y.is_finite() && point.z.is_finite()
}

/// Reads a text file word by word. Line breaks only matter after names.
struct Text<'a> {
    rest: &'a [u8],
    line: usize,
}

impl<'a> Text<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            rest: bytes,
            line: 1,
        }
    }

    /// `solid name (facet ... endfacet)* endsolid name`, once or several times.
    fn read(mut self, limits: &Limits) -> Result<Vec<[Point3; 3]>, StlError> {
        let mut triangles = Vec::new();
        while let Some(word) = self.next() {
            self.check(Some(word), "solid")?;
            self.skip_line();
            loop {
                let word = self.next();
                if is(word, "endsolid") {
                    self.skip_line();
                    break;
                }
                self.check_as(word, "facet", "\"facet\" or \"endsolid\"")?;
                if triangles.len() == limits.max_triangles {
                    let limit = limits.max_triangles;
                    return Err(StlError::TooManyTriangles { limit });
                }
                triangles.push(self.facet()?);
            }
        }
        Ok(triangles)
    }

    /// What follows `facet`.
    fn facet(&mut self) -> Result<[Point3; 3], StlError> {
        self.expect("normal")?;
        for _ in 0..3 {
            // Some programs write "nan" for triangles without area.
            let word = self.next();
            if parse(word).is_none() {
                return Err(self.unexpected(word, "a number"));
            }
        }
        self.expect("outer")?;
        self.expect("loop")?;
        let mut corners = [Point3::ORIGIN; 3];
        for corner in &mut corners {
            self.expect("vertex")?;
            *corner = Point3::new(self.coordinate()?, self.coordinate()?, self.coordinate()?);
        }
        self.expect("endloop")?;
        self.expect("endfacet")?;
        Ok(corners)
    }

    fn coordinate(&mut self) -> Result<f64, StlError> {
        let word = self.next();
        let number = parse(word).filter(|number| number.is_finite());
        number.ok_or_else(|| self.unexpected(word, "a finite number"))
    }

    fn expect(&mut self, keyword: &'static str) -> Result<(), StlError> {
        let word = self.next();
        self.check(word, keyword)
    }

    fn check(&self, word: Option<&[u8]>, keyword: &'static str) -> Result<(), StlError> {
        self.check_as(word, keyword, keyword)
    }

    fn check_as(
        &self,
        word: Option<&[u8]>,
        keyword: &str,
        expected: &'static str,
    ) -> Result<(), StlError> {
        if is(word, keyword) {
            Ok(())
        } else {
            Err(self.unexpected(word, expected))
        }
    }

    fn unexpected(&self, word: Option<&[u8]>, expected: &'static str) -> StlError {
        let found = word.map_or("the end of the file".to_owned(), |word| {
            // A character has at most four bytes.
            let start = String::from_utf8_lossy(&word[..word.len().min(4 * MAX_QUOTE)]);
            let quote: String = start.chars().take(MAX_QUOTE).collect();
            format!("{quote:?}")
        });
        StlError::Syntax {
            line: self.line,
            expected,
            found,
        }
    }

    /// The next word, or `None` at the end.
    fn next(&mut self) -> Option<&'a [u8]> {
        let start = self.rest.iter().position(|byte| !is_space(*byte))?;
        let skipped = &self.rest[..start];
        self.line += skipped.iter().filter(|&&byte| byte == b'\n').count();
        self.rest = &self.rest[start..];
        let length = self.rest.iter().position(|byte| is_space(*byte));
        let (word, rest) = self.rest.split_at(length.unwrap_or(self.rest.len()));
        self.rest = rest;
        Some(word)
    }

    /// Skips the name of a solid, which may have spaces. The line break stays, to be
    /// counted later.
    fn skip_line(&mut self) {
        let end = self.rest.iter().position(|&byte| byte == b'\n');
        self.rest = &self.rest[end.unwrap_or(self.rest.len())..];
    }
}

fn is_space(byte: u8) -> bool {
    byte.is_ascii_whitespace()
}

fn is(word: Option<&[u8]>, keyword: &str) -> bool {
    word.is_some_and(|word| word.eq_ignore_ascii_case(keyword.as_bytes()))
}

fn parse(word: Option<&[u8]>) -> Option<f64> {
    str::from_utf8(word?).ok()?.parse().ok()
}

/// Writes triangles as a binary STL file. Its numbers have 32 bits, so a corner moves by up to
/// 0.00001 mm at 200 mm from the origin. Triangles that lose their area this way are left out.
///
/// # References
///
/// - [STL](https://en.wikipedia.org/wiki/STL_(file_format))
/// - [Single-precision floating-point format](https://en.wikipedia.org/wiki/Single-precision_floating-point_format)
pub fn write(triangles: impl IntoIterator<Item = [Point3; 3]>) -> Vec<u8> {
    let mut bytes = vec![0; PREFIX_SIZE];
    // It must not start with "solid", which would announce a text.
    let header = b"Binary STL made by Slicerin, in millimetres";
    bytes[..header.len()].copy_from_slice(header);
    let mut count: u32 = 0;
    for corners in triangles {
        let [a, b, c] = corners.map(|corner| [corner.x as f32, corner.y as f32, corner.z as f32]);
        if a == b || b == c || c == a {
            continue;
        }
        let [p, q, r] = corners;
        let normal = (q - p).cross(r - p).normalized().unwrap_or(Vec3::ZERO);
        let normal = [normal.x as f32, normal.y as f32, normal.z as f32];
        for number in [normal, a, b, c].as_flattened() {
            bytes.extend(number.to_le_bytes());
        }
        bytes.extend([0; 2]);
        count += 1;
    }
    bytes[HEADER_SIZE..PREFIX_SIZE].copy_from_slice(&count.to_le_bytes());
    bytes
}

/// Writes triangles as an STL file with text. It is about five times as large as a binary one, but its numbers are the
/// shortest that give exactly the same coordinates when [`read`] reads them, so that nothing moves.
///
/// # References
///
/// - [STL](https://en.wikipedia.org/wiki/STL_(file_format))
pub fn write_text(triangles: impl IntoIterator<Item = [Point3; 3]>) -> String {
    let mut text = String::from("solid slicerin\n");
    for corners in triangles {
        let [p, q, r] = corners;
        let normal = (q - p).cross(r - p).normalized().unwrap_or(Vec3::ZERO);
        let normal = [normal.x as f32, normal.y as f32, normal.z as f32];
        let [x, y, z] = normal;
        text += &format!("facet normal {x} {y} {z}\nouter loop\n");
        for Point3 { x, y, z } in corners {
            text += &format!("vertex {x} {y} {z}\n");
        }
        text += "endloop\nendfacet\n";
    }
    text + "endsolid slicerin\n"
}

#[cfg(test)]
mod tests {
    use proptest::{collection::vec, prelude::*, sample::Index};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const TEXT: &str = "solid two words
facet normal 0 0 1
  outer loop
    vertex 0 0 0
    vertex 1.5e1 -0 +0
    vertex 0 1 .5
  endloop
endfacet
endsolid two words
";

    #[test]
    fn text_keeps_every_coordinate() {
        let third = 1.0 / 3.0;
        let corners = [
            Point3::new(third, -200.0 * third, 1e-9),
            Point3::new(-0.0, 1e21, 5e-324),
            Point3::new(64.883_415_191_339_8, 0.1 + 0.2, 26.1),
        ];
        let text = write_text([corners; 2]);
        assert_eq!(read_all(text.as_bytes()).unwrap(), [corners; 2]);
    }

    fn read_all(bytes: &[u8]) -> Result<Vec<[Point3; 3]>, StlError> {
        read(bytes, &Limits::default())
    }

    fn triangle() -> [Point3; 3] {
        [[0.0; 3], [15.0, 0.0, 0.0], [0.0, 1.0, 0.5]].map(|[x, y, z]| Point3::new(x, y, z))
    }

    fn binary(header: &str, triangles: &[[Point3; 3]]) -> Vec<u8> {
        let mut bytes = header.as_bytes().to_vec();
        bytes.resize(HEADER_SIZE, b' ');
        bytes.extend((triangles.len() as u32).to_le_bytes());
        for corners in triangles {
            bytes.extend([0; 12]);
            for value in corners.iter().flat_map(|p| [p.x, p.y, p.z]) {
                bytes.extend((value as f32).to_le_bytes());
            }
            bytes.extend([0; 2]);
        }
        bytes
    }

    #[test]
    fn what_is_written_is_read() {
        let [a, b, c] = triangle().map(|corner| corner + Vec3::X * 100.0);
        let near = a + Vec3::new(1e-12, 0.0, 0.0);
        let bytes = write([[a, b, c], [a, near, c]]);
        assert_eq!(bytes.len(), PREFIX_SIZE + TRIANGLE_SIZE);
        assert_eq!(read_all(&bytes), Ok(vec![[a, b, c]]));
    }

    #[test]
    fn text_is_read() {
        assert_eq!(read_all(TEXT.as_bytes()), Ok(vec![triangle()]));
        // Several solids, capital letters, line breaks of Windows, and a wrong normal.
        let twice = TEXT.repeat(2).to_uppercase().replace('\n', "\r\n");
        let twice = twice.replace("NORMAL 0", "NORMAL NaN");
        assert_eq!(read_all(twice.as_bytes()), Ok(vec![triangle(); 2]));
        assert_eq!(read_all(b" solid\nendsolid"), Ok(vec![]));
    }

    #[test]
    fn binary_is_read() {
        let triangles = vec![triangle(); 3];
        // A header like that of a text file is common.
        for header in ["", "solid made by a program"] {
            assert_eq!(read_all(&binary(header, &triangles)), Ok(triangles.clone()));
        }
        let mut longer = binary("", &triangles);
        longer.push(7);
        assert_eq!(read_all(&longer), Ok(triangles));
    }

    #[test]
    fn errors_say_where_the_problem_is() {
        let broken = TEXT.replace("vertex 0 1 .5", "vertex 0 one .5");
        let error = read_all(broken.as_bytes()).unwrap_err();
        let expected = "line 6: expected a finite number, found \"one\"";
        assert_eq!(error.to_string(), expected);

        let half = &TEXT[..TEXT.find("endloop").unwrap()];
        let error = read_all(half.as_bytes()).unwrap_err();
        let expected = "line 6: expected endloop, found the end of the file";
        assert_eq!(error.to_string(), expected);

        let quad = TEXT.replace("  endloop", "vertex 0 0 0\n  endloop");
        let error = read_all(quad.as_bytes()).unwrap_err();
        assert!(matches!(error, StlError::Syntax { line: 7, .. }), "{error}");

        for word in ["inf", "NaN", "1e999"] {
            let broken = TEXT.replace("1.5e1", word);
            assert!(read_all(broken.as_bytes()).is_err(), "{word}");
        }
    }

    #[test]
    fn incomplete_binary_files_are_rejected() {
        let bytes = binary("", &[triangle(); 2]);
        let expected = StlError::Truncated {
            triangles: 2,
            expected: 184,
            size: 183,
        };
        assert_eq!(read_all(&bytes[..183]), Err(expected));
        assert_eq!(read_all(&[]), Err(StlError::NotStl { size: 0 }));
        // Four thousand million triangles need no memory if they are not there.
        let mut bytes = bytes;
        bytes[HEADER_SIZE..PREFIX_SIZE].fill(0xff);
        assert!(matches!(read_all(&bytes), Err(StlError::Truncated { .. })));
    }

    #[test]
    fn binary_coordinates_must_be_finite() {
        let mut triangles = [triangle(); 2];
        triangles[1][2].z = f64::INFINITY;
        let result = read_all(&binary("", &triangles));
        assert_eq!(result, Err(StlError::NotFinite { index: 1 }));
    }

    #[test]
    fn limits_hold() {
        let limits = Limits {
            max_triangles: 1,
            ..Limits::default()
        };
        let expected = Err(StlError::TooManyTriangles { limit: 1 });
        assert_eq!(read(TEXT.repeat(2).as_bytes(), &limits), expected);
        assert_eq!(read(&binary("", &[triangle(); 2]), &limits), expected);
        assert!(read(TEXT.as_bytes(), &limits).is_ok());
    }

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in vec(any::<u8>(), 0..400), is_text: bool) {
            let start: &[u8] = if is_text { b"solid\nfacet " } else { b"" };
            let _ = read_all(&[start, &bytes].concat());
        }

        #[test]
        fn damaged_files_never_panic(
            is_text: bool, changes in vec((any::<Index>(), any::<u8>()), 0..5), end: Index,
        ) {
            let mut bytes = if is_text {
                TEXT.repeat(2).into_bytes()
            } else {
                binary("solid", &[triangle(); 3])
            };
            for (place, value) in changes {
                let place = place.index(bytes.len());
                bytes[place] = value;
            }
            let _ = read_all(&bytes);
            let _ = read_all(&bytes[..end.index(bytes.len())]);
        }

        #[test]
        fn numbers_are_kept(values in vec(-1e6_f32..1e6, 9)) {
            let point = |i: usize| {
                let [x, y, z] = [0, 1, 2].map(|axis| f64::from(values[i + axis]));
                Point3::new(x, y, z)
            };
            let triangle = [point(0), point(3), point(6)];
            prop_assert_eq!(read_all(&binary("", &[triangle])), Ok(vec![triangle]));
            let vertex = |p: &Point3| format!("vertex {} {} {:e}\n", p.x, p.y, p.z);
            let vertices: String = triangle.iter().map(vertex).collect();
            let text = format!(
                "solid\nfacet normal 0 0 0 outer loop {vertices} endloop endfacet\nendsolid"
            );
            prop_assert_eq!(read_all(text.as_bytes()), Ok(vec![triangle]));
        }
    }
}
