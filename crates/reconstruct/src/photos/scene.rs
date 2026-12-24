//! Calculated photos of an object whose surface is known, for tests.

use slicerin_kernel::{Bounds3, Point2, Point3, Rotation3, Vec2, Vec3};

use super::camera::{Lens, Pose};
use super::pair::View;
use super::photo::Photo;

/// A block with a ball on it.
pub const BLOCK: [f64; 3] = [22.0, 15.0, 20.0];
pub const BALL: (Point3, f64) = (Point3::new(4.0, 0.0, 28.0), 12.0);

/// The distance from the surface, negative inside.
pub fn distance(point: Point3) -> f64 {
    let ball = point.distance(BALL.0) - BALL.1;
    let half = Vec3::new(BLOCK[0], BLOCK[1], BLOCK[2] / 2.0);
    let outside = (point - Point3::new(0.0, 0.0, half.z)).abs() - half;
    let block = outside.max(Vec3::ZERO).norm() + outside.x.max(outside.y).max(outside.z).min(0.0);
    ball.min(block)
}

pub fn bounds() -> Bounds3 {
    let [x, y, _] = BLOCK;
    Bounds3::from_points([Point3::new(-x, -y, 0.0), Point3::new(x, y, 40.0)]).unwrap()
}

fn random(x: i64, y: i64, z: i64) -> f64 {
    let mut mixed = (x.wrapping_mul(73_856_093)
        ^ y.wrapping_mul(19_349_663)
        ^ z.wrapping_mul(83_492_791)) as u32;
    mixed = (mixed ^ mixed >> 15).wrapping_mul(0x2c1b_3c6d);
    mixed = (mixed ^ mixed >> 12).wrapping_mul(0x297a_2d39);
    f64::from((mixed ^ mixed >> 15) >> 16) / 65_536.0
}

/// Smooth spots of about `size` mm.
fn spots(point: Point3, size: f64) -> f64 {
    let p = [point.x, point.y, point.z].map(|value| value / size + 100.0);
    let first = p.map(|value| value.floor() as i64);
    let part: [f64; 3] = std::array::from_fn(|i| {
        let t = p[i] - p[i].floor();
        t * t * (3.0 - 2.0 * t)
    });
    let mut sum = 0.0;
    for corner in 0..8_i64 {
        let far = [corner & 1, corner >> 1 & 1, corner >> 2];
        let weight: f64 = (0..3)
            .map(|i| if far[i] == 1 { part[i] } else { 1.0 - part[i] })
            .product();
        sum += weight * random(first[0] + far[0], first[1] + far[1], first[2] + far[2]);
    }
    sum
}

fn brightness(point: Point3) -> f64 {
    40.0 + 90.0 * spots(point, 3.0) + 80.0 * spots(point, 0.8)
}

/// Goes along the way in steps as long as the distance from the surface.
fn hit(from: Point3, way: Vec3, end: f64) -> Option<Point3> {
    let mut along = from.distance(Point3::new(0.0, 0.0, 20.0)) - 36.0;
    while along < end.min(2000.0) {
        let point = from + way * along;
        let step = distance(point);
        if step < 1e-4 {
            return Some(point);
        }
        along += step;
    }
    None
}

/// What a camera sees along a direction: the first hit of the object, or `floor` at height zero.
fn look(from: Point3, way: Vec3, floor: &dyn Fn(Point2) -> f64) -> f64 {
    let way = way.normalized().unwrap();
    let ground = if way.z < 0.0 {
        -from.z / way.z
    } else {
        f64::INFINITY
    };
    // Most ways do not come close to the object.
    let middle = Point3::new(0.0, 0.0, 20.0) - from;
    if way.cross(middle).norm() < 36.0
        && let Some(point) = hit(from, way, ground)
    {
        return brightness(point);
    }
    if ground < 2000.0 {
        let point = from + way * ground;
        floor(Point2::new(point.x, point.y))
    } else {
        128.0
    }
}

/// The lens of the photos. They have 640 x 480 pixels.
pub fn lens() -> Lens {
    Lens {
        focal: Vec2::new(1100.0, 1100.0),
        center: Point2::new(322.0, 236.0),
        bend: [0.05, -0.1],
    }
}

/// A camera that looks at the middle of the object. Angles in degrees.
pub fn pose(around: f64, up: f64, far: f64) -> Pose {
    let (around, up) = (around.to_radians(), up.to_radians());
    let way = Vec3::new(
        libm::cos(around) * libm::cos(up),
        libm::sin(around) * libm::cos(up),
        libm::sin(up),
    );
    let target = Point3::new(0.0, 0.0, 15.0);
    let front = -way;
    let right = front.cross(Vec3::Z).normalized().unwrap();
    let rotation = Rotation3::from_axes([right, front.cross(right), front])
        .unwrap()
        .inverse();
    Pose {
        position: target + way * far,
        rotation,
    }
}

pub fn photo(lens: Lens, pose: Pose, floor: &dyn Fn(Point2) -> f64) -> View {
    photo_of_size([640, 480], lens, pose, floor)
}

pub fn photo_of_size(
    [width, height]: [usize; 2],
    lens: Lens,
    pose: Pose,
    floor: &dyn Fn(Point2) -> f64,
) -> View {
    let back = pose.rotation.inverse();
    let mut noise = 1_u32;
    let mut pixel = |x: usize, y: usize| {
        let mut sum = 0.0;
        for corner in 0..4 {
            let [dx, dy] = [corner & 1, corner >> 1].map(|half| f64::from(half) / 2.0 - 0.25);
            let pixel = Vec2::new(x as f64 + dx, y as f64 + dy) - (lens.center - Point2::ORIGIN);
            let bent = Vec2::new(pixel.x / lens.focal.x, pixel.y / lens.focal.y);
            // The bend is small, so repeating converges fast.
            let mut flat = bent;
            for _ in 0..8 {
                let square = flat.norm_squared();
                flat = bent / (1.0 + square * (lens.bend[0] + square * lens.bend[1]));
            }
            sum += look(pose.position, back * Vec3::new(flat.x, flat.y, 1.0), floor) / 4.0;
        }
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (sum + f64::from(noise >> 24) / 64.0 - 2.0)
            .clamp(0.0, 255.0)
            .round() as u8
    };
    let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
    let brightness = pixels.map(|(x, y)| pixel(x, y)).collect();
    let photo = Photo::new(width, height, brightness, 0).unwrap();
    View { photo, lens, pose }
}
