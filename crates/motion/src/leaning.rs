//! Work during which the tool leans more or less, because all axes move at the same time.

use slicerin_kernel::{
    Bounds3, Cutter, JointLeg, JointLimits, MaterialField, MotionLimits, Obstacles, Point3,
    ToolBody, ToolMotion, ToolPose,
};

use crate::verify::{CONTACT, Nose, Problem};
use crate::{Event, Lean, Program, Step, Tool};

/// How exactly the distance to the part is calculated, in mm. Three times this is still far less than
/// [`CONTACT`].
const ACCURACY: f64 = 2e-3;

/// What a machine needs to know to turn the work while it cuts. All places are those of the work with all rotary
/// axes at zero.
#[derive(Debug, Clone, PartialEq)]
pub struct Leaning {
    /// The surface of the parts.
    pub parts: Obstacles,
    /// The surface of everything that holds the parts and turns with them.
    pub holding: Obstacles,
    /// A box around the material.
    pub bounds: Bounds3,
    /// The distance between the samples of the material, in mm.
    pub step: f64,
    /// The highest speed of both rotary axes, in radians each second.
    pub speed: [f64; 2],
    /// Their highest acceleration, in radians each second squared.
    pub acceleration: [f64; 2],
    /// Their largest jerk, in radians each second cubed. Infinite without a limit.
    pub jerk: [f64; 2],
}

impl Leaning {
    /// The limits of all axes together.
    pub(crate) fn limits(&self, motion: &MotionLimits) -> JointLimits {
        let (v, a, j) = (motion.speed, motion.acceleration, motion.jerk);
        JointLimits {
            speed: [v.x, v.y, v.z, self.speed[0], self.speed[1]],
            acceleration: [a.x, a.y, a.z, self.acceleration[0], self.acceleration[1]],
            jerk: [j.x, j.y, j.z, self.jerk[0], self.jerk[1]],
            deviation: motion.deviation,
        }
    }

    /// Whether the values make sense.
    pub(crate) fn is_valid(&self) -> bool {
        let all = self.speed.iter().chain(&self.acceleration);
        all.chain([&self.step])
            .all(|value| value.is_finite() && *value > 0.0)
            && self.jerk.iter().all(|value| *value > 0.0)
    }
}

impl Lean {
    /// How the tool moves, seen from the work.
    pub fn seen_from_work(&self) -> ToolMotion<impl Fn(f64) -> ToolPose> {
        let motion = self.motion;
        ToolMotion {
            pose: move |share| {
                let (tip, axis) = motion.seen_from_work(share);
                ToolPose { tip, axis }
            },
            rate: motion.rate(0.0),
            turning: motion.turning(),
        }
    }

    /// The straight way of the tip between both ends, seen from the work, in mm.
    pub fn length(&self) -> f64 {
        let [from, to] = [0.0, 1.0].map(|share| self.motion.seen_from_work(share).0);
        from.distance(to)
    }

    pub(crate) fn leg(&self) -> JointLeg {
        self.motion.leg(self.seconds)
    }
}

/// The parts of a tool.
struct Bodies {
    /// All of it.
    whole: ToolBody,
    /// What cuts.
    cutting: ToolBody,
    /// The shaft, the holder and the spindle above it, which never may touch material.
    above: ToolBody,
}

impl Bodies {
    /// `None` for a tool that is not possible, such as one that cuts higher up than it is long.
    fn new(tool: &Tool, nose: Option<Nose>) -> Option<Self> {
        let end = tool.cutter;
        let flat = |radius| Cutter::new(radius, 0.0);
        let cutting = ToolBody::default().with(end, 0.0, tool.cutting_length)?;
        // If the spindle above the holder is not known, the holder goes on as far as the tool.
        let top = tool.length + tool.length.max(tool.holder_radius);
        let low = nose.map(|nose| tool.length + nose.height);
        let top = low.map_or(top, |low| low.max(tool.length + CONTACT));
        let mut above = ToolBody::default().with(flat(tool.holder_radius)?, tool.length, top)?;
        if tool.length > tool.cutting_length {
            above = above.with(flat(end.radius())?, tool.cutting_length, tool.length)?;
        }
        if let Some(nose) = nose {
            above = above.with(flat(nose.radius)?, top, top + Nose::LENGTH)?;
        }
        let mut whole = above.clone();
        whole = whole.with(end, 0.0, tool.cutting_length)?;
        Some(Self {
            whole,
            cutting,
            above,
        })
    }
}

