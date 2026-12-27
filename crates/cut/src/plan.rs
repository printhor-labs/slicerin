//! From outlines to a program.

use slicerin_cam::monitor::{Diagnostic, DiagnosticCode, Monitor, Stage};
use slicerin_cam::outline::{Lead, Tabs, lead};
use slicerin_cam::settings::InvalidSetting;
use slicerin_kernel::{
    Curve, Curve2, Frame, Join, Location, Outline, Path2, Point2, Point3, Region2, RegionError,
    Rotation2, Tolerance,
};
use slicerin_motion::{Engagement, Event, Program, Role, Route};
use thiserror::Error;

use crate::settings::{CutSettings, Filled};

/// Accuracy of lengths, in mm.
const LENGTH_ACCURACY: f64 = 1e-4;

/// The largest radius of a lead, as a share of the smaller side of the box around the outline. With a
/// larger one, the arcs of a small part are as long as its outline.
const LARGEST_LEAD: f64 = 0.05;

/// What to cut, and how accurately.
#[derive(Debug, Clone, Copy)]
pub struct Sheet<'a> {
    /// The parts, in the coordinates of the machine.
    pub parts: &'a [SheetPart],
    /// Accuracy of the geometry.
    pub tolerance: &'a Tolerance,
}

/// One part, or one drawing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SheetPart {
    /// What remains when it is cut out.
    pub region: Region2,
    /// Areas that have a colour inside. The settings say whether they are cut or engraved.
    pub filled: Region2,
    /// Open lines, which are drawn on the surface.
    pub lines: Vec<Path2>,
}

/// Why something cannot be cut.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum CutError {
    /// Some settings are not valid.
    #[error("some settings are not valid: {}", join(.0))]
    Settings(Vec<InvalidSetting>),
    /// There is no outline, area or line.
    #[error("there is nothing to cut, engrave or draw")]
    Nothing,
    /// Something is outside of the machine.
    #[error(
        "the parts and the cuts around them go from {:.1}, {:.1} to {:.1}, {:.1}, but the bed is \
         only {width:.1} by {depth:.1} mm",
        min.x, min.y, max.x, max.y
    )]
    DoesNotFit {
        /// The smallest coordinates.
        min: Point2,
        /// The largest ones.
        max: Point2,
        /// Size of the bed along X, in mm.
        width: f64,
        /// Size of the bed along Y, in mm.
        depth: f64,
    },
    /// The geometry cannot be calculated.
    #[error(transparent)]
    Region(#[from] RegionError),
    /// The monitor asked to stop.
    #[error("the job was cancelled")]
    Cancelled,
}

fn join(problems: &[InvalidSetting]) -> String {
    let problems: Vec<_> = problems.iter().map(ToString::to_string).collect();
    problems.join("; ")
}

