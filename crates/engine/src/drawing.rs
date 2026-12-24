//! Simple pictures, for clients that cannot draw but can look.

use std::io::Cursor;

use image::{ImageError, ImageFormat, Rgb, RgbImage};
use slicerin_kernel::{Bounds2, Frame, Point2, Point3, Rotation3, Vec2, Vec3};

/// The colour behind everything.
const BACKGROUND: [u8; 3] = [24, 26, 32];

/// The part of the picture that stays free at each side.
const MARGIN: f64 = 0.04;

/// A picture of flat shapes, where what is nearer hides what is behind.
pub struct Canvas {
    image: RgbImage,
    /// How near the visible point of each pixel is.
    depths: Vec<f64>,
    /// The point of the drawing at the top left, and how many pixels a millimetre has.
    corner: Point2,
    scale: f64,
}

impl Canvas {
    /// A picture that shows some part of a plane, as large as fits in a square.
    pub fn new(shown: Bounds2, pixels: u32) -> Self {
        let size = shown.size();
        let longest = size.x.max(size.y).max(1e-3) * (1.0 + 2.0 * MARGIN);
        let scale = f64::from(pixels) / longest;
        let length = |size: f64| {
            let pixels = (size + 2.0 * MARGIN * longest / (1.0 + 2.0 * MARGIN)) * scale;
            (pixels.round() as u32).max(1)
        };
        let (width, height) = (length(size.x), length(size.y));
        let half = Vec2::new(f64::from(width), -f64::from(height)) / (2.0 * scale);
        Self {
            image: RgbImage::from_pixel(width, height, Rgb(BACKGROUND)),
            depths: vec![f64::NEG_INFINITY; width as usize * height as usize],
            corner: shown.center() - half,
            scale,
        }
    }

    /// Where a point is, in pixels from the top left.
    fn pixel(&self, point: Point2) -> Point2 {
        let offset = (point - self.corner) * self.scale;
        Point2::new(offset.x, -offset.y)
    }

    /// Colours the pixels in a box, given in pixels, for which `depth` returns how near they
    /// are.
    fn fill(&mut self, area: Bounds2, color: [u8; 3], depth: impl Fn(Point2) -> Option<f64>) {
        let (width, height) = self.image.dimensions();
        let range = |from: f64, to: f64, count: u32| {
            let last = to.ceil().clamp(0.0, f64::from(count)) as u32;
            (from.floor().clamp(0.0, f64::from(count)) as u32)..last
        };
        for y in range(area.min().y, area.max().y, height) {
            for x in range(area.min().x, area.max().x, width) {
                let center = Point2::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let nearest = &mut self.depths[(y * width + x) as usize];
                if let Some(depth) = depth(center).filter(|depth| *depth >= *nearest) {
                    *nearest = depth;
                    self.image.put_pixel(x, y, Rgb(color));
                }
            }
        }
    }

    /// Draws a triangle. The third coordinate of its corners says how near they are.
    ///
    /// # References
    ///
    /// - [Rasterisation with barycentric coordinates](https://en.wikipedia.org/wiki/Barycentric_coordinate_system)
    /// - [Z-buffering](https://en.wikipedia.org/wiki/Z-buffering)
    pub fn triangle(&mut self, corners: [Point3; 3], color: [u8; 3]) {
        let [a, b, c] = corners.map(|corner| self.pixel(Point2::new(corner.x, corner.y)));
        let area = (b - a).cross(c - a);
        let Some(bounds) = Bounds2::from_points([a, b, c]).filter(|_| area != 0.0) else {
            return;
        };
        self.fill(bounds, color, |point| {
            let shares = [
                (c - b).cross(point - b) / area,
                (a - c).cross(point - c) / area,
                (b - a).cross(point - a) / area,
            ];
            let is_inside = shares.iter().all(|share| *share >= 0.0);
            let depths = corners.iter().zip(shares);
            is_inside.then(|| depths.map(|(corner, share)| corner.z * share).sum())
        });
    }

    /// Draws a line with round ends. The width is in millimetres, but it is always visible.
    pub fn line(&mut self, from: Point2, to: Point2, width: f64, depth: f64, color: [u8; 3]) {
        let (a, b) = (self.pixel(from), self.pixel(to));
        let radius = (width * self.scale / 2.0).max(0.6);
        let ends = Bounds2::from_points([a, b]).and_then(|bounds| bounds.expanded(radius));
        let Some(bounds) = ends else { return };
        let along = b - a;
        let length = along.norm_squared();
        self.fill(bounds, color, |point| {
            let t = if length > 0.0 {
                ((point - a).dot(along) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (point.distance(a + along * t) <= radius).then_some(depth)
        });
    }

    /// The picture as a PNG file, with its width and height.
    ///
    /// # References
    ///
    /// - [PNG](https://en.wikipedia.org/wiki/PNG)
    pub fn png(&self) -> Result<(Vec<u8>, [u32; 2]), ImageError> {
        let mut file = Cursor::new(Vec::new());
        self.image.write_to(&mut file, ImageFormat::Png)?;
        Ok((file.into_inner(), [self.image.width(), self.image.height()]))
    }
}

/// How a camera far away sees the world: X to the right, Y up, Z towards the camera.
///
/// # References
///
/// - [Orthographic projection](https://en.wikipedia.org/wiki/Orthographic_projection)
pub fn camera(towards: Vec3) -> Option<Frame> {
    let back = towards.normalized()?;
    // From straight above, the back of the bed is at the top of the picture.
    let right = Vec3::Z.cross(back).normalized().unwrap_or(Vec3::X);
    let mut frame = Frame::from_normal(Point3::ORIGIN, back)?;
    let across = frame.x_axis();
    let angle = libm::atan2(across.cross(right).dot(back), across.dot(right));
    frame.rotation = Rotation3::from_axis_angle(back, angle)? * frame.rotation;
    Some(frame)
}

/// A colour that is darker where the light falls at an angle.
///
/// # References
///
/// - [Lambertian reflectance](https://en.wikipedia.org/wiki/Lambertian_reflectance)
pub fn shaded(color: [u8; 3], normal: Vec3, light: Vec3) -> [u8; 3] {
    let share = 0.35 + 0.65 * normal.dot(light).max(0.0);
    color.map(|part| (f64::from(part) * share) as u8)
}
