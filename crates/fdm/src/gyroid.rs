//! Curves of a gyroid, for the infill.

use std::f64::consts::{PI, TAU};

use slicerin_kernel::{Bounds2, Curve2, Line, Path2, Point2};

/// Average length of the curves of a horizontal section, per unit of area, of a gyroid with a
/// period of one. It was calculated with marching squares on 32 sections; each one is within
/// 10 % of it.
const LENGTH: f64 = 2.451;

/// Chords in each period of a curve. They are within 0.5 % of the period from it.
const CHORDS: i64 = 24;

/// The curves of a gyroid at a height `z`, in a rectangle and a little beyond it. With beads
/// whose centres would be `spacing` mm apart without gaps, they fill `density` of the area on
/// average.
///
/// The gyroid is approximated by `sin x cos y + sin y cos z + sin z cos x = 0`. For a fixed
/// `z`, one of the other coordinates follows from the other one: the equation has the form
/// `r sin(u + φ) = c`, with two solutions in each period. Which coordinate is `u` depends on
/// `z`, so that there are always solutions and the curves go from side to side.
///
/// Its curves change their direction with the height, so each layer rests on the one below
/// and the part is about equally strong in all directions.
///
/// # References
///
/// - [Gyroid](https://en.wikipedia.org/wiki/Gyroid)
/// - [Triply periodic minimal surface](https://en.wikipedia.org/wiki/Triply_periodic_minimal_surface)
pub fn curves(area: Bounds2, z: f64, spacing: f64, density: f64) -> Vec<Path2> {
    let period = LENGTH * spacing / density;
    let scale = period / TAU;
    let (sin_z, cos_z) = (libm::sin(z / scale), libm::cos(z / scale));
    // Along X, `y` is a function of `x`; otherwise the curves go along Y.
    let is_along_x = cos_z.abs() >= sin_z.abs();
    let solve = |v: f64, branch: i64| {
        // `a sin u + b cos u = c`, where `a` or `b` has always the same sign. If that is `a`,
        // it is made positive, so that the phase never jumps.
        let (a, b, c) = if is_along_x {
            let sign = cos_z.signum();
            (
                sign * cos_z,
                sign * libm::sin(v),
                -sign * sin_z * libm::cos(v),
            )
        } else {
            (libm::cos(v), sin_z, -libm::sin(v) * cos_z)
        };
        let phase = libm::atan2(b, a);
        let height = (c / (a * a + b * b).sqrt()).clamp(-1.0, 1.0);
        let angle = libm::asin(height);
        let turn = branch.div_euclid(2) as f64 * TAU;
        turn - phase
            + if branch.rem_euclid(2) == 0 {
                angle
            } else {
                PI - angle
            }
    };
    let (min, max) = (area.min(), area.max());
    let (across, along) = if is_along_x {
        ([min.y, max.y], [min.x, max.x])
    } else {
        ([min.x, max.x], [min.y, max.y])
    };
    let step = TAU / CHORDS as f64;
    let [first, last] = along.map(|side| side / scale / step);
    let (first, last) = (first.floor() as i64 - 1, last.ceil() as i64 + 1);
    // Two branches in each period, and the phase moves them by up to one period and a half.
    let [low, high] = across.map(|side| side / period);
    let branches = 2 * (low.floor() as i64 - 2)..2 * (high.ceil() as i64 + 2);
    let curves = branches.filter_map(|branch| {
        let point = |index: i64| {
            let v = index as f64 * step;
            let (along, across) = (v * scale, solve(v, branch) * scale);
            if is_along_x {
                Point2::new(along, across)
            } else {
                Point2::new(across, along)
            }
        };
        let points: Vec<_> = (first..=last).map(point).collect();
        let lines = points.windows(2).map(|pair| Line::new(pair[0], pair[1]));
        let lines: Vec<Curve2> = lines.map(Curve2::from).collect();
        Path2::new(lines, 0.0).ok()
    });
    curves.collect()
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use slicerin_kernel::Curve as _;

    use super::*;

    #[test]
    fn the_curves_are_on_the_surface() {
        let corners = [Point2::new(3.0, -4.0), Point2::new(40.0, 30.0)];
        let area = Bounds2::from_points(corners).unwrap();
        let (spacing, density) = (0.4, 0.2);
        let scale = LENGTH * spacing / density / TAU;
        for layer in 0..40 {
            let z = 0.2 * f64::from(layer);
            let paths = curves(area, z, spacing, density);
            assert!(paths.len() > 10);
            for curve in paths.iter().flat_map(|path| path.curves()) {
                let start = curve.start();
                let [x, y, z] = [start.x, start.y, z].map(|value| value / scale);
                let [sx, sy, sz] = [x, y, z].map(libm::sin);
                let [cx, cy, cz] = [x, y, z].map(libm::cos);
                let value = sx * cy + sy * cz + sz * cx;
                assert!(value.abs() < 1e-9, "{value}");
                assert!(curve.length(1e-9) < 0.3 * TAU * scale, "it jumps at {z}");
            }
        }
    }
}
