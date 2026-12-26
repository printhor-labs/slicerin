//! Photos as they come from a camera.

use super::picture::Picture;

/// A photo: one byte of brightness for each pixel, because many of them are kept at the same time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Photo {
    width: usize,
    height: usize,
    brightness: Vec<u8>,
    /// Blue and red compared with the brightness, for each square of four pixels, or nothing for a
    /// gray photo.
    colour: Vec<[u8; 2]>,
    lens: u32,
}

/// The colour of something gray.
pub const GRAY: [u8; 2] = [128; 2];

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
            colour: Vec::new(),
            lens,
        };
        while photo.width.max(photo.height) > Self::LONGEST {
            photo = photo.halved();
        }
        Some(photo)
    }

    /// The same photo with colours: Cb and Cr of each square of four pixels, row by row from the top.
    /// A last row or column without a partner has squares of its own. `None` if `width` and `height`,
    /// those of the brightness that [`new`](Self::new) received, do not fit to the number of colours.
    pub fn with_colour(
        mut self,
        width: usize,
        height: usize,
        colour: Vec<[u8; 2]>,
    ) -> Option<Self> {
        let mut size = [width.div_ceil(2), height.div_ceil(2)];
        if size[0].checked_mul(size[1]) != Some(colour.len()) || colour.is_empty() {
            return None;
        }
        self.colour = colour;
        // As often as the brightness was halved.
        let wanted = [self.width.div_ceil(2), self.height.div_ceil(2)];
        while size[0] > wanted[0] {
            let smaller = [(size[0] / 2).max(1), (size[1] / 2).max(1)];
            // Its rows and columns may be one less than half of those that remain.
            let next = [smaller[0].max(wanted[0]), smaller[1].max(wanted[1])];
            self.colour = halved_colour(&self.colour, size, next);
            size = next;
        }
        (size == wanted).then_some(self)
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

    /// The brightness and the colour of each square of four pixels, with half the width and height.
    pub(crate) fn small(&self) -> (Picture, Vec<[u8; 2]>) {
        let picture = self.picture().halved();
        let count = picture.width() * picture.height();
        let mut colour = self.colour.clone();
        colour.resize(count, GRAY);
        (picture, colour)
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
            colour: Vec::new(),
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
        if !self.colour.is_empty() {
            let [columns, rows] = [self.width.div_ceil(2), self.height.div_ceil(2)];
            let old = std::mem::take(&mut self.colour);
            let places = (0..columns).flat_map(|y| (0..rows).map(move |x| (x, y)));
            let turned = places.map(|(x, y)| old[(rows - 1 - x) * columns + y]);
            self.colour = turned.collect();
        }
        (self.width, self.height, self.brightness) = (width, height, brightness);
    }
}

/// Colours of a picture with half the width and height, or one more.
pub fn halved_colour(colour: &[[u8; 2]], size: [usize; 2], next: [usize; 2]) -> Vec<[u8; 2]> {
    let at = |x: usize, y: usize| colour[y.min(size[1] - 1) * size[0] + x.min(size[0] - 1)];
    let places = (0..next[1]).flat_map(|y| (0..next[0]).map(move |x| (2 * x, 2 * y)));
    let means = places.map(|(x, y)| {
        let four = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
        [0, 1].map(|part| {
            let sum: u16 = four.iter().map(|colour| u16::from(colour[part])).sum();
            ((sum + 2) / 4) as u8
        })
    });
    means.collect()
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
        let colour = vec![[1, 9], [2, 8], [3, 7], [4, 6]];
        let photo = Photo::new(3, 4, vec![0; 12], 0).unwrap();
        let mut photo = photo.with_colour(3, 4, colour).unwrap();
        photo.turn();
        assert_eq!(photo.colour, [[3, 7], [1, 9], [4, 6], [2, 8]]);
        // Every size stays consistent when it gets smaller.
        for (width, height) in [(5201, 3), (5202, 7), (5203, 4001), (2601, 2)] {
            let photo = Photo::new(width, height, vec![9; width * height], 0).unwrap();
            let colour = vec![[7, 8]; width.div_ceil(2) * height.div_ceil(2)];
            let photo = photo.with_colour(width, height, colour).unwrap();
            let (small, colour) = photo.small();
            assert_eq!(small.width() * small.height(), photo.colour.len());
            assert!(colour.iter().all(|colour| *colour == [7, 8]));
        }
    }
}