/// Plans how to engrave, draw and cut some parts.
///
/// The result is not verified. See [`verify`](slicerin_motion::verify()).
///
/// # References
///
/// - [Laser cutting](https://en.wikipedia.org/wiki/Laser_cutting)
/// - [Saw: kerf](https://en.wikipedia.org/wiki/Saw#Terminology)
pub fn plan(
    sheet: &Sheet,
    settings: &CutSettings,
    monitor: &dyn Monitor,
) -> Result<Program, CutError> {
    settings.validate().map_err(CutError::Settings)?;
    let tolerance = sheet.tolerance;
    let mut engraved = Region2::default();
    let mut cuts = Vec::new();
    for part in sheet.parts {
        let region = match settings.process.filled {
            Filled::Cut => {
                // An area with a colour inside a plate is a hole, as in the solid of the drawing.
                let region = part.region.symmetric_difference(&part.filled, tolerance)?;
                region.region
            }
            Filled::Engrave => {
                engraved = engraved.union(&part.filled, tolerance)?.region;
                part.region.clone()
            }
        };
        // Half of the width of the cut goes to each side, so the line moves into the waste.
        let kerf = settings.material.kerf_width_mm / 2.0;
        let moved = region.offset(kerf, Join::Round, tolerance)?;
        for note in &moved.notes {
            monitor.diagnostic(Diagnostic::from_note(*note, 0));
        }
        cuts.push(moved.region);
    }
    let lines: Vec<&Path2> = sheet.parts.iter().flat_map(|part| &part.lines).collect();
    check_size(&cuts, &engraved, &lines, settings, tolerance)?;
    report_overlaps(&cuts, monitor, tolerance)?;

    let mut planner = Planner {
        settings,
        route: Route::default(),
        accuracy: tolerance.fit,
    };
    planner.route.travel(Point3::ORIGIN, planner.travel_speed());
    if settings.material.air_assist {
        planner.route.event(Event::Coolant(true));
    }
    planner.route.event(Event::Beam(true));
    planner.engrave(&engraved);
    planner.score(&lines);
    let paths: Vec<Path2> = cuts.iter().flat_map(Region2::loops).cloned().collect();
    monitor.stage(Stage {
        layer: 0,
        name: "cuts",
        paths: &paths,
    });
    // The next part is the nearest one, so that the head travels little.
    let everything: Vec<_> = cuts
        .iter()
        .map(|region| Outline::new(region, tolerance.fit))
        .collect();
    let mut left: Vec<_> = cuts.iter().flat_map(Region2::parts).collect();
    let count = left.len();
    while !left.is_empty() {
        if monitor.is_cancelled() {
            return Err(CutError::Cancelled);
        }
        let from = planner.place();
        let distances = left.iter().map(|part| {
            let start = part.outer().starting_near(from).start();
            start.distance(from)
        });
        let nearest = distances.enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
        let part = left.swap_remove(nearest.map_or(0, |(index, _)| index));
        let mut holes: Vec<&Path2> = part.holes().iter().collect();
        while !holes.is_empty() {
            let from = planner.place();
            let distances = holes
                .iter()
                .map(|hole| hole.starting_near(from).start().distance(from));
            let nearest = distances.enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
            let hole = holes.swap_remove(nearest.map_or(0, |(index, _)| index));
            planner.cut(hole, false, &everything);
        }
        planner.cut(part.outer(), true, &everything);
        monitor.progress(1.0 - left.len() as f64 / count as f64);
    }
    planner.route.event(Event::Beam(false));
    if settings.material.air_assist {
        planner.route.event(Event::Coolant(false));
    }
    planner.route.travel(Point3::ORIGIN, planner.travel_speed());
    Ok(planner.route.finish())
}

fn check_size(
    cuts: &[Region2],
    engraved: &Region2,
    lines: &[&Path2],
    settings: &CutSettings,
    tolerance: &Tolerance,
) -> Result<(), CutError> {
    let areas = cuts.iter().chain([engraved]);
    let areas = areas.filter_map(|region| region.bounds(tolerance.fit));
    let lines = lines.iter().map(|path| path.bounds(tolerance.fit));
    let all = areas.chain(lines).reduce(slicerin_kernel::Bounds2::union);
    let all = all.ok_or(CutError::Nothing)?;
    let (min, max) = (all.min(), all.max());
    let (width, depth) = (settings.machine.bed_width_mm, settings.machine.bed_depth_mm);
    if min.x < 0.0 || min.y < 0.0 || max.x > width || max.y > depth {
        return Err(CutError::DoesNotFit {
            min,
            max,
            width,
            depth,
        });
    }
    Ok(())
}

/// Tells where the cut around a part goes through another one.
fn report_overlaps(
    cuts: &[Region2],
    monitor: &dyn Monitor,
    tolerance: &Tolerance,
) -> Result<(), CutError> {
    let bounds: Vec<_> = cuts.iter().map(|cut| cut.bounds(tolerance.fit)).collect();
    for (index, cut) in cuts.iter().enumerate() {
        for (other, bounds_of_other) in cuts.iter().zip(&bounds).skip(index + 1) {
            let are_near = bounds[index]
                .zip(*bounds_of_other)
                .is_some_and(|(a, b)| a.intersects(b));
            if !are_near {
                continue;
            }
            let common = cut.intersection(other, tolerance)?.region;
            if let Some(bounds) = common.bounds(tolerance.fit) {
                let size = bounds.size();
                monitor.diagnostic(Diagnostic {
                    size: Some([size.x, size.y]),
                    ..Diagnostic::new(DiagnosticCode::PartsTooClose, 0, bounds.center())
                });
            }
        }
    }
    Ok(())
}

struct Planner<'a> {
    settings: &'a CutSettings,
    route: Route,
    accuracy: f64,
}

