//! Pictures with one value of brightness for each pixel.

use slicerin_kernel::Point2;

/// Brightness, row by row from the top, from 0 to 255.
///
/// The middle of the first pixel is the origin of its coordinates, X goes to the right and Y down.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Picture {
    width: usize,
    height: usize,
    values: Vec<f32>,
}

impl Picture {
    /// A picture whose pixels are calculated from their column and row.
    pub fn from_fn(
        width: usize,
        height: usize,
        mut value: impl FnMut(usize, usize) -> f32,
    ) -> Self {
        let mut values = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                values.push(value(x, y));
            }
        }
        Self {
            width,
            height,
            values,
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn row(&self, y: usize) -> &[f32] {
        &self.values[y * self.width..][..self.width]
    }

    /// The value of a pixel. Outside of the picture, it is that of the nearest pixel.
    pub fn near(&self, x: isize, y: isize) -> f32 {
        let x = x.clamp(0, self.width as isize - 1) as usize;
        let y = y.clamp(0, self.height as isize - 1) as usize;
        self.values[y * self.width + x]
    }

    /// The value between the four pixels around a point, or `None` outside of the picture.
    ///
    /// # References
    ///
    /// - [Bilinear interpolation](https://en.wikipedia.org/wiki/Bilinear_interpolation)
    pub fn at(&self, point: Point2) -> Option<f32> {
        let (left, top) = (point.x.floor(), point.y.floor());
        let is_inside = left >= 0.0
            && top >= 0.0
            && left + 1.0 < self.width as f64
            && top + 1.0 < self.height as f64;
        if !is_inside {
            return None;
        }
        let (x, y) = ((point.x - left) as f32, (point.y - top) as f32);
        let first = top as usize * self.width + left as usize;
        let [a, b] = [self.values[first], self.values[first + 1]];
        let [c, d] = [
            self.values[first + self.width],
            self.values[first + self.width + 1],
        ];
        let above = a + (b - a) * x;
        let below = c + (d - c) * x;
        Some(above + (below - above) * y)
    }

    /// Mixes each pixel with those around it, up to about `far` pixels away.
    ///
    /// Repeating a small binomial filter gives almost a normal distribution, whose variance is the sum of
    /// all.
    ///
    /// # References
    ///
    /// - [Gaussian blur](https://en.wikipedia.org/wiki/Gaussian_blur)
    /// - [Binomial distribution: normal approximation](https://en.wikipedia.org/wiki/Binomial_distribution#Normal_approximation)
    pub fn blurred(&self, far: f64) -> Self {
        // The variance of the weights 1, 4, 6, 4 and 1 is one.
        let times = (far * far).round() as usize;
        let mut picture = self.clone();
        for _ in 0..times {
            for [dx, dy] in [[1, 0], [0, 1]] {
                picture = Self::from_fn(self.width, self.height, |x, y| {
                    let (x, y) = (x as isize, y as isize);
                    let at = |far: isize| picture.near(x + far * dx, y + far * dy);
                    (at(-2) + at(2) + 4.0 * (at(-1) + at(1)) + 6.0 * at(0)) / 16.0
                });
            }
        }
        picture
    }

    /// Half as wide and high. Each pixel is the mean of four.
    pub fn halved(&self) -> Self {
        let (width, height) = (self.width.div_ceil(2), self.height.div_ceil(2));
        Self::from_fn(width, height, |x, y| {
            let (x, y) = (2 * x as isize, 2 * y as isize);
            let sum = self.near(x, y)
                + self.near(x + 1, y)
                + self.near(x, y + 1)
                + self.near(x + 1, y + 1);
            sum / 4.0
        })
    }
}
