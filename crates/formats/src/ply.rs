//! PLY: lists of vertices and faces with any properties, as text or binary.
//!
//! The header describes the elements and their properties. Only the coordinates and normals of the
//! vertices and the corners of the faces are used; colours and everything else are skipped.
//!
//! # References
//!
//! - [PLY](https://en.wikipedia.org/wiki/PLY_(file_format))

use std::str::{self, SplitAsciiWhitespace};

use slicerin_kernel::{Point3, PointCloud, Vec3};
use thiserror::Error;

use crate::Limits;

/// Longest header, in lines. Real ones have about 20.
const MAX_HEADER: usize = 1000;
/// Most corners of a face. Files with more are damaged.
const MAX_CORNERS: usize = 1000;

/// What a PLY file contains.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ply {
    /// The vertices.
    pub cloud: PointCloud,
    /// Numbers of the corners of each triangle. Other faces are divided. Empty if the file only
    /// has points.
    pub triangles: Vec<[u32; 3]>,
}

/// Why a file is not a valid PLY.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PlyError {
    /// A line of the header has something else than it should.
    #[error("line {line} of the header: expected {expected}")]
    Header {
        /// The line, starting with one.
        line: usize,
        /// What should be there.
        expected: &'static str,
    },
    /// The vertices have no coordinates.
    #[error("the vertices have no properties `x`, `y` and `z`")]
    NoCoordinates,
    /// The file ends too early.
    #[error("the file is incomplete: it ends in {element} {index}")]
    Truncated {
        /// Name of the element.
        element: String,
        /// Its position, starting with zero.
        index: usize,
    },
    /// Something is not a number, or not one that can be there.
    #[error("{element} {index} has a value that cannot be used")]
    Value {
        /// Name of the element.
        element: String,
        /// Its position, starting with zero.
        index: usize,
    },
    /// The file has more points or faces than allowed.
    #[error("the file has more than {limit} {what}, the maximum allowed")]
    TooMany {
        /// What there are too many of.
        what: &'static str,
        /// The limit.
        limit: usize,
    },
}

/// Whether a file starts like a PLY.
pub fn is_ply(bytes: &[u8]) -> bool {
    bytes.starts_with(b"ply\n") || bytes.starts_with(b"ply\r")
}

