//! Checks before a program reaches a machine.

use std::collections::BTreeMap;

use slicerin_kernel::{
    Bounds3, Certificate, Curve, InvalidTolerance, KinematicsError, Leg, MotionLimits, Point3,
    Tolerance, plan_speed,
};
use thiserror::Error;

use crate::{Engagement, Event, Heater, Instant, Program, Role, Step, Timeline};

/// Accuracy of lengths without a closed form, in mm.
const LENGTH_ACCURACY: f64 = 1e-6;

/// What a machine can do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Machine {
    /// Where the tip of the tool may go.
    pub work_area: Bounds3,
    /// Speeds and accelerations.
    pub motion: MotionLimits,
    /// The nozzle must have reached this temperature to deposit material, in °C.
    pub deposit_temperature: f64,
    /// Time to retract the filament or to prime it again, in seconds.
    pub retraction_time: f64,
}

/// A program that is safe for a machine, within what [`verify`] checks.
#[derive(Debug, Clone, PartialEq)]
pub struct Verified<'a> {
    program: &'a Program,
    statistics: Statistics,
    certificate: Certificate,
    timeline: Timeline,
}

/// Totals of a program.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Statistics {
    /// Length without work, in mm.
    pub travel: f64,
    /// Material and length for each purpose.
    pub deposited: BTreeMap<Role, Deposited>,
    /// Estimated time, in seconds, with the acceleration of the machine. The time to heat
    /// and to find the origin is not known and not included. A controller that plans in another way, such as
    /// that of most printers, takes a somewhat different time.
    pub duration: f64,
}

/// Material laid down.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Deposited {
    /// Length, in mm.
    pub length: f64,
    /// Volume, in mm³.
    pub volume: f64,
}

/// Why a program cannot run on a machine. Steps are counted from zero.
#[derive(Debug, Clone, Copy, PartialEq, Error)]
pub enum Problem {
    /// The tolerance makes no sense.
    #[error(transparent)]
    Tolerance(#[from] InvalidTolerance),
    /// The limits of the machine make no sense.
    #[error("the machine is not valid: {0}")]
    Machine(KinematicsError),
    /// The requested speed is zero, negative or not finite.
    #[error("step {step}: the speed must be positive and finite, but it is {speed} mm/s")]
    Speed {
        /// The step.
        step: usize,
        /// The speed.
        speed: f64,
    },
    /// The curve has coordinates that are not finite.
    #[error("step {step}: the curve is not finite")]
    NotFinite {
        /// The step.
        step: usize,
    },
    /// The curve does not start where the previous one ended.
    #[error("step {step}: it starts {distance} mm away from the end of the previous one")]
    Gap {
        /// The step.
        step: usize,
        /// Size of the gap, in mm.
        distance: f64,
    },
    /// The tool would leave the machine.
    #[error(
        "step {step}: the machine cannot reach {:.3}, {:.3}, {:.3}",
        position.x, position.y, position.z
    )]
    OutOfReach {
        /// The step.
        step: usize,
        /// The first point found outside.
        position: Point3,
    },
    /// The bead cannot have this shape.
    #[error(
        "step {step}: a bead must be at least as wide as high, but it is {width} mm wide \
         and {height} mm high"
    )]
    Bead {
        /// The step.
        step: usize,
        /// The smallest width, in mm.
        width: f64,
        /// The height, in mm.
        height: f64,
    },
    /// The nozzle is too cold to deposit material.
    #[error("step {step}: the nozzle may be at {celsius} °C, but it needs {needed} °C")]
    Cold {
        /// The step.
        step: usize,
        /// The temperature that is certain to have been reached.
        celsius: f64,
        /// The temperature that the machine needs.
        needed: f64,
    },
    /// The filament is not where this step needs it.
    #[error(
        "step {step}: the filament {} retracted here",
        if *retracted { "must not be" } else { "should be" }
    )]
    Filament {
        /// The step.
        step: usize,
        /// Whether it is retracted.
        retracted: bool,
    },
    /// The time to retract is negative or not finite.
    #[error("the retraction time must be zero or more, but it is {seconds} s")]
    RetractionTime {
        /// The time, in seconds.
        seconds: f64,
    },
    /// The value of an event is out of range.
    #[error("step {step}: {value} is not valid for this event")]
    Event {
        /// The step.
        step: usize,
        /// The value.
        value: f64,
    },
}

