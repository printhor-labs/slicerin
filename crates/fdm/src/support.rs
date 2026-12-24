//! Material that holds up the parts of a layer that would hang in the air.

use slicerin_cam::planar::Layer;
use slicerin_kernel::{Join, Region2, RegionError, Tolerance};

use crate::settings::ProcessSettings;

/// The areas of the supports in each layer, from the lowest one.
///
/// What a layer has beyond the one below, moved outwards by the height of the layer times the
/// tangent of the largest angle, needs support. It is projected down to the bed, or to the
/// part where that is in the way. There are always some empty layers between the supports and
/// the part, above and below, and a distance at the sides, so that they can be removed.
///
/// Trees of struts need less material, but this is simpler and holds up any shape.
///
/// # References
///
/// - J. Vanek, J. A. G. Galicia and B. Benes (2014), *Clever Support: Efficient Support
///   Structure Generation for Digital Fabrication*,
///   [doi:10.1111/cgf.12437](https://doi.org/10.1111/cgf.12437)
/// - [Prusa: support material](https://help.prusa3d.com/article/support-material_1698)
pub fn supports(
    sections: &[Region2],
    layers: &[Layer],
    process: &ProcessSettings,
    mut go_on: impl FnMut() -> bool,
    tolerance: &Tolerance,
) -> Result<Vec<Region2>, RegionError> {
    let count = sections.len();
    let mut supports = vec![Region2::EMPTY; count];
    if !process.supports {
        return Ok(supports);
    }
    let gap = process.support_gap_layers as usize;
    let distance = process.support_distance_mm;
    let slope = libm::tan(process.support_angle_deg.to_radians());
    let round = |region: &Region2, distance: f64| {
        let moved = region.offset(distance, Join::Round, tolerance);
        moved.map(|resolved| resolved.region)
    };
    let mut above = Region2::EMPTY;
    for index in (0..count).rev() {
        if !go_on() {
            break;
        }
        // The lowest layer that this one can hold up.
        let held = index + gap + 1;
        if held < count {
            let reach = layers[held].height() * slope;
            let safe = round(&sections[held - 1], reach)?;
            let hanging = sections[held].difference(&safe, tolerance)?.region;
            // Without slivers that only come from rounding. On a slope, each layer adds a thin
            // strip, and only all of them together are wide enough to be printed.
            let hanging = round(&hanging, -tolerance.fit)?;
            let hanging = round(&hanging, distance + tolerance.fit)?;
            above = above.union(&hanging, tolerance)?.region;
        }
        if above.is_empty() {
            continue;
        }
        let near = index.saturating_sub(gap)..(index + gap + 1).min(count);
        for section in &sections[near] {
            let blocked = round(section, distance)?;
            above = above.difference(&blocked, tolerance)?.region;
        }
        // Nothing thinner than two beads, because it would fall over.
        let thin = process.bead_width_mm;
        supports[index] = round(&round(&above, -thin)?, thin)?;
    }
    Ok(supports)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::plan::testing::rectangle;

    fn layers(count: usize) -> Vec<Layer> {
        let layer = |index: usize| Layer {
            bottom: index as f64 * 0.2,
            top: (index + 1) as f64 * 0.2,
        };
        (0..count).map(layer).collect()
    }

    #[test]
    fn a_table_is_held_up_from_the_bed() {
        let leg = rectangle((0.0, 0.0), (5.0, 20.0));
        let top = rectangle((0.0, 0.0), (20.0, 20.0));
        let mut sections = vec![leg; 10];
        sections.extend(vec![top; 3]);
        let process = ProcessSettings {
            supports: true,
            ..ProcessSettings::default()
        };
        let tolerance = Tolerance::default();
        let made = |process: &ProcessSettings| {
            supports(&sections, &layers(13), process, || true, &tolerance).unwrap()
        };
        let found = made(&process);
        // One layer is free below the top.
        assert!(found[9..].iter().all(Region2::is_empty));
        let distance = process.support_distance_mm;
        for support in &found[..9] {
            let bounds = support.bounds(1e-6).unwrap();
            assert!((bounds.min().x - 5.0 - distance).abs() < 0.05, "{bounds:?}");
            assert!((bounds.max().x - 20.0 - distance).abs() < 0.1, "{bounds:?}");
        }
        assert!(
            made(&ProcessSettings::default())
                .iter()
                .all(Region2::is_empty)
        );
    }

    #[test]
    fn a_slope_only_needs_it_beyond_the_angle() {
        // Each layer is 0.3 mm longer: 56° from the vertical.
        let sections = (0..20).map(|i| rectangle((0.0, 0.0), (10.0 + 0.3 * f64::from(i), 10.0)));
        let sections: Vec<_> = sections.collect();
        for (angle, expected) in [(45.0, true), (60.0, false)] {
            let process = ProcessSettings {
                supports: true,
                support_angle_deg: angle,
                ..ProcessSettings::default()
            };
            let found = supports(
                &sections,
                &layers(20),
                &process,
                || true,
                &Tolerance::default(),
            );
            let is_any = found.unwrap().iter().any(|support| !support.is_empty());
            assert_eq!(is_any, expected, "{angle}");
        }
    }
}