impl Planner<'_> {
    fn travel_speed(&self) -> f64 {
        let machine = &self.settings.machine;
        let speed = self.settings.process.travel_speed_mm_s;
        speed.min(machine.max_speed_xy_mm_s)
    }

    fn place(&self) -> Point2 {
        let place = self.route.position().unwrap_or(Point3::ORIGIN);
        Point2::new(place.x, place.y)
    }

    /// Burns along some curves at a height.
    fn burn(&mut self, curves: &[Curve2], height: f64, power: f64, speed: f64, role: Role) {
        let Some(first) = curves.first() else {
            return;
        };
        let frame = Frame {
            origin: Point3::new(0.0, 0.0, height),
            ..Frame::WORLD
        };
        self.route
            .travel(frame.lift(first.start()), self.travel_speed());
        let engagement = Engagement::Beam {
            power,
            width: self.settings.material.kerf_width_mm.max(0.05),
        };
        for curve in curves {
            self.route
                .work(curve.lifted(&frame), speed, engagement, role);
        }
    }

    /// Fills areas with lines, one row forwards and the next one backwards.
    ///
    /// # References
    ///
    /// - [Raster scan](https://en.wikipedia.org/wiki/Raster_scan)
    /// - [Boustrophedon](https://en.wikipedia.org/wiki/Boustrophedon)
    fn engrave(&mut self, area: &Region2) {
        let (sheet, process) = (&self.settings.material, &self.settings.process);
        let (power, speed) = (sheet.engrave_power, sheet.engrave_speed_mm_s);
        let turn = Rotation2::from_angle(process.line_angle_deg.to_radians());
        let lines = area.hatch(turn, process.line_spacing_mm, self.accuracy);
        let rows = lines.chunk_by(|a, b| a.row == b.row);
        for (index, row) in rows.enumerate() {
            let forwards = row.iter().map(|line| Curve2::from(line.line));
            let row: Vec<Curve2> = if index % 2 == 0 {
                forwards.collect()
            } else {
                forwards.rev().map(|line| line.reversed()).collect()
            };
            for line in row {
                self.burn(&[line], 0.0, power, speed, Role::Engrave);
            }
        }
    }

    /// Draws open lines, always the nearest one.
    fn score(&mut self, lines: &[&Path2]) {
        let sheet = &self.settings.material;
        let (power, speed) = (sheet.score_power, sheet.score_speed_mm_s);
        let mut left = lines.to_vec();
        while !left.is_empty() {
            let from = self.place();
            let turned = left.iter().map(|line| line.starting_near(from));
            let distances = turned.map(|line| line.start().distance(from));
            let nearest = distances.enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
            let line = left.swap_remove(nearest.map_or(0, |(index, _)| index));
            let line = line.starting_near(from);
            self.burn(line.curves(), 0.0, power, speed, Role::Score);
        }
    }

    /// Cuts along a closed line, once for each pass.
    fn cut(&mut self, path: &Path2, is_outer: bool, parts: &[Outline]) {
        let (sheet, process) = (&self.settings.material, &self.settings.process);
        let (power, speed) = (sheet.cut_power, sheet.cut_speed_mm_s);
        let path = path.starting_near(self.place());
        let is_waste = |point: Point2| {
            let mut parts = parts.iter();
            // Near its end the arc is as close to the part as the accuracy.
            parts.all(|part| part.locate(point) != Location::Inside)
        };
        let size = path.bounds(self.accuracy).size();
        // The mark where the beam begins is as wide as the cut, so a smaller arc would be useless.
        let largest = (LARGEST_LEAD * size.x.min(size.y)).max(sheet.kerf_width_mm);
        let radius = process.lead_radius_mm.min(largest);
        let arc = |end| {
            (radius > 0.0)
                .then(|| lead(&path, end, radius, is_waste))
                .flatten()
        };
        let (first, last) = (arc(Lead::In), arc(Lead::Out));
        // Only an outline needs something to hold what is inside.
        let tabs = Tabs {
            count: if is_outer { process.tabs } else { 0 },
            // The beam also burns half of its width at each side.
            width: process.tab_width_mm + sheet.kerf_width_mm,
        };
        let ranges = tabs.ranges(path.length(LENGTH_ACCURACY));
        let ends: Vec<f64> = ranges.iter().flatten().copied().collect();
        let stretches = path.divided(&ends, LENGTH_ACCURACY);
        let is_tab = |start: f64| ranges.iter().any(|range| range[0] == start);
        let stretches: Vec<_> = stretches
            .into_iter()
            .filter(|(start, _)| !is_tab(*start))
            .collect();
        for pass in 0..sheet.cut_passes {
            let height = -f64::from(pass) * sheet.pass_depth_mm;
            // Each one begins where the last one ends, so the beam does not stop between them.
            self.burn(first.as_slice(), height, power, speed, Role::Entry);
            for (_, stretch) in &stretches {
                self.burn(stretch.curves(), height, power, speed, Role::Cut);
            }
            self.burn(last.as_slice(), height, power, speed, Role::Entry);
        }
    }
}

