//! Finds the marks of the sheet in a photo.

use slicerin_kernel::{Point2, Vec2};

use super::homography::Homography;
use super::picture::Picture;
use super::sheet::{CELLS, INNER, read};
use crate::samples::Groups;

/// A mark in a photo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    pub number: usize,
    /// Its corners in pixels, in the order of [`corners`](super::sheet::corners).
    pub corners: [Point2; 4],
}

/// Finds all marks: dark areas with four corners whose cells are a known code.
///
/// # References
///
/// - S. Garrido-Jurado et al. (2014), *Automatic generation and detection of highly reliable
///   fiducial markers under occlusion*,
///   [doi:10.1016/j.patcog.2014.01.005](https://doi.org/10.1016/j.patcog.2014.01.005)
pub fn marks(picture: &Picture) -> Vec<Mark> {
    let mut found: Vec<Mark> = Vec::new();
    // Large marks need large windows, and small ones small windows.
    for part in [60, 20] {
        let dark = darker(
            picture,
            (picture.width().max(picture.height()) / part).max(5),
        );
        for outline in outlines(picture, &dark) {
            let Some(corners) = quadrilateral(&outline) else {
                continue;
            };
            let Some(mark) = decoded(picture, corners) else {
                continue;
            };
            if found.iter().all(|other| other.number != mark.number) {
                found.push(mark);
            }
        }
    }
    found.sort_by_key(|mark| mark.number);
    found
}

/// Whether each pixel is darker than the mean of the square around it.
///
/// # References
///
/// - [Summed-area table](https://en.wikipedia.org/wiki/Summed-area_table)
/// - [Thresholding (image processing)](https://en.wikipedia.org/wiki/Thresholding_(image_processing))
fn darker(picture: &Picture, reach: usize) -> Vec<bool> {
    /// By how much, out of 255.
    const LEAST: f64 = 8.0;
    let (width, height) = (picture.width(), picture.height());
    let mut sums = vec![0.0_f64; (width + 1) * (height + 1)];
    for y in 0..height {
        let mut row = 0.0;
        for (x, value) in picture.row(y).iter().enumerate() {
            row += f64::from(*value);
            sums[(y + 1) * (width + 1) + x + 1] = sums[y * (width + 1) + x + 1] + row;
        }
    }
    let mut dark = Vec::with_capacity(width * height);
    for y in 0..height {
        let (top, bottom) = (y.saturating_sub(reach), (y + reach + 1).min(height));
        for (x, value) in picture.row(y).iter().enumerate() {
            let (left, right) = (x.saturating_sub(reach), (x + reach + 1).min(width));
            let sum = |x: usize, y: usize| sums[y * (width + 1) + x];
            let total = sum(right, bottom) - sum(left, bottom) - sum(right, top) + sum(left, top);
            let mean = total / ((right - left) * (bottom - top)) as f64;
            dark.push(f64::from(*value) < mean - LEAST);
        }
    }
    dark
}

/// For each connected dark area, the first and last pixel in each of its rows. That is enough for
/// its convex hull. Areas that are too small or reach the edge of the photo are left out.
fn outlines(picture: &Picture, dark: &[bool]) -> Vec<Vec<Point2>> {
    const SMALLEST: usize = 40;
    let (width, height) = (picture.width(), picture.height());
    let mut groups = Groups::new(dark.len());
    for y in 0..height {
        for x in 0..width {
            let here = y * width + x;
            if dark[here] {
                if x > 0 && dark[here - 1] {
                    groups.join(here, here - 1);
                }
                if y > 0 && dark[here - width] {
                    groups.join(here, here - width);
                }
            }
        }
    }
    let mut numbers = vec![usize::MAX; dark.len()];
    // The number of pixels, whether it is complete, the last row and the ends of each row.
    let mut areas: Vec<(usize, bool, usize, Vec<Point2>)> = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let here = y * width + x;
            if !dark[here] {
                continue;
            }
            let root = groups.find(here);
            if numbers[root] == usize::MAX {
                numbers[root] = areas.len();
                areas.push((0, true, usize::MAX, Vec::new()));
            }
            let (count, is_complete, last, ends) = &mut areas[numbers[root]];
            *count += 1;
            *is_complete &= x > 0 && y > 0 && x + 1 < width && y + 1 < height;
            let place = Point2::new(x as f64, y as f64);
            if *last == y {
                if let Some(end) = ends.last_mut() {
                    *end = place;
                }
            } else {
                *last = y;
                ends.extend([place, place]);
            }
        }
    }
    let areas = areas
        .into_iter()
        .filter(|(count, is_complete, _, _)| *count >= SMALLEST && *is_complete);
    areas.map(|(_, _, _, ends)| ends).collect()
}

