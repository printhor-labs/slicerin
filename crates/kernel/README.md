<p align="center">
  <a href="https://github.com/printhor-labs/slicerin"><img src="https://raw.githubusercontent.com/printhor-labs/slicerin/main/docs/logo/slicerin-logo.svg" alt="Slicerin" width="400" /></a>
</p>

[![crates.io](https://img.shields.io/crates/v/slicerin-kernel.svg)](https://crates.io/crates/slicerin-kernel)
[![CI](https://github.com/printhor-labs/slicerin/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/printhor-labs/slicerin/actions/workflows/ci.yml)
[![Coverage Status](https://coveralls.io/repos/github/printhor-labs/slicerin/badge.svg?branch=main)](https://coveralls.io/github/printhor-labs/slicerin?branch=main)

# slicerin-kernel

A geometry kernel for computer-aided manufacturing, written in pure Rust. It provides planar regions bounded by
curves, solids bounded by triangles that may retain the analytic surface from which they derive, and the planning of
speeds along a path within the limits of a machine.

The kernel separates decisions from approximations. Topological decisions (orientation, incidence, containment) are
taken with exact arithmetic: an `f64` interval is evaluated first, and a rational number only when the interval cannot
decide. Coordinates are rounded to `f64` when a result is returned. Operations that approximate, such as the offset of a
Bézier curve, receive the largest admissible error, and region operations report the error of their result.

## Scope

| Area | Contents |
|---|---|
| Primitives | Points, vectors, rotations (unit complex numbers and quaternions), affine transforms, planes, frames, bounding boxes |
| Curves | Lines, circular arcs, Bézier curves and NURBS in the plane and in space; helices |
| Regions | Boolean operations, offsets (Minkowski sums with a disc), hatching, middle lines of narrow areas |
| Solids | Assembly and repair of triangle meshes, boolean operations, plane sections, extrusion, revolution, sweeps, offsets, fillets, chamfers, threads, lattices, simplification |
| Milling | Contact of cutters with solids, and removal of material on a field of heights |
| Kinematics | Speed plans with limits of speed, acceleration and jerk (S-curves) for each axis, together with a certificate of the finished plan |

The crate has no knowledge of file formats, machines or user interfaces.

## Installation

```sh
cargo add slicerin-kernel
```

## Example

A plate with a hole is constructed, cut by a plane, and its section is moved inwards by one millimetre:

```rust
use slicerin_kernel::{Frame, Join, Point3, Solid, Tolerance, Vec3};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let tolerance = Tolerance::default();

    let plate = Solid::cuboid([40.0, 20.0, 10.0], &tolerance)?;
    let hole = Solid::cone(4.0, 4.0, 10.0, &tolerance)?;
    let part = plate.difference(&hole, &tolerance)?;
    assert!(part.is_closed());

    let plane = Frame::from_normal(Point3::new(0.0, 0.0, 5.0), Vec3::Z).ok_or("no plane")?;
    let section = part.section(&plane, &tolerance)?.region;
    assert_eq!(section.parts()[0].holes().len(), 1);
    let area = 40.0 * 20.0 - std::f64::consts::PI * 4.0 * 4.0;
    assert!((section.area(1e-6) - area).abs() < 0.5);

    let inner = section.offset(-1.0, Join::Round, &tolerance)?;
    assert!(inner.region.area(1e-6) < section.area(1e-6));
    println!("error of the offset: at most {} mm", inner.error);
    Ok(())
}
```

## Conventions

- Lengths are expressed in millimetres, angles in radians and times in seconds.
- Coordinate systems are right-handed, with Z pointing up.
- The material lies to the left of a boundary: outer loops run counter-clockwise, and holes clockwise.
- Tolerances are always explicit, as a `Tolerance` or a length. There are no global epsilons.
- Transcendental functions come from `libm`. The tests compare the results of native and WebAssembly builds.

## Limitations

- The exact decisions refer to the given coordinates and, for curved boundaries, to their approximation within the
  tolerance. Boolean operations on solids work on triangles, not on trimmed analytic surfaces.
- Before version 1.0, a minor version may change the public interface.

## Licence

Copyright (c) 2026 Printhor Labs community. Distributed under the MIT License; see [LICENSE](LICENSE). This crate is part of
[Slicerin](https://github.com/printhor-labs/slicerin).

The scientific works on which the implementation is founded are cited in the documentation of the code. All rights in them
belong to their respective authors, publishers or other rights holders; see [NOTICE](NOTICE).