#[cfg(test)]
mod tests {
    use slicerin_kernel::{Arc2, FillRule, Line};
    use slicerin_motion::{Step, Work, verify};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const TOLERANCE: Tolerance = Tolerance {
        grid: 1e-6,
        chord: 1e-3,
        fit: 1e-2,
        output: 1e-2,
    };

    fn rectangle(x: f64, y: f64, width: f64, depth: f64) -> Path2 {
        let corners = [
            (0.0, 0.0),
            (width, 0.0),
            (width, depth),
            (0.0, depth),
            (0.0, 0.0),
        ];
        let corners = corners.map(|(dx, dy)| Point2::new(x + dx, y + dy));
        let sides = corners
            .windows(2)
            .map(|pair| Line::new(pair[0], pair[1]).into());
        Path2::new(sides.collect(), 0.0).unwrap()
    }

    fn region(paths: &[Path2]) -> Region2 {
        let region = Region2::from_loops(paths, FillRule::EvenOdd, &TOLERANCE);
        region.unwrap().region
    }

    /// 40 × 30 mm at (20, 20) with a round hole of 10 mm in the middle.
    fn plate() -> SheetPart {
        let hole = Arc2::circle(Point2::new(40.0, 35.0), 5.0).unwrap();
        let hole = Path2::new(vec![hole.into()], 0.0).unwrap();
        SheetPart {
            region: region(&[rectangle(20.0, 20.0, 40.0, 30.0), hole]),
            ..SheetPart::default()
        }
    }

    fn works(parts: &[SheetPart], settings: &CutSettings) -> Vec<Work> {
        let sheet = Sheet {
            parts,
            tolerance: &TOLERANCE,
        };
        let program = plan(&sheet, settings, &()).unwrap();
        verify(&program, &settings.machine(), &TOLERANCE).unwrap();
        let works = program.steps.into_iter().filter_map(|step| match step {
            Step::Work(work) => Some(work),
            _ => None,
        });
        works.collect()
    }

    fn length(works: &[Work]) -> f64 {
        works.iter().map(|work| work.curve.length(1e-6)).sum()
    }

    #[test]
    fn holes_come_first_and_the_part_keeps_its_size() {
        let mut settings = CutSettings::default();
        settings.material.kerf_width_mm = 0.2;
        settings.process.lead_radius_mm = 0.0;
        let works = works(&[plate()], &settings);
        // The hole becomes smaller, and the outline larger with round corners.
        let pi = std::f64::consts::PI;
        let expected = [2.0 * pi * 4.9, 140.0 + 2.0 * pi * 0.1];
        let holes = works.iter().take_while(|work| {
            let place = work.curve.start();
            Point2::new(place.x, place.y).distance(Point2::new(40.0, 35.0)) < 5.0
        });
        let holes = holes.count();
        assert!(holes > 0);
        let (hole, outline) = works.split_at(holes);
        assert!((length(hole) - expected[0]).abs() < 1e-3);
        assert!((length(outline) - expected[1]).abs() < 1e-3);
    }

    #[test]
    fn a_filled_area_inside_a_plate_is_cut_as_a_hole() {
        let part = SheetPart {
            region: region(&[rectangle(20.0, 20.0, 40.0, 30.0)]),
            filled: region(&[rectangle(25.0, 25.0, 10.0, 5.0)]),
            ..SheetPart::default()
        };
        let mut settings = CutSettings::default();
        settings.material.kerf_width_mm = 0.0;
        settings.process.lead_radius_mm = 0.0;
        assert!((length(&works(&[part], &settings)) - 170.0).abs() < 1e-3);
    }