/// The corners of the convex hull, if it has four. Seen on the photo, they run clockwise.
fn quadrilateral(points: &[Point2]) -> Option<[Point2; 4]> {
    /// The smallest side, in pixels.
    const SHORTEST: f64 = 8.0;
    let hull = hull(points);
    let far = |from: Point2| {
        hull.iter()
            .copied()
            .max_by(|a, b| from.distance(*a).total_cmp(&from.distance(*b)))
    };
    // The ends of the longest diagonal, and then the farthest point on each side of it.
    let first = far(Point2::mean(hull.iter().copied())?)?;
    let third = far(first)?;
    let way = third - first;
    let side = |sign: f64| {
        let height = move |point: &Point2| sign * way.cross(*point - first);
        let point = hull
            .iter()
            .copied()
            .max_by(|a, b| height(a).total_cmp(&height(b)))?;
        (height(&point) > 0.0).then_some(point)
    };
    let corners = [first, side(-1.0)?, third, side(1.0)?];
    let sides = (0..4).map(|i| corners[i].distance(corners[(i + 1) % 4]));
    if sides.fold(f64::INFINITY, f64::min) < SHORTEST {
        return None;
    }
    // Other shapes have a hull that is larger than that of the four points.
    let (own, all) = (area(&corners), area(&hull));
    (own > 0.85 * all).then_some(corners)
}

fn area(points: &[Point2]) -> f64 {
    let next = points.iter().cycle().skip(1);
    let sum: f64 = points
        .iter()
        .zip(next)
        .map(|(a, b)| (*a - Point2::ORIGIN).cross(*b - Point2::ORIGIN))
        .sum();
    (sum / 2.0).abs()
}

/// # References
///
/// - [Convex hull algorithms](https://en.wikipedia.org/wiki/Convex_hull_algorithms)
fn hull(points: &[Point2]) -> Vec<Point2> {
    let mut points = points.to_vec();
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    let chain = |points: &mut dyn Iterator<Item = Point2>| {
        let mut chain: Vec<Point2> = Vec::new();
        for point in points {
            while let [.., a, b] = chain[..]
                && (b - a).cross(point - b) <= 0.0
            {
                chain.pop();
            }
            chain.push(point);
        }
        chain.pop();
        chain
    };
    let mut hull = chain(&mut points.iter().copied());
    hull.extend(chain(&mut points.iter().rev().copied()));
    hull
}

/// Reads the cells between four corners.
fn decoded(picture: &Picture, corners: [Point2; 4]) -> Option<Mark> {
    /// The smallest difference between black and white, out of 255.
    const CONTRAST: f32 = 25.0;
    let square = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(x, y)| Point2::new(x, y));
    let exact = refined(picture, corners)?;
    let map = Homography::new(square.into_iter().zip(exact))?;
    let mut values = [[0.0; CELLS]; CELLS];
    for (row, values) in values.iter_mut().enumerate() {
        for (column, value) in values.iter_mut().enumerate() {
            let place = Vec2::new(column as f64 + 0.5, row as f64 + 0.5) / CELLS as f64;
            *value = picture.at(map.apply(Point2::ORIGIN + place)?)?;
        }
    }
    let all = || values.iter().flatten().copied();
    let (dark, light) = (
        all().fold(f32::INFINITY, f32::min),
        all().fold(0.0, f32::max),
    );
    if light - dark < CONTRAST {
        return None;
    }
    let is_white = |value: f32| value > f32::midpoint(dark, light);
    let mut cells = 0;
    for (row, values) in values.iter().enumerate() {
        for (column, value) in values.iter().enumerate() {
            let inside = |index: usize| (1..=INNER).contains(&index);
            if inside(row) && inside(column) {
                cells |= u32::from(is_white(*value)) << ((row - 1) * INNER + column - 1);
            } else if is_white(*value) {
                return None;
            }
        }
    }
    let (number, turns) = read(cells)?;
    let mut corners = exact;
    corners.rotate_right(turns);
    Some(Mark { number, corners })
}