impl<'a> Verified<'a> {
    /// The program.
    pub fn program(&self) -> &'a Program {
        self.program
    }

    /// Lengths, material and time.
    pub fn statistics(&self) -> &Statistics {
        &self.statistics
    }

    /// Proof that the planned motion is within the limits.
    pub fn certificate(&self) -> &Certificate {
        &self.certificate
    }

    /// The planned motion in time.
    pub fn timeline(&self) -> &Timeline {
        &self.timeline
    }
}

impl Statistics {
    /// All material laid down.
    pub fn total(&self) -> Deposited {
        let start = Deposited::default();
        let all = self.deposited.values();
        all.fold(start, |sum, part| Deposited {
            length: sum.length + part.length,
            volume: sum.volume + part.volume,
        })
    }
}

/// Checks a program, plans its speed and measures it. Returns all problems found.
///
/// - Values are finite and within their range.
/// - Each curve starts where the previous one ends, within `tolerance.output`.
/// - The tool never leaves the machine by more than `tolerance.output`. The curve is
///   closer than that to a polyline, whose corners are all inside. The machine is convex,
///   so the whole polyline is.
/// - The nozzle is hot while it deposits, and the filament is not retracted.
/// - The speeds and accelerations have a valid certificate; see [`plan_speed`].
///
/// # References
///
/// - [Convex set](https://en.wikipedia.org/wiki/Convex_set)
/// - [G-code](https://en.wikipedia.org/wiki/G-code)
pub fn verify<'a>(
    program: &'a Program,
    machine: &Machine,
    tolerance: &Tolerance,
) -> Result<Verified<'a>, Vec<Problem>> {
    tolerance.validate().map_err(|error| vec![error.into()])?;
    let limits = machine.motion.validate();
    limits.map_err(|error| vec![Problem::Machine(error)])?;
    let seconds = machine.retraction_time;
    if !(seconds.is_finite() && seconds >= 0.0) {
        return Err(vec![Problem::RetractionTime { seconds }]);
    }

    let problems = find_problems(program, machine, tolerance.output);
    if !problems.is_empty() {
        return Err(problems);
    }
    let (timeline, certificate) =
        plan(program, machine, tolerance.output).map_err(|error| vec![error])?;
    let statistics = Statistics {
        duration: timeline.clock.duration(),
        ..measure(program)
    };
    Ok(Verified {
        program,
        statistics,
        certificate,
        timeline,
    })
}

fn find_problems(program: &Program, machine: &Machine, tolerance: f64) -> Vec<Problem> {
    let mut problems = Vec::new();
    let mut last: Option<Point3> = None;
    let mut nozzle = Nozzle::default();
    let mut retracted = false;
    for (step, action) in program.steps.iter().enumerate() {
        if let Some((curve, speed)) = action.motion() {
            if !(speed.is_finite() && speed > 0.0) {
                problems.push(Problem::Speed { step, speed });
            }
            if !curve.is_finite() {
                problems.push(Problem::NotFinite { step });
                last = None;
                continue;
            }
            let distance = last.map_or(0.0, |last| last.distance(curve.start()));
            if distance > tolerance {
                problems.push(Problem::Gap { step, distance });
            }
            last = Some(curve.end());
            let samples = curve.flatten(tolerance);
            let mut points = samples.iter().map(|sample| sample.point);
            if let Some(position) = points.find(|&point| !machine.work_area.contains(point)) {
                problems.push(Problem::OutOfReach { step, position });
            }
        }
        match action {
            Step::Travel(_) => {}
            Step::Work(work) => {
                if retracted {
                    problems.push(Problem::Filament { step, retracted });
                }
                let Engagement::Deposit { width, height } = work.engagement;
                let width = width.start.min(width.end);
                let is_bead = height > 0.0 && width >= height && width.is_finite();
                if !is_bead {
                    problems.push(Problem::Bead {
                        step,
                        width,
                        height,
                    });
                }
                let (celsius, needed) = (nozzle.certain, machine.deposit_temperature);
                if celsius < needed {
                    problems.push(Problem::Cold {
                        step,
                        celsius,
                        needed,
                    });
                }
            }
            Step::Event(event) => {
                if let Err(value) = check_event(*event) {
                    problems.push(Problem::Event { step, value });
                }
                nozzle.update(*event);
                match event {
                    Event::Home => last = None,
                    Event::Retract | Event::Prime => {
                        let is_retract = *event == Event::Retract;
                        if retracted == is_retract {
                            problems.push(Problem::Filament { step, retracted });
                        }
                        retracted = is_retract;
                    }
                    _ => {}
                }
            }
        }
    }
    problems
}

