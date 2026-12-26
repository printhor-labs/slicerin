//! Photos: JPEG and PNG files as brightness and colour.
//!
//! # References
//!
//! - [JPEG](https://en.wikipedia.org/wiki/JPEG)
//! - [PNG](https://en.wikipedia.org/wiki/PNG)
//! - [Exif](https://en.wikipedia.org/wiki/Exif)

use std::io::Cursor;

use exif::{In, Tag, Value};
use image::codecs::jpeg::JpegDecoder;
use image::codecs::png::PngDecoder;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageError};
use thiserror::Error;

/// Most pixels of a photo. Phones have up to 200 million, but usually save 12 or 24 million.
const MOST_PIXELS: u64 = 60_000_000;

/// A photo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Photo {
    /// Number of columns.
    pub width: usize,
    /// Number of rows.
    pub height: usize,
    /// Brightness of each pixel, row by row from the top, as they are stored: the file may say that
    /// they should be turned to be shown.
    pub brightness: Vec<u8>,
    /// Cb and Cr of each square of four pixels, row by row from the top. A last row or column without
    /// a partner has squares of its own. Eyes and most cameras see colours less sharply.
    pub colour: Vec<[u8; 2]>,
    /// Which lens and zoom the camera used, as a number that is only good to compare photos of one
    /// camera. It is zero if the file does not say it.
    pub lens: u32,
}

/// Why a photo cannot be read.
#[derive(Debug, Error)]
pub enum PhotoError {
    /// A format of newer phones.
    #[error(
        "HEIC and AVIF photos cannot be read: save them as JPEG. On an iPhone, choose Settings, Camera, \
         Formats, Most Compatible before taking them"
    )]
    Heic,
    /// Another format.
    #[error("it is not a JPEG or PNG photo")]
    Unknown,
    /// Too many pixels.
    #[error("it has {width} x {height} pixels, but at most 60 million are possible")]
    TooLarge {
        /// Number of columns.
        width: u32,
        /// Number of rows.
        height: u32,
    },
    /// The file is damaged.
    #[error(transparent)]
    Damaged(#[from] ImageError),
}

/// Whether a file is a photo, going by its first bytes. It may still be one that cannot be read.
pub fn is_photo(bytes: &[u8]) -> bool {
    is_jpeg(bytes) || is_png(bytes) || is_heic(bytes)
}

fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0xd8, 0xff])
}

fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

/// # References
///
/// - [High Efficiency Image File Format](https://en.wikipedia.org/wiki/High_Efficiency_Image_File_Format)
fn is_heic(bytes: &[u8]) -> bool {
    const BRANDS: [&[u8]; 8] = [
        b"heic", b"heix", b"hevc", b"heim", b"heis", b"mif1", b"msf1", b"avif",
    ];
    bytes.get(4..8) == Some(b"ftyp")
        && bytes
            .get(8..12)
            .is_some_and(|brand| BRANDS.contains(&brand))
}

/// A small picture in colour, to recognise a photo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumbnail {
    /// Number of columns.
    pub width: usize,
    /// Number of rows.
    pub height: usize,
    /// Red, green and blue of each pixel, row by row from the top, turned as it should be shown.
    pub rgb: Vec<u8>,
}

/// Reads a photo.
///
/// # Errors
///
/// See [`PhotoError`].
pub fn read(bytes: &[u8]) -> Result<Photo, PhotoError> {
    read_with_thumbnail(bytes, 0).map(|(photo, _)| photo)
}

/// Reads a photo and makes a picture of it with at most `longest` pixels on each side.
///
/// # Errors
///
/// See [`PhotoError`].
pub fn read_with_thumbnail(bytes: &[u8], longest: u32) -> Result<(Photo, Thumbnail), PhotoError> {
    if is_jpeg(bytes) {
        decoded(JpegDecoder::new(Cursor::new(bytes))?, longest)
    } else if is_png(bytes) {
        decoded(PngDecoder::new(Cursor::new(bytes))?, longest)
    } else if is_heic(bytes) {
        Err(PhotoError::Heic)
    } else {
        Err(PhotoError::Unknown)
    }
}

fn decoded(mut decoder: impl ImageDecoder, longest: u32) -> Result<(Photo, Thumbnail), PhotoError> {
    let (width, height) = decoder.dimensions();
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MOST_PIXELS || pixels == 0 {
        return Err(PhotoError::TooLarge { width, height });
    }
    // What the file says about the camera is not needed.
    let lens = decoder.exif_metadata().ok().flatten().map_or(0, lens);
    let turn = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let picture = DynamicImage::from_decoder(decoder)?;
    let thumbnail = if longest == 0 {
        Thumbnail {
            width: 0,
            height: 0,
            rgb: Vec::new(),
        }
    } else {
        let mut small = picture.thumbnail(longest, longest);
        small.apply_orientation(turn);
        let small = small.into_rgb8();
        Thumbnail {
            width: small.width() as usize,
            height: small.height() as usize,
            rgb: small.into_raw(),
        }
    };
    let rgb = picture.to_rgb8();
    let colour = colour(rgb.as_raw(), width as usize);
    drop(rgb);
    let photo = Photo {
        width: width as usize,
        height: height as usize,
        colour,
        brightness: picture.into_luma8().into_raw(),
        lens,
    };
    Ok((photo, thumbnail))
}

