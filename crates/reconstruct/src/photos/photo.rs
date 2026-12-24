//! Photos as they come from a camera.

use super::picture::Picture;

/// A photo: one byte of brightness for each pixel, because many of them are kept at the same time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Photo {
    width: usize,
    height: usize,
    brightness: Vec<u8>,
    lens: u32,
}

impl Photo {
    /// Longest side that is kept. More pixels show more noise than details.
    const LONGEST: usize = 2600;

    /// A photo from its brightness, row by row from the top. `lens` is a number that is the same
    /// for photos of the same lens and zoom. `None` if the number of values is not that of the
    /// pixels. Very large photos are made smaller.
    pub fn new(width: usize, height: usize, brightness: Vec<u8>, lens: u32) -> Option<Self> {
        let is_complete = width.checked_mul(height) == Some(brightness.len());
        if !is_complete || brightness.is_empty() {
            return None;
        }
        let mut photo = Self {
            width,
            height,
            brightness,
            lens,
        };
        while photo.width.max(photo.height) > Self::LONGEST {
            photo = photo.halved();
        }
        Some(photo)
    }

    /// Number of columns.
    pub fn width(&self) -> usize {
        self.width
    }

    /// Number of rows.
    pub fn height(&self) -> usize {
        self.height
    }

    /// The number of its lens.
    pub fn lens(&self) -> u32 {
        self.lens
    }

    pub(crate) fn picture(&self) -> Picture {
        let row = |y: usize| &self.brightness[y * self.width..][..self.width];
        Picture::from_fn(self.width, self.height, |x, y| f32::from(row(y)[x]))
    }

    /// Each pixel is the mean of four. A last row or column without a partner is left out.
    fn halved(&self) -> Self {
        let (width, height) = ((self.width / 2).max(1), (self.height / 2).max(1));
        let at = |x: usize, y: usize| {
            let (x, y) = (x.min(self.width - 1), y.min(self.height - 1));
            u16::from(self.brightness[y * self.width + x])
        };
        let mut brightness = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let (x, y) = (2 * x, 2 * y);
                let sum = at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1);
                brightness.push(((sum + 2) / 4) as u8);
            }
        }
        Self {
            width,
            height,
            brightness,
            lens: self.lens,
        }
    }

    /// Turns it to the right by a quarter.
    pub(crate) fn turn(&mut self) {
        let (width, height) = (self.height, self.width);
        let mut brightness = Vec::with_capacity(self.brightness.len());
        for y in 0..height {
            for x in 0..width {
                brightness.push(self.brightness[(self.height - 1 - x) * self.width + y]);
            }
        }
        (self.width, self.height, self.brightness) = (width, height, brightness);
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn photos_are_turned_and_made_smaller() {
        let mut photo = Photo::new(2, 3, vec![1, 2, 3, 4, 5, 6], 7).unwrap();
        photo.turn();
        assert_eq!(photo, Photo::new(3, 2, vec![5, 3, 1, 6, 4, 2], 7).unwrap());
        assert_eq!(photo.halved().brightness, [5]);
        assert_eq!(Photo::new(4000, 1, vec![9; 4000], 0).unwrap().width(), 2000);
        assert_eq!(Photo::new(2, 2, vec![0; 3], 0), None);
    }
}