/// Returns the value if it is out of range.
fn check_event(event: Event) -> Result<(), f64> {
    let (value, largest) = match event {
        Event::Temperature { celsius, .. } => (celsius, 1000.0),
        Event::Fan(speed) => (speed, 1.0),
        Event::Dwell(seconds) => (seconds, 86_400.0),
        Event::Home | Event::Retract | Event::Prime => return Ok(()),
    };
    if (0.0..=largest).contains(&value) {
        Ok(())
    } else {
        Err(value)
    }
}

/// What is known about the temperature of the nozzle.
#[derive(Debug, Clone, Copy, Default)]
struct Nozzle {
    /// It is at least this hot, in °C.
    certain: f64,
}

impl Nozzle {
    fn update(&mut self, event: Event) {
        if let Event::Temperature {
            heater: Heater::Nozzle,
            celsius,
            wait,
        } = event
        {
            // Without waiting, it may already have cooled down, but not yet heated up.
            self.certain = if wait {
                celsius
            } else {
                self.certain.min(celsius)
            };
        }
    }
}

/// Motion and certificate of the whole program. The machine stops when it waits, retracts or
/// finds its origin.
fn plan(
    program: &Program,
    machine: &Machine,
    max_gap: f64,
) -> Result<(Timeline, Certificate), Problem> {
    let mut planner = Planner {
        timeline: Timeline::default(),
        certificate: Certificate::default(),
        now: Instant::default(),
    };
    let steps = &program.steps;
    let mut first = 0;
    for (index, step) in steps.iter().enumerate() {
        let wait = match step {
            Step::Event(Event::Dwell(seconds)) => *seconds,
            Step::Event(Event::Retract | Event::Prime) => machine.retraction_time,
            Step::Event(Event::Temperature { wait: true, .. } | Event::Home) => 0.0,
            _ => continue,
        };
        planner.run(&steps[first..index], machine, max_gap)?;
        planner.wait(wait);
        first = index + 1;
    }
    planner.run(&steps[first..], machine, max_gap)?;
    planner.timeline.clock.instants.push(planner.now);
    Ok((planner.timeline, planner.certificate))
}

/// The motion up to now.
struct Planner {
    timeline: Timeline,
    certificate: Certificate,
    now: Instant,
}

impl Planner {
    /// Steps without a stop between them.
    fn run(&mut self, steps: &[Step], machine: &Machine, max_gap: f64) -> Result<(), Problem> {
        let legs = steps.iter().filter_map(Step::motion);
        let legs: Vec<Leg> = legs.map(|(curve, speed)| Leg { curve, speed }).collect();
        // The curves were already checked, so only the limits can be wrong.
        let plan = plan_speed(&legs, &machine.motion, max_gap).map_err(Problem::Machine)?;
        self.certificate = self.certificate.combined(plan.certificate);
        let mut phases = plan.phases.iter().peekable();
        let mut leg = 0;
        for step in steps {
            if step.motion().is_some() {
                while let Some(phase) = phases.next_if(|phase| phase.leg == leg) {
                    self.now.speed = phase.start_speed;
                    self.timeline.clock.instants.push(self.now);
                    self.now = Instant {
                        time: self.now.time + phase.duration(),
                        distance: self.now.distance + phase.length,
                        speed: phase.end_speed,
                    };
                }
                leg += 1;
            }
            self.timeline.ends.push(self.now);
        }
        Ok(())
    }

    /// A step in which nothing moves.
    fn wait(&mut self, seconds: f64) {
        self.now.speed = 0.0;
        self.timeline.clock.instants.push(self.now);
        self.now.time += seconds;
        self.timeline.ends.push(self.now);
    }
}