/// The colour of each square of four pixels: how much blue and red differ from the brightness.
///
/// # References
///
/// - [YCbCr: JPEG conversion](https://en.wikipedia.org/wiki/YCbCr#JPEG_conversion)
fn colour(rgb: &[u8], width: usize) -> Vec<[u8; 2]> {
    let row = 3 * width;
    let mut result = Vec::with_capacity(rgb.len() / 12 + width);
    for rows in rgb.chunks(2 * row) {
        for x in (0..row).step_by(6) {
            let (mut sums, mut count) = ([0_i32; 3], 0);
            for row in rows.chunks(row) {
                for pixel in row[x..row.len().min(x + 6)].as_chunks::<3>().0 {
                    for (sum, value) in sums.iter_mut().zip(pixel) {
                        *sum += i32::from(*value);
                    }
                    count += 1;
                }
            }
            let [red, green, blue] = sums;
            // In parts of 1000, and rounded.
            let scaled = |sum: i32| {
                let value = 128_000 * count + sum + 500 * count;
                (value / (1000 * count)).clamp(0, 255) as u8
            };
            result.push([
                scaled(500 * blue - 169 * red - 331 * green),
                scaled(500 * red - 419 * green - 81 * blue),
            ]);
        }
    }
    result
}

/// The focal length, and the one of a film camera that shows the same, which also tells the digital
/// zoom.
fn lens(exif: Vec<u8>) -> u32 {
    let mut reader = exif::Reader::new();
    let Ok(exif) = reader.continue_on_error(true).read_raw(exif) else {
        return 0;
    };
    let focal = match exif
        .get_field(Tag::FocalLength, In::PRIMARY)
        .map(|field| &field.value)
    {
        Some(Value::Rational(values)) => values.first().map_or(0.0, |value| value.to_f64()),
        _ => 0.0,
    };
    let film = exif.get_field(Tag::FocalLengthIn35mmFilm, In::PRIMARY);
    let film = film.and_then(|field| field.value.get_uint(0)).unwrap_or(0);
    // Numbers that are not possible become the largest or zero.
    u32::from((focal * 100.0) as u16) << 16 | film.min(0xffff)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use image::codecs::jpeg::JpegEncoder;
    use image::{ExtendedColorType, ImageEncoder};

    use super::*;

    /// A photo that is dark on the left, and what its camera wrote: 4.25 mm, like 26 mm of a film
    /// camera.
    fn jpeg() -> Vec<u8> {
        let pixels: Vec<u8> = (0..64 * 32)
            .map(|i| if i % 64 < 32 { 40 } else { 200 })
            .collect();
        let mut file = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut file, 95);
        let mut exif = b"II*\0\x08\0\0\0\x01\0\x69\x87\x04\0\x01\0\0\0\x1a\0\0\0\0\0\0\0".to_vec();
        exif.extend(
            b"\x02\0\x0a\x92\x05\0\x01\0\0\0\x38\0\0\0\x05\xa4\x03\0\x01\0\0\0\x1a\0\0\0\0\0\0\0",
        );
        exif.extend(b"\xa9\x01\0\0\x64\0\0\0");
        encoder.set_exif_metadata(exif).unwrap();
        encoder
            .encode(&pixels, 64, 32, ExtendedColorType::L8)
            .unwrap();
        file
    }

    #[test]
    fn a_jpeg_is_read() {
        let photo = read(&jpeg()).unwrap();
        assert_eq!((photo.width, photo.height), (64, 32));
        assert!(photo.brightness[5].abs_diff(40) < 4 && photo.brightness[60].abs_diff(200) < 4);
        assert_eq!(photo.lens, 425 << 16 | 26);
        let (same, small) = read_with_thumbnail(&jpeg(), 16).unwrap();
        assert_eq!(same, photo);
        assert_eq!((small.width, small.height, small.rgb.len()), (16, 8, 384));
    }

    #[test]
    fn colours_are_those_of_squares() {
        // Red and blue columns, then a gray one that is alone.
        let row = [255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255, 90, 90, 90];
        let found = colour(&row.repeat(3), 5);
        let squares = [[85, 255], [255, 107], [128, 128]];
        assert_eq!(found, squares.repeat(2));
    }

    #[test]
    fn errors_say_what_to_do() {
        let error = read(b"\0\0\0\x18ftypheic\0\0\0\0").unwrap_err().to_string();
        assert!(error.contains("save them as JPEG"), "{error}");
        assert!(matches!(read(b"solid"), Err(PhotoError::Unknown)));
        let whole = jpeg();
        for length in 0..whole.len().min(400) {
            let _ = read(&whole[..length]);
        }
        // Says that it has 65535 x 65535 pixels.
        let mut large = whole;
        let start = large
            .windows(2)
            .position(|pair| pair == [0xff, 0xc0])
            .unwrap();
        large[start + 5..start + 9].fill(0xff);
        assert!(matches!(read(&large), Err(PhotoError::TooLarge { .. })));
    }
}
