//! Which parts of a layer must be filled completely.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use slicerin_kernel::{Join, Region2, RegionError, Tolerance};

/// The inside of an island, divided by how it is filled.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Fill {
    /// Without gaps: tops, bottoms and what is near them.
    pub solid: Region2,
    /// With gaps.
    pub sparse: Region2,
}

/// The area that some consecutive sections have in common.
///
/// The windows of neighbouring layers are almost the same, so the common areas of 2, 4, 8...
/// sections are kept. Two of them, which may overlap, make any window, because what is
/// intersected twice does not change.
///
/// # References
///
/// - [Sparse table](https://en.wikipedia.org/wiki/Range_minimum_query#Solution_using_constant_time_after_linearithmic_space_and_time_pre-computation)
/// - [Boolean operations on polygons](https://en.wikipedia.org/wiki/Boolean_operations_on_polygons)
pub struct Common<'a> {
    sections: &'a [Region2],
    tolerance: &'a Tolerance,
    /// By the first section and the power of two.
    known: RefCell<BTreeMap<(usize, u32), Rc<Region2>>>,
}

impl<'a> Common<'a> {
    pub fn new(sections: &'a [Region2], tolerance: &'a Tolerance) -> Self {
        Self {
            sections,
            tolerance,
            known: RefCell::default(),
        }
    }

    /// The common area, or nothing without sections.
    pub fn of(&self, sections: Range<usize>) -> Result<Option<Rc<Region2>>, RegionError> {
        let Some(level) = sections.len().checked_ilog2() else {
            return Ok(None);
        };
        let first = self.power(sections.start, level)?;
        let second = sections.end - (1 << level);
        if second == sections.start {
            return Ok(Some(first));
        }
        let second = self.power(second, level)?;
        let common = first.intersection(&second, self.tolerance)?.region;
        Ok(Some(Rc::new(common)))
    }

    /// The common area of `2^level` sections.
    fn power(&self, start: usize, level: u32) -> Result<Rc<Region2>, RegionError> {
        if let Some(known) = self.known.borrow().get(&(start, level)) {
            return Ok(Rc::clone(known));
        }
        let area = match level.checked_sub(1) {
            None => self.sections[start].clone(),
            Some(half) => {
                let first = self.power(start, half)?;
                let second = self.power(start + (1 << half), half)?;
                first.intersection(&second, self.tolerance)?.region
            }
        };
        let area = Rc::new(area);
        let mut known = self.known.borrow_mut();
        known.insert((start, level), Rc::clone(&area));
        Ok(area)
    }

    /// Frees the memory of the windows that start before a section.
    pub fn forget_before(&self, start: usize) {
        let mut known = self.known.borrow_mut();
        *known = known.split_off(&(start, 0));
    }
}

/// Divides the inside of an island. What is not `covered` by the layers above and below
/// can be seen or touched from outside, so it becomes solid.
///
/// Slivers narrower than half a bead are left out, because the walls of the neighbouring
/// layers cover them. The others grow by one bead, so that their lines end on
/// the walls or on the infill below and not in the air.
///
/// # References
///
/// - [Opening](https://en.wikipedia.org/wiki/Opening_(morphology))
pub fn divide(
    inside: &Region2,
    covered: &Region2,
    spacing: f64,
    tolerance: &Tolerance,
) -> Result<Fill, RegionError> {
    if covered.is_empty() {
        return Ok(Fill {
            solid: inside.clone(),
            sparse: Region2::EMPTY,
        });
    }
    let exposed = inside.difference(covered, tolerance)?.region;
    let sliver = spacing / 4.0;
    let kept = exposed.offset(-sliver, Join::Round, tolerance)?.region;
    if kept.is_empty() {
        return Ok(Fill {
            solid: Region2::EMPTY,
            sparse: inside.clone(),
        });
    }
    let grown = kept
        .offset(sliver + spacing, Join::Round, tolerance)?
        .region;
    Ok(Fill {
        solid: inside.intersection(&grown, tolerance)?.region,
        sparse: inside.difference(&grown, tolerance)?.region,
    })
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::plan::testing::rectangle;

    #[test]
    fn windows_have_the_area_that_all_sections_share() {
        let tolerance = Tolerance::default();
        // Each section is moved by 1 mm, so `n` of them share 21 - n mm.
        let section = |i: i32| rectangle((f64::from(i), 0.0), (f64::from(i) + 20.0, 1.0));
        let sections: Vec<_> = (0..12).map(section).collect();
        let common = Common::new(&sections, &tolerance);
        for start in 0..12 {
            common.forget_before(start);
            assert!(common.of(start..start).unwrap().is_none());
            for end in start + 1..=12 {
                let area = common.of(start..end).unwrap().unwrap().area(1e-9);
                let expected = 21.0 - (end - start) as f64;
                assert!((area - expected).abs() < 1e-9, "{start}..{end}: {area}");
            }
        }
    }

    #[test]
    fn a_step_is_solid_and_the_rest_is_not() {
        let tolerance = Tolerance::default();
        let inside = rectangle((0.0, 0.0), (20.0, 10.0));
        let tower = rectangle((-1.0, -1.0), (12.0, 11.0));
        let fill = divide(&inside, &tower, 0.4, &tolerance).unwrap();
        // The step is 8 mm wide and grows by one bead.
        assert!((fill.solid.area(1e-9) - 84.0).abs() < 1e-3, "{fill:?}");
        assert!((fill.sparse.area(1e-9) - 116.0).abs() < 1e-3);

        let almost = rectangle((-1.0, -1.0), (19.9, 11.0));
        let fill = divide(&inside, &almost, 0.4, &tolerance).unwrap();
        assert!(fill.solid.is_empty());
        let nothing = divide(&inside, &Region2::EMPTY, 0.4, &tolerance).unwrap();
        assert_eq!((nothing.solid, nothing.sparse), (inside, Region2::EMPTY));
    }
}