    #[test]
    fn leads_are_in_the_waste_and_tabs_stay() {
        let mut settings = CutSettings::default();
        settings.material.kerf_width_mm = 0.0;
        settings.process.lead_radius_mm = 2.0;
        settings.process.tabs = 4;
        settings.process.tab_width_mm = 3.0;
        settings.material.cut_passes = 2;
        settings.material.pass_depth_mm = 1.5;
        let part = plate();
        let works = works(std::slice::from_ref(&part), &settings);
        let pi = std::f64::consts::PI;
        // Two quarters of a circle for each outline: the plate is 30 mm deep, and the hole 10 mm.
        let leads = pi * (1.5 + 0.5);
        let expected = 10.0 * pi + 140.0 - 12.0 + leads;
        let found = length(&works);
        assert!((found - 2.0 * expected).abs() < 1e-2, "{found} {expected}");
        let (entries, cuts): (Vec<Work>, Vec<Work>) = works
            .iter()
            .cloned()
            .partition(|work| work.role == Role::Entry);
        assert_eq!(entries.len(), 8);
        assert!((length(&entries) - 2.0 * leads).abs() < 1e-2);
        assert!(cuts.iter().all(|work| work.role == Role::Cut));
        let outline = Outline::new(&part.region, 1e-3);
        for work in &works {
            for share in [0.1, 0.5, 0.9] {
                let point = work.curve.point(share);
                assert_ne!(
                    outline.locate(Point2::new(point.x, point.y)),
                    Location::Inside
                );
            }
        }
        assert!(works.iter().any(|work| work.curve.start().z == -1.5));
    }

    #[test]
    fn leads_are_small_at_small_outlines() {
        let radii = |size: f64, kerf: f64| {
            let mut settings = CutSettings::default();
            settings.material.kerf_width_mm = kerf;
            let part = SheetPart {
                region: region(&[rectangle(20.0, 20.0, size, size)]),
                ..SheetPart::default()
            };
            let mut entries = works(&[part], &settings);
            entries.retain(|work| work.role == Role::Entry);
            assert_eq!(entries.len(), 2);
            length(&entries) / std::f64::consts::PI
        };
        assert!((radii(10.0, 0.0) - 0.5).abs() < 1e-3);
        // A large outline has the radius of the settings, and a tiny one the width of the cut.
        assert!((radii(100.0, 0.0) - 1.0).abs() < 1e-3);
        assert!((radii(2.0, 0.2) - 0.2).abs() < 1e-3);
    }

    #[test]
    fn areas_are_filled_and_lines_are_drawn_before_cutting() {
        let line = Line::new(Point2::new(5.0, 5.0), Point2::new(15.0, 5.0));
        let part = SheetPart {
            filled: region(&[rectangle(25.0, 22.0, 10.0, 5.0)]),
            lines: vec![Path2::new(vec![line.into()], 0.0).unwrap()],
            ..plate()
        };
        let mut settings = CutSettings::default();
        settings.process.filled = Filled::Engrave;
        settings.process.line_spacing_mm = 0.5;
        let works = works(&[part], &settings);
        let roles: Vec<Role> = works.iter().map(|work| work.role).collect();
        assert!(roles.is_sorted_by_key(|role| match role {
            Role::Engrave => 0,
            Role::Score => 1,
            _ => 2,
        }));
        let engraved = works.into_iter().filter(|work| work.role == Role::Engrave);
        let engraved: Vec<_> = engraved.collect();
        assert!((length(&engraved) - 100.0).abs() < 11.0);
    }

    #[test]
    fn what_cannot_be_cut_is_explained() {
        let settings = CutSettings::default();
        let run = |parts: &[SheetPart]| {
            let sheet = Sheet {
                parts,
                tolerance: &TOLERANCE,
            };
            plan(&sheet, &settings, &())
        };
        assert_eq!(run(&[]), Err(CutError::Nothing));
        let far = SheetPart {
            region: region(&[rectangle(390.0, 0.0, 20.0, 20.0)]),
            ..SheetPart::default()
        };
        assert!(matches!(run(&[far]), Err(CutError::DoesNotFit { .. })));

        struct Codes(std::cell::RefCell<Vec<DiagnosticCode>>);
        impl Monitor for Codes {
            fn diagnostic(&self, diagnostic: Diagnostic) {
                self.0.borrow_mut().push(diagnostic.code);
            }
        }
        let near = SheetPart {
            region: region(&[rectangle(60.05, 20.0, 10.0, 10.0)]),
            ..SheetPart::default()
        };
        let codes = Codes(Default::default());
        let sheet = Sheet {
            parts: &[plate(), near],
            tolerance: &TOLERANCE,
        };
        plan(&sheet, &settings, &codes).unwrap();
        assert_eq!(codes.0.into_inner(), [DiagnosticCode::PartsTooClose]);
    }
}