/// Follows all steps in which the tool leans, and returns the volume that they remove. Only the first contact of
/// each kind is reported, because the others usually follow from it.
///
/// Contacts with the parts and with what holds them are certain at every moment. In the material, the tool is placed
/// at least each step of its samples, so a contact that is deeper than two steps is always found.
pub(crate) fn simulate(
    program: &Program,
    (leaning, nose): (&Leaning, Option<Nose>),
    material: &mut MaterialField,
    problems: &mut Vec<Problem>,
    progress: &dyn Fn(f64),
) -> f64 {
    let count = program
        .steps
        .iter()
        .filter(|step| matches!(step, Step::Lean(_)));
    let count = count.count();
    let mut done = 0;
    let mut removed = 0.0;
    let mut bodies: Option<Bodies> = None;
    let mut found = [false; 3];
    let mut report = |kind: usize, problem: Problem| {
        if !std::mem::replace(&mut found[kind], true) {
            problems.push(problem);
        }
    };
    let allowed = material.error() + 0.5 * material.step();
    // The end of the last cut, with the same tool.
    let mut cut_to = None;
    for (step, action) in program.steps.iter().enumerate() {
        let lean = match action {
            Step::Event(Event::Tool(tool)) => {
                (bodies, cut_to) = (Bodies::new(tool, nose), None);
                if bodies.is_none() {
                    let value = tool.cutting_length;
                    report(0, Problem::Event { step, value });
                }
                continue;
            }
            Step::Lean(lean) => lean,
            Step::Travel(_) | Step::Work(_) | Step::Event(_) => continue,
        };
        let Some(bodies) = &bodies else {
            continue;
        };
        progress(f64::from(done) / count as f64);
        done += 1;
        let motion = lean.seen_from_work();
        for (kind, obstacles) in [&leaning.parts, &leaning.holding].into_iter().enumerate() {
            let contact = obstacles.first_contact(&bodies.whole, &motion, -CONTACT, ACCURACY);
            if let Some(contact) = contact {
                let (position, depth) = (contact.place, -contact.distance);
                let problem = if kind == 0 {
                    Problem::Gouge {
                        step,
                        position,
                        depth,
                    }
                } else {
                    Problem::HitsTable {
                        step,
                        position,
                        depth,
                    }
                };
                report(kind, problem);
            }
        }
        let body = if lean.work.is_some() {
            &bodies.above
        } else {
            &bodies.whole
        };
        // Before the cut, because only the cutting part makes room.
        if let Some((position, depth)) = deepest(material, body, &motion, allowed) {
            let problem = if lean.work.is_some() {
                Problem::LeansIntoMaterial {
                    step,
                    position,
                    depth,
                }
            } else {
                Problem::Crash {
                    step,
                    position,
                    depth,
                }
            };
            report(2, problem);
        }
        if lean.work.is_some() {
            let goes_on = cut_to == Some(lean.motion.position(0.0));
            let step = material.step();
            removed += material.remove(&bodies.cutting, &motion, step, goes_on);
            cut_to = Some(lean.motion.position(1.0));
        }
    }
    removed
}

/// Where a tool goes deepest into the material during a movement, if by more than `allowed` mm.
fn deepest(
    material: &MaterialField,
    body: &ToolBody,
    motion: &ToolMotion<impl Fn(f64) -> ToolPose>,
    allowed: f64,
) -> Option<(Point3, f64)> {
    let count = (motion.rate_at(body.reach()) / material.step())
        .ceil()
        .max(1.0) as u32;
    let poses = (0..=count).map(|index| (motion.pose)(f64::from(index) / f64::from(count)));
    let found = poses.filter_map(|pose| material.deepest(body, &pose, allowed));
    found.reduce(|a, b| if b.1 > a.1 { b } else { a })
}