/// Whether the header of a PLY file announces faces, and so a surface and not only points.
pub fn has_faces(bytes: &[u8]) -> bool {
    let faces = |element: &Element| element.name == "face" && element.count > 0;
    header(bytes).is_ok_and(|(_, elements, _)| elements.iter().any(faces))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Text,
    Little,
    Big,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Number {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Number {
    fn new(name: &str) -> Option<Self> {
        Some(match name {
            "char" | "int8" => Self::I8,
            "uchar" | "uint8" => Self::U8,
            "short" | "int16" => Self::I16,
            "ushort" | "uint16" => Self::U16,
            "int" | "int32" => Self::I32,
            "uint" | "uint32" => Self::U32,
            "float" | "float32" => Self::F32,
            "double" | "float64" => Self::F64,
            _ => return None,
        })
    }

    fn size(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::I32 | Self::U32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    /// Reads a number whose bytes start with the least significant one.
    fn decode(self, b: [u8; 8]) -> f64 {
        let four = [b[0], b[1], b[2], b[3]];
        match self {
            Self::I8 => f64::from(i8::from_le_bytes([b[0]])),
            Self::U8 => f64::from(b[0]),
            Self::I16 => f64::from(i16::from_le_bytes([b[0], b[1]])),
            Self::U16 => f64::from(u16::from_le_bytes([b[0], b[1]])),
            Self::I32 => f64::from(i32::from_le_bytes(four)),
            Self::U32 => f64::from(u32::from_le_bytes(four)),
            Self::F32 => f64::from(f32::from_le_bytes(four)),
            Self::F64 => f64::from_le_bytes(b),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Property {
    name: String,
    /// The type of the length, if it is a list.
    length: Option<Number>,
    number: Number,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Element {
    name: String,
    count: usize,
    properties: Vec<Property>,
}

/// Reads a PLY file.
///
/// ```
/// use slicerin_formats::{Limits, ply};
///
/// let text = "ply
/// format ascii 1.0
/// element vertex 2
/// property float x
/// property float y
/// property float z
/// end_header
/// 0 0 0
/// 1 2 3
/// ";
/// let file = ply::read(text.as_bytes(), &Limits::default()).unwrap();
/// assert_eq!(file.cloud.points.len(), 2);
/// ```
///
/// # References
///
/// - [PLY](https://en.wikipedia.org/wiki/PLY_(file_format))
pub fn read(bytes: &[u8], limits: &Limits) -> Result<Ply, PlyError> {
    let (encoding, elements, body) = header(bytes)?;
    let mut values = match encoding {
        Encoding::Text => Values::Text(
            str::from_utf8(body)
                .unwrap_or_else(|error| {
                    // What comes before the first strange character can still be read.
                    str::from_utf8(&body[..error.valid_up_to()]).unwrap_or_default()
                })
                .split_ascii_whitespace(),
        ),
        Encoding::Little | Encoding::Big => Values::Binary {
            rest: body,
            is_big: encoding == Encoding::Big,
        },
    };
    let mut ply = Ply::default();
    for element in &elements {
        match element.name.as_str() {
            "vertex" => read_vertices(element, &mut values, limits, &mut ply.cloud)?,
            "face" => read_faces(element, &mut values, limits, &mut ply.triangles)?,
            // Nothing after the faces matters.
            _ if !ply.cloud.points.is_empty() && !ply.triangles.is_empty() => break,
            _ => {
                for index in 0..element.count {
                    for property in &element.properties {
                        let count = values.length(property, element, index)?;
                        for _ in 0..count {
                            values.next(property.number, element, index)?;
                        }
                    }
                    // An element without properties has no bytes, so its count proves nothing.
                    if element.properties.is_empty() {
                        break;
                    }
                }
            }
        }
    }
    let count = ply.cloud.points.len();
    let is_wrong = |corners: &[u32; 3]| corners.iter().any(|&corner| corner as usize >= count);
    if let Some(index) = ply.triangles.iter().position(is_wrong) {
        let element = "face".to_owned();
        return Err(PlyError::Value { element, index });
    }
    Ok(ply)
}

fn header(bytes: &[u8]) -> Result<(Encoding, Vec<Element>, &[u8]), PlyError> {
    let mut rest = bytes;
    let mut encoding = None;
    let mut elements: Vec<Element> = Vec::new();
    for line in 1..=MAX_HEADER {
        let error = |expected| PlyError::Header { line, expected };
        let end = rest.iter().position(|&byte| byte == b'\n');
        let end = end.ok_or_else(|| error("`end_header`"))?;
        let text = str::from_utf8(&rest[..end]).unwrap_or("comment");
        rest = &rest[end + 1..];
        let mut words = text.split_ascii_whitespace();
        match (line, words.next()) {
            (1, Some("ply")) => {}
            (1, _) => return Err(error("`ply`")),
            (_, None | Some("comment" | "obj_info")) => {}
            (_, Some("format")) => {
                encoding = Some(match words.next() {
                    Some("ascii") => Encoding::Text,
                    Some("binary_little_endian") => Encoding::Little,
                    Some("binary_big_endian") => Encoding::Big,
                    _ => return Err(error("a format such as `ascii`")),
                });
            }
            (_, Some("element")) => {
                let name = words.next().ok_or_else(|| error("a name"))?;
                let count: Option<u64> = words.next().and_then(|word| word.parse().ok());
                // In wasm, `usize` has 32 bits. A number that does not fit is over every limit.
                let count = count.map(|count| usize::try_from(count).unwrap_or(usize::MAX));
                elements.push(Element {
                    name: name.to_owned(),
                    count: count.ok_or_else(|| error("the number of elements"))?,
                    properties: Vec::new(),
                });
            }
            (_, Some("property")) => {
                let mut kind = || words.next().ok_or_else(|| error("a type"));
                let number = |name: &str| Number::new(name).ok_or_else(|| error("a type"));
                let (length, number) = match kind()? {
                    "list" => (Some(number(kind()?)?), number(kind()?)?),
                    name => (None, number(name)?),
                };
                let name = words.next().ok_or_else(|| error("a name"))?;
                let element = elements.last_mut().ok_or_else(|| error("an element"))?;
                element.properties.push(Property {
                    name: name.to_owned(),
                    length,
                    number,
                });
            }
            (_, Some("end_header")) => {
                let encoding = encoding.ok_or_else(|| error("a line with the format before"))?;
                return Ok((encoding, elements, rest));
            }
            _ => return Err(error("`element`, `property` or `end_header`")),
        }
    }
    let (line, expected) = (MAX_HEADER, "`end_header`");
    Err(PlyError::Header { line, expected })
}

/// The numbers after the header, one after another.
enum Values<'a> {
    Text(SplitAsciiWhitespace<'a>),
    Binary { rest: &'a [u8], is_big: bool },
}

impl Values<'_> {
    fn next(&mut self, number: Number, element: &Element, index: usize) -> Result<f64, PlyError> {
        let truncated = || PlyError::Truncated {
            element: element.name.clone(),
            index,
        };
        match self {
            Self::Text(words) => {
                let word = words.next().ok_or_else(truncated)?;
                word.parse().map_err(|_| value(element, index))
            }
            Self::Binary { rest, is_big } => {
                let (bytes, after) = rest.split_at_checked(number.size()).ok_or_else(truncated)?;
                *rest = after;
                let mut ordered = [0; 8];
                ordered[..bytes.len()].copy_from_slice(bytes);
                if *is_big {
                    ordered[..bytes.len()].reverse();
                }
                Ok(number.decode(ordered))
            }
        }
    }

    /// How many numbers a property has.
    fn length(
        &mut self,
        property: &Property,
        element: &Element,
        index: usize,
    ) -> Result<usize, PlyError> {
        let Some(length) = property.length else {
            return Ok(1);
        };
        let length = self.next(length, element, index)?;
        // The list may have any length, because each number of it is checked to be there.
        let is_count = length >= 0.0 && length.fract() == 0.0 && length <= f64::from(u32::MAX);
        if is_count {
            Ok(length as usize)
        } else {
            Err(value(element, index))
        }
    }
}

fn value(element: &Element, index: usize) -> PlyError {
    PlyError::Value {
        element: element.name.clone(),
        index,
    }
}

fn read_vertices(
    element: &Element,
    values: &mut Values,
    limits: &Limits,
    cloud: &mut PointCloud,
) -> Result<(), PlyError> {
    if element.count > limits.max_points {
        return Err(PlyError::TooMany {
            what: "points",
            limit: limits.max_points,
        });
    }
    let place = |name: &str| {
        let mut properties = element.properties.iter();
        properties.position(|property| property.name == name && property.length.is_none())
    };
    let places = |names: [&str; 3]| {
        let [x, y, z] = names.map(place);
        Some([x?, y?, z?])
    };
    let point = places(["x", "y", "z"]).ok_or(PlyError::NoCoordinates)?;
    let normal = places(["nx", "ny", "nz"]);
    let mut row = vec![0.0; element.properties.len()];
    for index in 0..element.count {
        for (property, place) in element.properties.iter().zip(&mut row) {
            let count = values.length(property, element, index)?;
            for _ in 0..count {
                *place = values.next(property.number, element, index)?;
            }
        }
        let [x, y, z] = point.map(|place| row[place]);
        if !(x.is_finite() && y.is_finite() && z.is_finite()) {
            // Some scanners write this for the directions without an echo.
            continue;
        }
        cloud.points.push(Point3::new(x, y, z));
        if let Some(normal) = normal {
            let [x, y, z] = normal.map(|place| row[place]);
            let is_finite = x.is_finite() && y.is_finite() && z.is_finite();
            let normal = if is_finite {
                Vec3::new(x, y, z)
            } else {
                Vec3::ZERO
            };
            cloud.normals.push(normal);
        }
    }
    Ok(())
}

/// Reads faces, and divides those with more than three corners by diagonals from the first one.
fn read_faces(
    element: &Element,
    values: &mut Values,
    limits: &Limits,
    triangles: &mut Vec<[u32; 3]>,
) -> Result<(), PlyError> {
    let is_corners = |property: &Property| {
        property.length.is_some() && matches!(&*property.name, "vertex_indices" | "vertex_index")
    };
    let mut corners: Vec<u32> = Vec::new();
    for index in 0..element.count {
        if element.properties.is_empty() {
            break;
        }
        for property in &element.properties {
            let count = values.length(property, element, index)?;
            let is_corners = is_corners(property);
            if is_corners && count > MAX_CORNERS {
                return Err(value(element, index));
            }
            corners.clear();
            for _ in 0..count {
                let number = values.next(property.number, element, index)?;
                if is_corners {
                    let is_index = number >= 0.0 && number < f64::from(u32::MAX);
                    if !is_index || number.fract() != 0.0 {
                        return Err(value(element, index));
                    }
                    corners.push(number as u32);
                }
            }
            for pair in corners.windows(2).skip(1) {
                if triangles.len() == limits.max_triangles {
                    return Err(PlyError::TooMany {
                        what: "triangles",
                        limit: limits.max_triangles,
                    });
                }
                triangles.push([corners[0], pair[0], pair[1]]);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use proptest::{collection::vec, prelude::*, sample::Index};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const HEADER: &str = "ply
format FORMAT 1.0
comment made by hand
element vertex 4
property float x
property float y
property double z
property uchar red
property float nx
property float ny
property float nz
element face 1
property list uchar int vertex_indices
property uchar quality
element edge 1
property int from
end_header
";

    fn header(format: &str) -> Vec<u8> {
        HEADER.replace("FORMAT", format).into_bytes()
    }

    fn text() -> Vec<u8> {
        let rows = "0 0 0 255 0 0 1\n1 0 0 255 0 0 1\r\n1 1 0.5 255 0 0 1\n0 1 0 9 nan 0 1\n4 0 1 2 3 7\n0\n";
        [header("ascii"), rows.as_bytes().to_vec()].concat()
    }

    fn binary(is_big: bool) -> Vec<u8> {
        let mut bytes = header(if is_big {
            "binary_big_endian"
        } else {
            "binary_little_endian"
        });
        let mut put = |mut number: Vec<u8>| {
            if is_big {
                number.reverse();
            }
            bytes.extend(number);
        };
        let rows = [
            ([0.0, 0.0], 0.0, 0.0_f32),
            ([1.0, 0.0], 0.0, 0.0),
            ([1.0, 1.0], 0.5, 0.0),
            ([0.0, 1.0], 0.0, f32::NAN),
        ];
        for ([x, y], z, nx) in rows {
            put(f32::to_le_bytes(x).to_vec());
            put(f32::to_le_bytes(y).to_vec());
            put(f64::to_le_bytes(z).to_vec());
            put(vec![255]);
            for normal in [nx, 0.0, 1.0] {
                put(normal.to_le_bytes().to_vec());
            }
        }
        put(vec![4]);
        for corner in 0..4_i32 {
            put(corner.to_le_bytes().to_vec());
        }
        put(vec![7]);
        put(0_i32.to_le_bytes().to_vec());
        bytes
    }

    fn read_all(bytes: &[u8]) -> Result<Ply, PlyError> {
        read(bytes, &Limits::default())
    }

    #[test]
    fn all_encodings_give_the_same() {
        let ply = read_all(&text()).unwrap();
        assert!(is_ply(&text()));
        assert_eq!(ply.cloud.points.len(), 4);
        assert_eq!(ply.cloud.points[2], Point3::new(1.0, 1.0, 0.5));
        assert_eq!(ply.cloud.normals[0], Vec3::Z);
        assert_eq!(ply.cloud.normals[3], Vec3::ZERO);
        assert_eq!(ply.triangles, [[0, 1, 2], [0, 2, 3]]);
        assert_eq!(read_all(&binary(false)).unwrap(), ply);
        assert_eq!(read_all(&binary(true)).unwrap(), ply);
    }

    #[test]
    fn errors_say_where() {
        let change = |from: &str, to: &str| {
            let text = String::from_utf8(text()).unwrap();
            read_all(text.replace(from, to).as_bytes()).unwrap_err()
        };
        let line = |line, expected| PlyError::Header { line, expected };
        assert_eq!(change("ascii", "odd"), line(2, "a format such as `ascii`"));
        assert_eq!(change("double z", "word z"), line(7, "a type"));
        assert_eq!(change("float x", "float a"), PlyError::NoCoordinates);
        let at = |element: &str, index| (element.to_owned(), index);
        let (element, index) = at("vertex", 2);
        assert_eq!(
            change("1 1 0.5", "1 one 1"),
            PlyError::Value { element, index }
        );
        let (element, index) = at("face", 1);
        assert_eq!(
            change("4 0 1 2 3", "4 0 1 2 4"),
            PlyError::Value { element, index }
        );
        let (element, index) = at("face", 0);
        assert_eq!(
            change("4 0 1 2 3 7\n0\n", "4 0 1"),
            PlyError::Truncated { element, index }
        );
    }

    #[test]
    fn a_huge_count_needs_no_memory() {
        let huge = String::from_utf8(text()).unwrap();
        let huge = huge.replace("vertex 4", "vertex 9000000000");
        let limits = Limits::default();
        let limit = limits.max_points;
        let what = "points";
        assert_eq!(
            read_all(huge.as_bytes()),
            Err(PlyError::TooMany { what, limit })
        );
    }

    proptest! {
        #[test]
        fn damaged_files_never_panic(
            changes in vec((any::<Index>(), any::<u8>()), 0..8),
            length in any::<Index>(),
            kind in 0..3,
        ) {
            let mut bytes = match kind {
                0 => text(),
                kind => binary(kind == 1),
            };
            for (index, byte) in changes {
                let index = index.index(bytes.len());
                bytes[index] = byte;
            }
            bytes.truncate(length.index(bytes.len() + 1).max(bytes.len() / 2));
            let _ = read_all(&bytes);
        }
    }
}
