# 0025: Triangles propose, surfaces confirm

Status: accepted. Phases 0 to 2 are implemented; phases 3 to 6 are the plan.
Replaces the consequences of [0017](0017-exact-faces-and-work-away-from-the-page.md) for sections and for coincident surfaces.

The project owner decided that reading and writing STEP is a goal. A STEP file has faces, edges and vertices on exact surfaces, so
a solid whose only truth is its triangles is not enough. The proposal with all options and measurements is
[kernel_reconsideration.md](../../kernel_reconsideration.md).

## Decision

1. **Triangles propose the topology, and exact surfaces confirm it.** The arrangement of triangles stays. This is what `Region2` does with
   curves: flatten, decide exactly, lift the result back.
2. **Surfaces that are the same become the same before anything is decided** (`boolean/shared.rs`). Surfaces that differ by less than `grid`
   get one set of numbers, and from there on only the numbers are compared. Cylinders and cones on one surface are divided along the same lines, whatever
   solid they come from, so a pin and its hole have the same triangles.
3. **A section takes its curves from the surfaces** (`geometry/trace.rs`, `boolean/section.rs`). Triangles say how a loop runs. Each run on a known surface
   becomes the line, circle or ellipse in which the plane cuts it, and ends where the neighbouring surfaces are.
4. **Films without thickness are closed** (`geometry/fold.rs`). They appear where rounding moves the two sides of a shared face apart. No vertex moves.
5. **A mesh stays a mesh.** No surface is invented for a file, a scan or photos.
6. **STEP comes after the B-rep**, in the phases below. Each one is useful alone and has a gate.

## Results

Release build, native, default `Tolerance`. The tests of `solid_exactness_tests.rs` keep the first four.

| Case | Right answer | Before | Now |
|---|---|---|---|
| Cylinder minus itself, turned by 0.02 rad | Nothing | 100 shells | Nothing |
| Pin turned inside its own hole, united with the plate | 1 shell, volume of the plate | Thin pieces | Right, also tilted |
| Section of a cylinder with a radius of 10 mm | 1 circle | 71 curves, 0.13% less area | 1 circle, exact radius |
| Oblique section of a cylinder | An ellipse | Lines | Ellipse, at most 4 curves |
| 20 holes in a plate, one boolean each | – | 7.6 s | 11.3 s |
| 200 sections of that plate | – | 0.76 s, 1,240,366 curves | 0.43 s, 4,800 curves |

## Limits

- A chain of booleans on round holes takes about half as long again, because surfaces are compared and films are closed in each step. Memory was not measured.
- Balls and rings (tori) that are turned against each other are still divided differently, and leave thin pieces.
- Sections of a cone or a torus at an angle, and all those of NURBS, stay lines between triangles, at most `fit` away.
- Surfaces that differ by more than `grid` count as different, however near they are.
- Corners are rounded after each operation, so a long recipe still starts each step from a rounded solid.
- The exact side of a point against a surface was planned for phase 1. Nothing needs it before the proofs of phase 4, so it belongs there.

## Plan

| Phase | Work | Gate |
|---|---|---|
| 3. B-rep as a view | Shells, faces, loops, edges and vertices in `topology`, made from the triangles; `faces`, `face_outline` and `sharp_lines` read them | Random solids satisfy the Euler–Poincaré formula |
| 4. Certified booleans | Exact side of a point; proofs that each edge and vertex is single and that nothing is missing; refine only where a proof fails | Near tangency is right or reported, never silently wrong |
| 5. B-rep as the truth | `Solid` stores it and makes triangles for a given tolerance | A long recipe keeps exact radii to the end, within the limits of time and memory of [0008](0008-performance.md) |
| 6. STEP | Round edges as cylinders and tori; write, then read STEP | A part written and read again is the same, and other programs open it |

## Alternatives

| Alternative | Why not |
|---|---|
| Stay with 0017 | Thin pieces between equal surfaces, and no edges for STEP |
| Exact B-rep with algebraic numbers | Three quadrics can meet in points of degree 8; tori and NURBS are worse |
| B-rep with a tolerance for each edge | Tolerances would decide the topology |
| STEP with faces of triangles only | Other programs could not edit it, which is the reason for STEP |

## References

- Q. Zhou, E. Grinspun, D. Zorin and A. Jacobson (2016), *Mesh arrangements for solid geometry*,
  [doi:10.1145/2897824.2925901](https://doi.org/10.1145/2897824.2925901)
- G. Taubin (1994), *Distance approximations for rasterizing implicit curves*,
  [doi:10.1145/174462.174531](https://doi.org/10.1145/174462.174531)
