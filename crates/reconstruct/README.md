<p align="center">
  <a href="https://github.com/printhor-labs/slicerin"><img src="https://raw.githubusercontent.com/printhor-labs/slicerin/main/docs/logo/slicerin-logo.svg" alt="Slicerin" width="400" /></a>
</p>

[![crates.io](https://img.shields.io/crates/v/slicerin-reconstruct.svg)](https://crates.io/crates/slicerin-reconstruct)
[![CI](https://github.com/printhor-labs/slicerin/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/printhor-labs/slicerin/actions/workflows/ci.yml)
[![Coverage Status](https://coveralls.io/repos/github/printhor-labs/slicerin/badge.svg?branch=main)](https://coveralls.io/github/printhor-labs/slicerin?branch=main)

# slicerin-reconstruct

Reconstruction of closed solids from measurements, in pure Rust. There are two sources:

- **Point clouds** (`reconstruct`), with or without normals. Several scans are first aligned with each other. The surface
  is obtained with screened Poisson reconstruction
  ([Kazhdan and Hoppe, 2013](https://doi.org/10.1145/2487228.2487237)).
- **Photographs** (`reconstruct_photos`) of an object that stands on a printed sheet with marks. The marks determine the
  position and the parameters of the camera. The shape follows from matching pairs of photographs and from the outlines
  of the object. `photo_sheet` generates the sheet as a PDF.

The result is a `Solid` of [`slicerin-kernel`](https://crates.io/crates/slicerin-kernel) and a report that quantifies its
quality: the noise of the points, their distance from the surface, and the areas where nothing was measured, which are
closed by a smooth estimate.

## Installation

```sh
cargo add slicerin-reconstruct slicerin-kernel
```

## Example

A sphere is reconstructed from 4000 points without normals:

```rust
use slicerin_kernel::{Point3, PointCloud, Tolerance};
use slicerin_reconstruct::{Options, reconstruct};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Points distributed evenly on a sphere with a radius of 10 mm.
    let count = 4000;
    let turn = std::f64::consts::PI * (3.0 - 5.0_f64.sqrt());
    let points = (0..count).map(|index| {
        let z = 1.0 - (2.0 * f64::from(index) + 1.0) / f64::from(count);
        let (sin, cos) = (turn * f64::from(index)).sin_cos();
        let radius = (1.0 - z * z).sqrt();
        Point3::new(10.0 * radius * cos, 10.0 * radius * sin, 10.0 * z)
    });
    let cloud = PointCloud { points: points.collect(), normals: Vec::new() };

    let options = Options { detail: Some(1.0), ..Options::default() };
    // The last argument receives the progress and may cancel with `Err(Stopped)`.
    let result = reconstruct(&[cloud], &options, &Tolerance::default(), &mut |_progress| Ok(()))?;

    assert!(result.solid.is_closed());
    let volume = 4.0 / 3.0 * std::f64::consts::PI * 1000.0;
    assert!((result.solid.volume() / volume - 1.0).abs() < 0.03);
    println!("99 % of the points are within {:.3} mm", result.report.largest_distance);
    Ok(())
}
```

Files with point clouds and photographs can be read with
[`slicerin-formats`](https://crates.io/crates/slicerin-formats).

## Limitations

- Coordinates are expressed in millimetres. Details smaller than 1/500 of the longest side of the object are rejected.
- Several scans must overlap each other.
- Photographs require the printed sheet, at least six usable images, and marks visible around the object.
- Before version 1.0, a minor version may change the public interface.

## Licence

Copyright (c) 2026 Printhor Labs community. Distributed under the MIT License; see [LICENSE](LICENSE). This crate is part of
[Slicerin](https://github.com/printhor-labs/slicerin).

The scientific works on which the implementation is founded are cited in the documentation of the code. All rights in them
belong to their respective authors, publishers or other rights holders; see [NOTICE](NOTICE).