fn measure(program: &Program) -> Statistics {
    let mut statistics = Statistics::default();
    for step in &program.steps {
        match step {
            Step::Travel(travel) => statistics.travel += travel.curve.length(LENGTH_ACCURACY),
            Step::Work(work) => {
                let length = work.curve.length(LENGTH_ACCURACY);
                let total = statistics.deposited.entry(work.role).or_default();
                total.length += length;
                total.volume += work.engagement.volume(length, 0.0, 1.0);
            }
            Step::Event(_) => {}
        }
    }
    statistics
}

#[cfg(test)]
mod tests {
    use slicerin_kernel::{Arc2, Curve2, Curve3, Frame, Line, Point2, Vec3};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::{Profile, Travel, Work};

    fn machine() -> Machine {
        let corners = [Point3::ORIGIN, Point3::new(200.0, 200.0, 180.0)];
        Machine {
            work_area: Bounds3::from_points(corners).unwrap(),
            motion: MotionLimits {
                speed: Vec3::new(200.0, 200.0, 10.0),
                acceleration: Vec3::new(1000.0, 1000.0, 100.0),
                deviation: 0.01,
            },
            deposit_temperature: 180.0,
            retraction_time: 0.5,
        }
    }

    fn at(x: f64, y: f64) -> Point3 {
        Point3::new(x, y, 0.2)
    }

    fn travel(from: Point3, to: Point3) -> Step {
        Step::Travel(Travel {
            curve: Line::new(from, to).into(),
            speed: 100.0,
        })
    }

    fn work(curve: Curve3) -> Step {
        Step::Work(Work {
            curve,
            speed: 50.0,
            engagement: Engagement::Deposit {
                width: Profile::constant(0.4),
                height: 0.2,
            },
            role: Role::OuterWall,
        })
    }

    fn heat(celsius: f64, wait: bool) -> Step {
        Step::Event(Event::Temperature {
            heater: Heater::Nozzle,
            celsius,
            wait,
        })
    }

    fn problems(steps: Vec<Step>) -> Vec<Problem> {
        let program = Program { steps };
        let result = verify(&program, &machine(), &Tolerance::default());
        result.err().unwrap_or_default()
    }

    #[test]
    fn a_good_program_is_measured() {
        let steps = vec![
            heat(200.0, true),
            travel(at(10.0, 10.0), at(20.0, 10.0)),
            work(Line::new(at(20.0, 10.0), at(120.0, 10.0)).into()),
            Step::Event(Event::Dwell(3.0)),
        ];
        let program = Program { steps };
        let verified = verify(&program, &machine(), &Tolerance::default()).unwrap();
        let statistics = verified.statistics();
        assert!((statistics.travel - 10.0).abs() < 1e-9);
        let total = statistics.total();
        assert!((total.length - 100.0).abs() < 1e-9);
        // 0.2 (0.4 - 0.2) + π 0.2² / 4 = 0.0714159 mm².
        assert!((total.volume - 7.141_592_653).abs() < 1e-6, "{total:?}");
        // Travel: 5 mm up to 100 mm/s, 1.25 mm at that speed and 3.75 mm down to 50 mm/s.
        // Then 98.75 mm at that speed and 1.25 mm to stop.
        let expected = (0.1 + 0.0125 + 0.05) + (1.975 + 0.05) + 3.0;
        assert!(
            (statistics.duration - expected).abs() < 1e-4,
            "{statistics:?}"
        );
        assert!(verified.certificate().acceleration_use <= 1.0);
    }

    #[test]
    fn curves_must_be_connected() {
        let steps = vec![
            travel(at(0.0, 0.0), at(10.0, 0.0)),
            travel(at(10.0, 0.005), at(20.0, 0.0)),
            travel(at(20.0, 1.0), at(30.0, 0.0)),
        ];
        let expected = Problem::Gap {
            step: 2,
            distance: 1.0,
        };
        assert_eq!(problems(steps), [expected]);
    }

    #[test]
    fn the_whole_curve_must_be_inside_the_machine() {
        // Both ends are inside, but not the lowest point of the arc.
        let arc = Arc2::new(Point2::new(50.0, 1.0), 5.0, -3.0, 2.8).unwrap();
        let frame = Frame {
            origin: Point3::new(0.0, 0.0, 0.2),
            ..Frame::WORLD
        };
        let found = problems(vec![
            heat(200.0, true),
            work(Curve2::from(arc).lifted(&frame)),
        ]);
        assert!(matches!(found[..], [Problem::OutOfReach { step: 1, .. }]));
        // The edge itself can be reached.
        assert_eq!(problems(vec![travel(at(0.0, 0.0), at(200.0, 200.0))]), []);
    }

