//! Building a program step by step.

use slicerin_kernel::{Curve, Curve3, Line, Point3};

use crate::{Engagement, Event, Lean, Program, Role, Step, Travel, Work};

/// Collects steps and remembers where the tool is, so that travels start there.
#[derive(Debug, Clone, Default)]
pub struct Route {
    steps: Vec<Step>,
    position: Option<Point3>,
}

impl Route {
    /// What it has done so far.
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// Where the tool is, if it has moved.
    pub fn position(&self) -> Option<Point3> {
        self.position
    }

    /// Goes straight to a point without working. The first time it only says where the tool starts.
    pub fn travel(&mut self, to: Point3, speed: f64) {
        if let Some(from) = self.position
            && from != to
        {
            let curve = Line::new(from, to).into();
            self.steps.push(Step::Travel(Travel { curve, speed }));
        }
        self.position = Some(to);
    }

    /// Works along a curve, which must start where the tool is.
    pub fn work(&mut self, curve: Curve3, speed: f64, engagement: Engagement, role: Role) {
        self.position = Some(curve.end());
        self.steps.push(Step::Work(Work {
            curve,
            speed,
            engagement,
            role,
        }));
    }

    /// Moves all axes at once. The movement must start where the tool is.
    pub fn lean(&mut self, lean: Lean) {
        self.position = Some(lean.motion.position(1.0).tip);
        self.steps.push(Step::Lean(Box::new(lean)));
    }

    /// Changes the state of the machine.
    pub fn event(&mut self, event: Event) {
        self.steps.push(Step::Event(event));
    }

    /// The program.
    pub fn finish(self) -> Program {
        Program {
            steps: self.steps,
            ..Program::default()
        }
    }
}
