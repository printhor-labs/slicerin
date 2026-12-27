<p align="center">
  <a href="https://github.com/printhor-labs/slicerin"><img src="https://raw.githubusercontent.com/printhor-labs/slicerin/main/docs/logo/slicerin-logo.svg" alt="Slicerin" width="400" /></a>
</p>

[![crates.io](https://img.shields.io/crates/v/slicerin-formats.svg)](https://crates.io/crates/slicerin-formats)
[![CI](https://github.com/printhor-labs/slicerin/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/printhor-labs/slicerin/actions/workflows/ci.yml)
[![Coverage Status](https://coveralls.io/repos/github/printhor-labs/slicerin/badge.svg?branch=main)](https://coveralls.io/github/printhor-labs/slicerin?branch=main)

# slicerin-formats

Readers and writers of the file formats that are common in digital manufacturing. The readers produce the geometric types
of [`slicerin-kernel`](https://crates.io/crates/slicerin-kernel).

| Format | Read | Write | Result |
|---|---|---|---|
| STL, binary and text | yes | binary | Solid |
| 3MF | yes | yes | Named solids |
| PLY | yes | no | Solid or point cloud |
| XYZ | yes | no | Point cloud |
| SVG | yes | no | Drawing made of curves |
| DXF | yes | no | Drawing made of curves |
| JPEG, PNG | yes | no | Photograph with the data of its camera |

Files are treated as untrusted input. The readers are designed never to panic, verify the declared sizes before they
allocate memory, enforce configurable limits on triangles and points, and report where an error is. Tests with random and
damaged data and fuzzing support these properties. All functions operate on bytes in memory, so that they also work in
WebAssembly.

## Installation

```sh
cargo add slicerin-formats slicerin-kernel
```

## Example

```rust
use slicerin_formats::three_mf::{self, Exported};
use slicerin_formats::{Limits, import_3mf, import_drawing, import_stl, stl};
use slicerin_kernel::{Model, Solid, Tolerance, Vec3};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (limits, tolerance) = (Limits::default(), Tolerance::default());

    // A solid as STL, and back. In a program, the bytes come from `std::fs::read`.
    let cube = Solid::cuboid([20.0, 20.0, 20.0], &tolerance)?;
    let bytes = stl::write(cube.mesh().corners());
    let imported = import_stl(&bytes, &limits, &tolerance)?;
    let Model::Solid(solid) = imported.model else {
        return Err("not a solid".into());
    };
    assert!(solid.is_closed());
    assert!((solid.volume() - 8000.0).abs() < 1e-6);

    // The same solid as 3MF, which keeps names and units.
    let object = Exported { name: "cube", solid: &solid, shift: Vec3::ZERO };
    let models = import_3mf(&three_mf::write(&[object])?, &limits, &tolerance)?;
    assert_eq!(models[0].name, "cube");

    // A drawing. A circle remains a curve.
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 20 20">
        <circle cx="10" cy="10" r="5"/></svg>"#;
    let drawing = import_drawing(svg)?;
    let size = drawing.bounds(1e-6).ok_or("an empty drawing")?.size();
    assert!((size.x - 10.0).abs() < 1e-6);

    // A damaged file is an error with an explanation.
    let error = import_stl(b"solid nothing", &limits, &tolerance).unwrap_err();
    println!("{error}");
    Ok(())
}
```

## Limitations

- STL, PLY and XYZ do not state a unit. Millimetres are assumed.
- Elements of a drawing without an equivalent, such as text in SVG, are left out and listed in `Drawing::ignored`.
- Before version 1.0, a minor version may change the public interface.

## Licence

Copyright (c) 2026 Printhor Labs community. Distributed under the MIT License; see [LICENSE](LICENSE). This crate is part of
[Slicerin](https://github.com/printhor-labs/slicerin).

The scientific works on which the implementation is founded are cited in the documentation of the code. All rights in them
belong to their respective authors, publishers or other rights holders; see [NOTICE](NOTICE).
