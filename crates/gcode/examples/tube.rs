//! Writes the G-code of a tube with a single wall that rises without stopping, to check
//! the installation. The totals go to standard error.
//!
//! ```sh
//! cargo run -p slicerin-gcode --example tube > tube.gcode
//! ```
//!
//! It has no start sequence, so do not send it to a printer.

use std::error::Error;
use std::io::{self, Write};

use slicerin_gcode::{Dialect, Retraction, Settings, write};
use slicerin_kernel::{
    Arc2, Arc3, Bounds3, Curve3, Frame, MotionLimits, Point2, Point3, Tolerance, Vec3,
};
use slicerin_motion::{
    Engagement, Event, Head, Heater, Machine, Profile, Program, Role, Step, Work, verify,
};

const RADIUS: f64 = 20.0;
const LAYER_HEIGHT: f64 = 0.2;
const TURNS: u32 = 100;

fn main() -> Result<(), Box<dyn Error>> {
    let circle = Arc2::circle(Point2::new(100.0, 100.0), RADIUS).ok_or("not a circle")?;
    let mut steps = vec![Step::Event(Event::Temperature {
        heater: Heater::Nozzle,
        celsius: 210.0,
        wait: true,
    })];
    for turn in 1..=TURNS {
        let frame = Frame {
            origin: Point3::new(0.0, 0.0, LAYER_HEIGHT * f64::from(turn)),
            ..Frame::WORLD
        };
        let helix = Arc3::new(circle, frame, LAYER_HEIGHT).ok_or("not a helix")?;
        steps.push(Step::Work(Work {
            curve: Curve3::from(helix),
            speed: 40.0,
            engagement: Engagement::Deposit {
                width: Profile::constant(0.45),
                height: Profile::constant(LAYER_HEIGHT),
            },
            role: Role::OuterWall,
        }));
    }
    let program = Program {
        steps,
        ..Program::default()
    };

    let corners = [Point3::ORIGIN, Point3::new(220.0, 220.0, 250.0)];
    let machine = Machine {
        work_area: Bounds3::from_points(corners).ok_or("no work area")?,
        motion: MotionLimits {
            speed: Vec3::new(200.0, 200.0, 10.0),
            acceleration: Vec3::new(1000.0, 1000.0, 100.0),
            jerk: MotionLimits::ANY_JERK,
            deviation: 0.01,
        },
        head: Head::Extruder {
            deposit_temperature: 180.0,
            retraction_time: 0.0,
            print_head: None,
        },
    };
    let tolerance = Tolerance::default();
    let verified = verify(&program, &machine, &tolerance).map_err(|problems| {
        let problems: Vec<_> = problems.iter().map(ToString::to_string).collect();
        problems.join("\n")
    })?;
    let settings = Settings {
        dialect: Dialect::Marlin,
        filament_diameter: 1.75,
        arcs: true,
        splines: false,
        volumetric: false,
        pressure_advance: None,
        firmware_retraction: false,
        start: String::new(),
        end: String::new(),
        retraction: Retraction {
            length: 1.0,
            speed: 30.0,
        },
        full_power: 1000.0,
        full_speed: 10_000.0,
        has_tool_changer: false,
        origin: Vec3::ZERO,
    };
    let text = write(&verified, &settings, &tolerance)?;
    io::stdout().write_all(text.as_bytes())?;

    let (total, statistics) = (verified.statistics().total(), verified.statistics());
    let certificate = verified.certificate();
    eprintln!("length        {:.1} mm", total.length);
    eprintln!("volume        {:.1} mm³", total.volume);
    eprintln!("time          {:.0} s", statistics.duration);
    eprintln!("deviation     {:.4} mm", certificate.deviation);
    eprintln!(
        "acceleration  {:.0} %",
        certificate.acceleration_use * 100.0
    );
    Ok(())
}
