<p align="center">
  <a href="https://github.com/printhor-labs/slicerin"><img src="https://raw.githubusercontent.com/printhor-labs/slicerin/main/docs/logo/slicerin-logo.svg" alt="Slicerin" width="400" /></a>
</p>

[![crates.io](https://img.shields.io/crates/v/slicerin-motion.svg)](https://crates.io/crates/slicerin-motion)
[![CI](https://github.com/printhor-labs/slicerin/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/printhor-labs/slicerin/actions/workflows/ci.yml)
[![Coverage Status](https://coveralls.io/repos/github/printhor-labs/slicerin/badge.svg?branch=main)](https://coveralls.io/github/printhor-labs/slicerin?branch=main)

# slicerin-motion

A process-independent representation of machine motion, with its verification. A `Program` is an ordered sequence of
travels, working movements and events. Its paths are curves instead of short segments, and each working movement states
how the tool engages the material: by depositing a bead, by burning with a beam or by removing material with a cutter.

`verify` examines a program against the description of a `Machine`. It either returns all the problems found, or a
`Verified` program with its statistics, its evolution in time and a certificate of the speed plan. There is no other way to
obtain a `Verified` value, so that a function can require one in its signature.

## What is verified

- Numerical values are finite and within their admissible range.
- Consecutive curves are connected, and every curve remains inside the work area.
- An extruder is hot and primed whenever it deposits material.
- Its nozzle and head do not touch what is already printed. A program that goes below it needs the shape of the head.
- A beam is ready while it burns, and off at the end.
- A cutter turns whenever it cuts. On a field of heights, rapid movements do not touch material, no movement touches the
  part, and neither the shaft nor the holder collides.
- Speeds and accelerations respect the limits of each axis, and so does the jerk along the path, if the machine has such a limit.

## Installation

```sh
cargo add slicerin-motion slicerin-kernel
```

## Example

```rust
use slicerin_kernel::{Bounds3, Curve3, Line, MotionLimits, Point3, Tolerance, Vec3};
use slicerin_motion::{
    Engagement, Event, Head, Heater, Machine, Profile, Role, Route, verify,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (start, end) = (Point3::new(10.0, 10.0, 0.2), Point3::new(60.0, 10.0, 0.2));
    let bead = Engagement::Deposit { width: Profile::constant(0.45), height: Profile::constant(0.2) };

    let mut route = Route::default();
    route.event(Event::Temperature { heater: Heater::Nozzle, celsius: 210.0, wait: true });
    route.travel(start, 100.0);
    route.work(Curve3::from(Line::new(start, end)), 40.0, bead, Role::OuterWall);
    let program = route.finish();

    let corners = [Point3::ORIGIN, Point3::new(220.0, 220.0, 250.0)];
    let mut machine = Machine {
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
    let total = verified.statistics().total();
    assert!((total.length - 50.0).abs() < 1e-9);
    println!("{:.2} mm³ in {:.2} s", total.volume, verified.statistics().duration);

    // The same program does not fit in a smaller machine.
    let corners = [Point3::ORIGIN, Point3::new(50.0, 50.0, 50.0)];
    machine.work_area = Bounds3::from_points(corners).ok_or("no work area")?;
    assert!(verify(&program, &machine, &tolerance).is_err());
    Ok(())
}
```

## Conventions

Lengths are expressed in millimetres, times in seconds, temperatures in degrees Celsius and speeds in millimetres per
second. The volume of a bead is stored through its width and height, never as a length of filament.

## Limitations

- Verification covers the properties listed above, and only for the machine that was described. It replaces neither the
  supervision of a real machine nor its safety devices.
- The estimated duration excludes heating and homing, and a controller with another planner takes a different time.
- Before version 1.0, a minor version may change the public interface.

## Licence

Copyright (c) 2026 Printhor Labs community. Distributed under the MIT License; see [LICENSE](LICENSE). This crate is part of
[Slicerin](https://github.com/printhor-labs/slicerin).

The scientific works on which the implementation is founded are cited in the documentation of the code. All rights in them
belong to their respective authors, publishers or other rights holders; see [NOTICE](NOTICE).
