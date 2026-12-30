//! Whether the head of a printer touches what it has already printed.

use slicerin_kernel::{Bounds2, Curve as _, Curve3, NozzleShape, Point2, Point3, Printed, Touch};

use crate::program::{Engagement, Program, Step};
use crate::verify::{CONTACT, Problem};

/// Distance between the lines on which the height of the print is known, in mm. It is about half of a bead.
const STEP: f64 = 0.25;

/// The head of a printer, to check that it does not touch the print.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrintHead {
    /// Its shape.
    pub shape: NozzleShape,
    /// How deep the hot nozzle may press into the beads beside it, in mm. On a slope it always does so a little, because its
    /// tip is level.
    pub rubbing: f64,
}

/// The points of a curve, with straight lines between them.
fn points(curve: &Curve3, tolerance: f64) -> Vec<Point3> {
    if let Curve3::Line(line) = curve {
        return vec![line.start, line.end];
    }
    let samples = curve.flatten(tolerance);
    samples.iter().map(|sample| sample.point).collect()
}

/// Whether the nozzle is never lower than what is printed already. This is so for all flat layers and for a helix, and
/// then the head cannot touch anything.
fn only_rises(program: &Program, tolerance: f64) -> bool {
    /// Rounding of a height, in mm.
    const LEVEL: f64 = 1e-6;
    let mut highest = f64::NEG_INFINITY;
    program.steps.iter().all(|step| {
        let Some((curve, _)) = step.motion() else {
            return true;
        };
        let is_work = matches!(step, Step::Work(_));
        points(curve, tolerance).windows(2).all(|pair| {
            let is_above = pair[0].z.min(pair[1].z) >= highest - LEVEL;
            if is_work {
                highest = highest.max(pair[0].z).max(pair[1].z);
            }
            is_above
        })
    })
}

