<p align="center">
  <a href="https://github.com/printhor-labs/slicerin"><img src="https://raw.githubusercontent.com/printhor-labs/slicerin/main/docs/logo/slicerin-logo.svg" alt="Slicerin" width="400" /></a>
</p>

[![crates.io](https://img.shields.io/crates/v/slicerin-gcode.svg)](https://crates.io/crates/slicerin-gcode)
[![CI](https://github.com/printhor-labs/slicerin/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/printhor-labs/slicerin/actions/workflows/ci.yml)
[![Coverage Status](https://coveralls.io/repos/github/printhor-labs/slicerin/badge.svg?branch=main)](https://coveralls.io/github/printhor-labs/slicerin?branch=main)

# slicerin-gcode

Generation, interpretation and transmission of G-code for 3D printers, laser cutters and milling machines.

- `write` converts a verified program of [`slicerin-motion`](https://crates.io/crates/slicerin-motion) into text for
  Marlin, Klipper, Printhor or GRBL. It only accepts a `Verified` program. Circular movements become `G2` and `G3` if the
  controller supports them.
- `parse` reads the commands for printers that `write` produces and returns curves, volumes and events, in order to
  check a result independently.
- `rehearse` derives a program without heat or filament, for a dry run.
- `Stream` implements the dialogue with a machine over a serial line, with the protocol of Marlin, Printhor or GRBL:
  numbered lines with a checksum and their repetition, pause, cancellation, alarms, status and the origin of the work.
  It performs no input or output itself. The caller transports the bytes, which makes it independent of the operating
  system and usable in a browser.

## Installation

```sh
cargo add slicerin-gcode slicerin-motion slicerin-kernel
```

## Example

```rust
use slicerin_gcode::{Command, Dialect, Retraction, Settings, parse, write};
use slicerin_kernel::{Bounds3, Curve3, Line, MotionLimits, Point3, Tolerance, Vec3};
use slicerin_motion::{
    Engagement, Event, Head, Heater, Machine, Profile, Role, Route, verify,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // One bead of 50 mm.
    let (start, end) = (Point3::new(10.0, 10.0, 0.2), Point3::new(60.0, 10.0, 0.2));
    let bead = Engagement::Deposit { width: Profile::constant(0.45), height: Profile::constant(0.2) };
    let mut route = Route::default();
    route.event(Event::Temperature { heater: Heater::Nozzle, celsius: 210.0, wait: true });
    route.travel(start, 100.0);
    route.work(Curve3::from(Line::new(start, end)), 40.0, bead, Role::OuterWall);
    let program = route.finish();

    let corners = [Point3::ORIGIN, Point3::new(220.0, 220.0, 250.0)];
    let machine = Machine {
        work_area: Bounds3::from_points(corners).ok_or("no work area")?,
        motion: MotionLimits {
            speed: Vec3::new(200.0, 200.0, 10.0),
            acceleration: Vec3::new(1000.0, 1000.0, 100.0),
            jerk: MotionLimits::ANY_JERK,
            deviation: 0.01,
        },
        head: Head::Extruder { deposit_temperature: 180.0, retraction_time: 0.0, print_head: None },
    };
    let tolerance = Tolerance::default();
    let verified = verify(&program, &machine, &tolerance).map_err(|problems| format!("{problems:?}"))?;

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
        retraction: Retraction { length: 1.0, speed: 30.0 },
        full_power: 1000.0,
        full_speed: 10_000.0,
        has_tool_changer: false,
        origin: Vec3::ZERO,
    };
    let text = write(&verified, &settings, &tolerance)?;
    println!("{text}");

    // The text describes the same amount of material.
    let volumes = parse(&text, settings.filament_diameter)?.into_iter().map(|command| match command {
        Command::Move(movement) => movement.volume,
        Command::Event(_) => 0.0,
    });
    let expected = verified.statistics().total().volume;
    assert!((volumes.sum::<f64>() - expected).abs() < 0.01);
    Ok(())
}
```

The example [`tube`](https://github.com/printhor-labs/slicerin/blob/main/crates/gcode/examples/tube.rs) writes a helical
wall with arcs.

## Limitations

- `parse` is not a general interpreter of G-code: it rejects commands that `write` does not use.
- The commands in `start` and `end` of `Settings` are written as they are, and nobody checks them.
- Otherwise the text contains exactly the steps of the program. Homing, heating and other preparations of a machine must be part
  of it. Examine the result before sending it to a machine, and supervise its execution.
- Before version 1.0, a minor version may change the public interface.

## Licence

Copyright (c) 2026 Printhor Labs community. Distributed under the MIT License; see [LICENSE](LICENSE). This crate is part of
[Slicerin](https://github.com/printhor-labs/slicerin).

The scientific works on which the implementation is founded are cited in the documentation of the code. All rights in them
belong to their respective authors, publishers or other rights holders; see [NOTICE](NOTICE).