    #[test]
    fn the_nozzle_must_be_hot() {
        let line = || work(Line::new(at(0.0, 0.0), at(9.0, 0.0)).into());
        let cold = |step, celsius| Problem::Cold {
            step,
            celsius,
            needed: 180.0,
        };
        assert_eq!(problems(vec![line()]), [cold(0, 0.0)]);
        assert_eq!(problems(vec![heat(200.0, false), line()]), [cold(1, 0.0)]);
        let cooling = vec![heat(200.0, true), heat(90.0, false), line()];
        assert_eq!(problems(cooling), [cold(2, 90.0)]);
        let hotter = vec![heat(200.0, true), heat(220.0, false), line()];
        assert_eq!(problems(hotter), []);
    }

    #[test]
    fn the_filament_must_be_ready() {
        let line = || work(Line::new(at(0.0, 0.0), at(9.0, 0.0)).into());
        let [retract, prime] =
            [Event::Retract, Event::Prime].map(|event| move || Step::Event(event));
        let filament = |step, retracted| Problem::Filament { step, retracted };
        let hot = || heat(200.0, true);
        assert_eq!(problems(vec![hot(), retract(), prime(), line()]), []);
        assert_eq!(
            problems(vec![hot(), retract(), line()]),
            [filament(2, true)]
        );
        assert_eq!(problems(vec![retract(), retract()]), [filament(1, true)]);
        assert_eq!(problems(vec![prime()]), [filament(0, false)]);

        let program = Program {
            steps: vec![retract(), prime()],
        };
        let verified = verify(&program, &machine(), &Tolerance::default()).unwrap();
        assert_eq!(verified.statistics().duration, 1.0);
        let broken = Machine {
            retraction_time: f64::NAN,
            ..machine()
        };
        assert!(verify(&program, &broken, &Tolerance::default()).is_err());
    }

    #[test]
    fn the_position_is_unknown_after_homing() {
        let steps = |event| {
            vec![
                travel(at(0.0, 0.0), at(9.0, 0.0)),
                Step::Event(event),
                travel(at(50.0, 0.0), at(9.0, 0.0)),
            ]
        };
        assert_eq!(problems(steps(Event::Home)), []);
        assert_eq!(problems(steps(Event::Fan(1.0))).len(), 1);
    }

    #[test]
    fn all_values_are_checked() {
        let bead = |width, height| {
            let Step::Work(mut work) = work(Line::new(at(0.0, 0.0), at(9.0, 0.0)).into()) else {
                unreachable!()
            };
            work.engagement = Engagement::Deposit { width, height };
            vec![heat(200.0, true), Step::Work(work)]
        };
        let narrow = Profile {
            start: 0.4,
            end: 0.1,
        };
        for steps in [
            bead(narrow, 0.2),
            bead(Profile::constant(0.4), 0.0),
            bead(Profile::constant(f64::NAN), 0.2),
        ] {
            let found = problems(steps);
            assert!(
                matches!(found[..], [Problem::Bead { step: 1, .. }]),
                "{found:?}"
            );
        }
        let events = [Event::Fan(1.5), Event::Dwell(-1.0), Event::Fan(f64::NAN)];
        assert_eq!(problems(events.map(Step::Event).to_vec()).len(), 3);
        assert!(matches!(
            problems(vec![travel(at(0.0, f64::NAN), at(1.0, 0.0))])[..],
            [Problem::NotFinite { step: 0 }]
        ));
        let stopped = Step::Travel(Travel {
            curve: Line::new(at(0.0, 0.0), at(1.0, 0.0)).into(),
            speed: 0.0,
        });
        let expected = Problem::Speed {
            step: 0,
            speed: 0.0,
        };
        assert_eq!(problems(vec![stopped]), [expected]);
    }

    #[test]
    fn the_machine_must_make_sense() {
        let mut broken = machine();
        broken.motion.acceleration.x = 0.0;
        let program = Program::default();
        let result = verify(&program, &broken, &Tolerance::default());
        assert!(matches!(result.unwrap_err()[..], [Problem::Machine(_)]));
    }
}