/// Follows all beads, and reports the first place in which the nozzle or the head touches one of them too much.
///
/// # References
///
/// - T. Van Hook (1986), *Real-time shaded NC milling display*,
///   [doi:10.1145/15886.15887](https://doi.org/10.1145/15886.15887)
pub fn check(
    program: &Program,
    head: Option<&PrintHead>,
    tolerance: f64,
    problems: &mut Vec<Problem>,
    progress: &dyn Fn(f64),
) {
    if only_rises(program, tolerance) {
        return;
    }
    let Some(head) = head.filter(|head| head.shape.is_valid() && head.rubbing >= 0.0) else {
        problems.push(Problem::NoHead);
        return;
    };
    let beads = program.steps.iter().filter_map(|step| match step {
        Step::Work(work) => Some(points(&work.curve, tolerance)),
        _ => None,
    });
    let corners = beads.flatten();
    let Some(area) = Bounds2::from_points(corners.map(|p| Point2::new(p.x, p.y))) else {
        return;
    };
    let Some(mut printed) = Printed::new(area, STEP) else {
        problems.push(Problem::TooLarge);
        return;
    };
    let count = program.steps.len();
    for (step, action) in program.steps.iter().enumerate() {
        if step.is_multiple_of(1024) {
            progress(step as f64 / count as f64);
        }
        let Some((curve, _)) = action.motion() else {
            continue;
        };
        let widest = match action {
            Step::Work(work) => match work.engagement {
                Engagement::Deposit { width, .. } => Some(width.start.max(width.end)),
                Engagement::Beam { .. } | Engagement::Mill { .. } => None,
            },
            _ => None,
        };
        for pair in points(curve, tolerance).windows(2) {
            let ends = [pair[0], pair[1]];
            let touch = printed.deepest(&head.shape, ends, head.rubbing, CONTACT);
            if let Some(touch) = touch {
                let (is_head, bite) = match touch {
                    Touch::Nozzle(bite) => (false, bite),
                    Touch::Head(bite) => (true, bite),
                };
                problems.push(Problem::HeadHitsPrint {
                    step,
                    is_head,
                    position: bite.place,
                    depth: bite.depth,
                });
                return;
            }
            if let Some(width) = widest {
                printed.add(pair[0], pair[1], width);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use slicerin_kernel::{Bounds3, Line, MotionLimits, Tolerance, Vec3};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::program::{Event, Heater, Profile, Role, Travel, Work};
    use crate::verify::{Head, Machine, verify};

    /// Two beads beside each other: a high one first, and then a low one.
    fn program(first: f64, second: f64, distance: f64) -> Program {
        let at = |x: f64, y: f64, z: f64| Point3::new(x, y, z);
        let bead = |from: Point3, to: Point3| {
            Step::Work(Work {
                curve: Line::new(from, to).into(),
                speed: 20.0,
                engagement: Engagement::Deposit {
                    width: Profile::constant(0.4),
                    height: Profile::constant(0.2),
                },
                role: Role::OuterWall,
            })
        };
        let travel = |from: Point3, to: Point3| {
            Step::Travel(Travel {
                curve: Line::new(from, to).into(),
                speed: 100.0,
            })
        };
        let x = 50.0 + distance;
        let high = first.max(second) + 1.0;
        let steps = vec![
            Step::Event(Event::Temperature {
                heater: Heater::Nozzle,
                celsius: 200.0,
                wait: true,
            }),
            bead(at(50.0, 10.0, first), at(50.0, 60.0, first)),
            travel(at(50.0, 60.0, first), at(50.0, 60.0, high)),
            travel(at(50.0, 60.0, high), at(x, 60.0, high)),
            travel(at(x, 60.0, high), at(x, 60.0, second)),
            bead(at(x, 60.0, second), at(x, 10.0, second)),
        ];
        Program {
            steps,
            ..Program::default()
        }
    }

    fn problems(program: &Program) -> Vec<Problem> {
        let limits = Vec3::new(200.0, 200.0, 20.0);
        let area = Bounds3::from_point(Point3::ORIGIN);
        let machine = Machine {
            work_area: area.union(Bounds3::from_point(Point3::new(200.0, 200.0, 200.0))),
            motion: MotionLimits {
                speed: limits,
                acceleration: limits * 10.0,
                jerk: Vec3::new(1.0, 1.0, 1.0) * f64::INFINITY,
                deviation: 0.02,
            },
            head: Head::Extruder {
                deposit_temperature: 180.0,
                retraction_time: 0.1,
                print_head: Some(PrintHead {
                    shape: NozzleShape {
                        tip_radius: 0.5,
                        rise: 1.0,
                        length: 5.0,
                        head_radius: 15.0,
                    },
                    rubbing: 0.2,
                }),
            },
        };
        let verified = verify(program, &machine, &Tolerance::default());
        verified.err().unwrap_or_default()
    }

    #[test]
    fn a_nozzle_that_would_hit_a_bead_is_refused() {
        assert_eq!(problems(&program(0.2, 3.0, 1.0)), []);
        assert_eq!(problems(&program(3.0, 0.2, 5.0)), []);
        let found = problems(&program(3.0, 0.2, 2.0));
        let [
            Problem::HeadHitsPrint {
                is_head: false,
                step: 4,
                ..
            },
        ] = found[..]
        else {
            panic!("{found:?}");
        };
    }

    /// Without the shape of the head, only programs that cannot touch anything are safe.
    #[test]
    fn a_way_down_needs_a_known_head() {
        for (first, second, is_safe) in [(0.2, 0.2, true), (0.2, 3.0, true), (3.0, 0.2, false)] {
            let mut problems = Vec::new();
            check(
                &program(first, second, 5.0),
                None,
                0.01,
                &mut problems,
                &|_| {},
            );
            assert_eq!(
                problems.is_empty(),
                is_safe,
                "{first} {second}: {problems:?}"
            );
        }
    }

    #[test]
    fn a_head_that_would_hit_a_bead_is_refused() {
        assert_eq!(problems(&program(8.0, 0.2, 16.0)), []);
        let found = problems(&program(8.0, 0.2, 14.0));
        let [Problem::HeadHitsPrint { is_head: true, .. }] = found[..] else {
            panic!("{found:?}");
        };
    }
}