/// The corners with an accuracy of a part of a pixel: where lines through the edges cross.
///
/// Each edge is found at several places, where the brightness is halfway between both sides.
fn refined(picture: &Picture, corners: [Point2; 4]) -> Option<[Point2; 4]> {
    const PLACES: usize = 16;
    let middle = Point2::mean(corners)?;
    let mut lines = [(Point2::ORIGIN, Vec2::X); 4];
    for (i, line) in lines.iter_mut().enumerate() {
        let (from, to) = (corners[i], corners[(i + 1) % 4]);
        let mut across = (to - from).perpendicular().normalized()?;
        if across.dot(from - middle) < 0.0 {
            across = -across;
        }
        // Less than half a cell to each side.
        let reach = (from.distance(to) / CELLS as f64 * 0.45).clamp(1.5, 6.0);
        let mut edge = Vec::with_capacity(PLACES);
        for place in 0..PLACES {
            let place = from.lerp(to, 0.12 + 0.76 * place as f64 / (PLACES - 1) as f64);
            edge.extend(crossing(picture, place, across, reach));
        }
        if edge.len() < PLACES / 2 {
            return None;
        }
        *line = fitted(&mut edge)?;
    }
    let mut result = corners;
    for (i, corner) in result.iter_mut().enumerate() {
        let ((a, along), (b, other)) = (lines[(i + 3) % 4], lines[i]);
        let turn = along.cross(other);
        if turn.abs() < 0.05 {
            return None;
        }
        let exact = a + along * ((b - a).cross(other) / turn);
        if exact.distance(*corner) > 6.0 {
            return None;
        }
        *corner = exact;
    }
    Some(result)
}

/// Where the brightness becomes that between the dark inside and the light outside.
fn crossing(picture: &Picture, place: Point2, outwards: Vec2, reach: f64) -> Option<Point2> {
    const STEP: f64 = 0.25;
    let steps = (reach / STEP) as i32;
    let value = |step: i32| picture.at(place + outwards * (f64::from(step) * STEP));
    let (inside, outside) = (value(-steps)?, value(steps)?);
    if outside - inside < 15.0 {
        return None;
    }
    let half = f32::midpoint(inside, outside);
    let mut before = inside;
    for step in 1 - steps..=steps {
        let here = value(step)?;
        if here >= half {
            let part = f64::from((half - before) / (here - before));
            return Some(place + outwards * ((f64::from(step - 1) + part) * STEP));
        }
        before = here;
    }
    None
}

/// The line that is closest to some points: a point of it and its direction. Those that are far
/// from a first line are left out.
///
/// # References
///
/// - [Total least squares](https://en.wikipedia.org/wiki/Total_least_squares)
fn fitted(points: &mut Vec<Point2>) -> Option<(Point2, Vec2)> {
    let fit = |points: &[Point2]| {
        let middle = Point2::mean(points.iter().copied())?;
        let mut spread = [[0.0; 2]; 2];
        for point in points {
            let d = *point - middle;
            spread[0][0] += d.x * d.x;
            spread[0][1] += d.x * d.y;
            spread[1][1] += d.y * d.y;
        }
        spread[1][0] = spread[0][1];
        let [_, (_, [x, y])] = crate::symmetric::eigen(spread);
        Some((middle, Vec2::new(x, y)))
    };
    let (middle, way) = fit(points)?;
    let distance = |point: &Point2| way.cross(*point - middle).abs();
    let usual = crate::samples::median(points.iter().map(distance).collect());
    points.retain(|point| distance(point) <= (3.0 * usual).max(0.2));
    fit(points)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::photos::{scene, sheet};

    #[test]
    fn marks_are_found_with_a_part_of_a_pixel() {
        for (around, up) in [(20.0, 35.0), (200.0, 60.0)] {
            let view = scene::photo(
                scene::lens(),
                scene::pose(around, up, 330.0),
                &sheet::brightness,
            );
            let marks = marks(&view.photo.picture());
            let mut errors = Vec::new();
            for mark in &marks {
                for (found, place) in mark.corners.iter().zip(sheet::corners(mark.number)) {
                    let place = slicerin_kernel::Point3::new(place.x, place.y, 0.0);
                    let real = view.lens.pixel(view.pose.seen(place)).unwrap();
                    errors.push(found.distance(real));
                }
            }
            errors.sort_by(f64::total_cmp);
            assert!(marks.len() > 20);
            assert!(errors[errors.len() / 2] < 0.1 && errors[errors.len() * 9 / 10] < 0.4);
        }
    }

    #[test]
    fn other_things_are_not_marks() {
        let view = scene::photo(scene::lens(), scene::pose(50.0, 40.0, 160.0), &|_| 200.0);
        assert_eq!(marks(&view.photo.picture()), []);
    }
}
