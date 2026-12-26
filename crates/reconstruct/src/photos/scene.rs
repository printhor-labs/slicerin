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

/// Where the light of the plain object comes from. It is low, so the shadow is long.
const LIGHT: Vec3 = Vec3::new(0.7, 0.5, 0.6);

/// A smooth, shiny surface without any texture, seen along a direction.
fn plain(point: Point3, way: Vec3) -> f64 {
    let far = 1e-3;
    let slope = |step: Vec3| distance(point + step * far) - distance(point - step * far);
    let normal = Vec3::new(slope(Vec3::X), slope(Vec3::Y), slope(Vec3::Z));
    let normal = normal.normalized().unwrap_or(Vec3::Z);
    let light = LIGHT.normalized().unwrap();
    let mirrored = way - normal * (2.0 * way.dot(normal));
    let shine = libm::pow(mirrored.dot(light).max(0.0), 30.0);
    55.0 + 75.0 * normal.dot(light).max(0.0) + 110.0 * shine
}

/// How much light a place of the sheet gets beside the plain object: less far from the window and in
/// the shadow.
fn light(place: Point2) -> f64 {
    let way = LIGHT.normalized().unwrap();
    let from = Point3::new(place.x, place.y, 0.01);
    let mut along = 0.0;
    let mut nearest = f64::INFINITY;
    // Most ways to the light do not come close to the object.
    let is_near = way.cross(Point3::new(0.0, 0.0, 20.0) - from).norm() < 36.0;
    while is_near && along < 120.0 {
        let step = distance(from + way * along);
        nearest = nearest.min(step);
        if step < 1e-3 {
            break;
        }
        along += step;
    }
    let shadow = 0.45 + 0.55 * (nearest / 2.0).clamp(0.0, 1.0);
    shadow * (0.75 + 0.002 * place.x).clamp(0.5, 1.0)
}

/// What a camera sees along a direction: the first hit of the object with its `cover`, or `floor` at
/// height zero. Also whether it is the object.
fn look(
    from: Point3,
    way: Vec3,
    cover: &dyn Fn(Point3, Vec3) -> f64,
    floor: &dyn Fn(Point2) -> f64,
) -> (f64, bool) {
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
        return (cover(point, way), true);
    }
    if ground < 2000.0 {
        let point = from + way * ground;
        (floor(Point2::new(point.x, point.y)), false)
    } else {
        (128.0, false)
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
    size: [usize; 2],
    lens: Lens,
    pose: Pose,
    floor: &dyn Fn(Point2) -> f64,
) -> View {
    let (photo, _) = taken(size, lens, pose, &|point, _| brightness(point), floor);
    View { photo, lens, pose }
}

/// The same object of shiny orange plastic, in the light of a window from one side.
pub fn plain_photo(lens: Lens, pose: Pose, floor: &dyn Fn(Point2) -> f64) -> View {
    let floor = |place: Point2| floor(place) * light(place);
    let (photo, is_object) = taken([640, 480], lens, pose, &plain, &floor);
    let colours = is_object.iter().map(|is_object| match is_object {
        true => [80, 170],
        false => [128, 128],
    });
    let photo = photo.with_colour(640, 480, colours.collect()).unwrap();
    View { photo, lens, pose }
}

/// A photo, and which squares of four pixels show the object.
fn taken(
    [width, height]: [usize; 2],
    lens: Lens,
    pose: Pose,
    cover: &dyn Fn(Point3, Vec3) -> f64,
    floor: &dyn Fn(Point2) -> f64,
) -> (Photo, Vec<bool>) {
    let mut is_object = vec![false; width.div_ceil(2) * height.div_ceil(2)];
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
            let way = back * Vec3::new(flat.x, flat.y, 1.0);
            let (seen, is_hit) = look(pose.position, way, cover, floor);
            sum += seen / 4.0;
            is_object[y / 2 * width.div_ceil(2) + x / 2] |= is_hit;
        }
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (sum + f64::from(noise >> 24) / 64.0 - 2.0)
            .clamp(0.0, 255.0)
            .round() as u8
    };
    let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
    let brightness = pixels.map(|(x, y)| pixel(x, y)).collect();
    let photo = Photo::new(width, height, brightness, 0).unwrap();
    (photo, is_object)
}
