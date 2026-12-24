# 0001: exact kernel, hybrid solids and services

Status: accepted. Date: 2026-12-22. Implemented: exact numbers, points, planes and rotations, the exact arrangement of
`Region2`, and certified bounds of its crossings and offsets. Pending: points 2, 5, 6 and 7.

## Decision

1. **Numbers.** Geometric decisions are made with exact predicates and exact constructions, computed lazily. This is the
   model known as EPECK. It is a new implementation in the module `numeric` of the crate `kernel`, in pure Rust. CGAL is
   not used, neither linked nor ported.
2. **Solids** are hybrid: one topology whose faces are either analytic surfaces (B-rep) or triangles (mesh).
3. **Offsets** are Minkowski sums.
4. **Predicates** are adaptive: they do only as much work as each case needs.
5. **Simulation** of material removal uses an adaptive signed distance field.
6. **Motion planning** respects the limits of the machine and certifies its deviation from the tolerance.
7. **Services.** `engine` is a set of related services over common models, designed from the start to be exposed through
   MCP, both to build objects and to operate the program.

Decision [0002](0002-kernel-modules.md) says in which module of the kernel each part belongs. The
[architecture](../ARCHITECTURE.md) describes the resulting design, and milestone 3b of the [roadmap](../../ROADMAP.md)
starts the work.

## Numbers

### What exact means here

A value is stored as an `f64` interval that contains it, together with the operations that produced it. A predicate
first looks at the interval. Only if its sign is not certain does it compute the exact rational value.

| Tier | Used for | Guarantee |
|---|---|---|
| `f64` | Input, output, storage, display. Every finite `f64` is an exact rational | Exact as input |
| Interval of `f64` | The first attempt of every decision, and error bounds | Always contains the true value |
| Rational | Decisions that the interval cannot settle | Exact |

Rationals are closed under `+ - × ÷`, which covers points, lines, planes, triangles and their intersections. They are
**not** closed under roots and trigonometry, so some things cannot be exact in this model:

| Case | What is done |
|---|---|
| Rotations | A quaternion with rational components, not normalised: `v ↦ q v q* / (q q*)` needs no root, so it is exact. A given angle is rounded once, when the quaternion is created. In the plane, the same with a complex number |
| Intersections of lines and circles | They have the form `a + b√c`. They can be compared exactly without computing the root. Added when measurements show the need |
| Offsets of slanted lines, arcs as Béziers | Certified approximation: the result carries a bound of its error |
| Intersections of Béziers and NURBS | Algebraic numbers of high degree. The parameter is isolated in an interval in which the crossing is proven to be unique |

An approximation may move a boundary within its tolerance. It must never decide on which side something is.

### Measurements

Time of one orientation test of three points with random coordinates, on the development machine (Apple silicon, Node
26). The rational column includes only the exact computation, without reusing anything.

| Arithmetic | Native | wasm |
|---|---|---|
| `f64`, not robust | 1.5 ns | 3.4 ns |
| Adaptive predicate (`robust`), exact for `f64` input | 2.3 ns | 7.9 ns |
| `f64` interval | 13 ns | 18 ns |
| `rust_decimal` | 15 ns | 21 ns |
| Rational (`dashu-ratio`) | 905 ns | 1661 ns |

Rationals are about 70 to 90 times slower than intervals, so the design depends on needing them rarely. How often that
happens with real models has not been measured, and is part of milestone 3b.

### Result

The arrangement of segments was implemented and compared with `i_overlay`, on the same machine. The test `speed` of `kernel` repeats the
measurement.

| Case | Edges | Exact, wasm | `i_overlay`, wasm | Ratio | Ratio, native |
|---|---|---|---|---|---|
| Union of two parts that cross | 12 360 | 8.4 ms | 3.5 ms | 2.4 | 2.3 |
| Union of a part with itself | 12 360 | 4.2 ms | 1.4 ms | 3.0 | 2.9 |
| Offset outwards by 0.4 mm | 54 600 | 16 ms | 11 ms | 1.5 | 1.5 |
| Offset inwards by 0.4 mm | 55 020 | 19 ms | 20 ms | 0.95 | 0.89 |
| Offset inwards by 5 mm | 114 660 | 2.1 s | 12.9 s | 0.16 | 0.19 |

- **Exact numbers are almost never needed.** They settled 31 of 76 million decisions about crossings in the largest case, and none in these. The adaptive
  predicate handles the decisions about ends of segments.
- **Memory** is similar: between 10% less and 35% more in most cases, 471 MB instead of 583 MB in the last one.
- **The last case is slow with both.** The strips of a wide offset cross each other millions of times. Reducing those crossings is a task for
  milestone 9.

Two choices made this possible:

- A whole construction, such as a crossing, is one lazy calculation. Recording each sum and product separately would take more memory
  and time.
- The fractions are not reduced after each operation, and coordinates are whole numbers of grid steps. Together they cut the time of an exact
  crossing followed by an orientation test from 4.7 µs to 0.9 µs.

**Certified bounds.** They were measured with random curves of the four types and with the tests of regions.

- The bound of an offset is about twice its real error, and at most about three times in 99% of the parts. It was never below the
  real error in 58 622 parts.
- Checking five samples, as before, accepted 2 parts of 9336 whose error was slightly above the tolerance.
- The proof takes about 10 µs per part, and the approximation has about 20% more parts. Natively, an offset inwards by 0.4 mm of a
  boundary with 60 waves takes 27 ms instead of 17 ms. With 600 waves it is not slower: 2.1 s instead of 2.6 s. The time then depends on how
  the strips cross, and the parts are different.
- Of the crossings at more than 0.1 rad, 99% are proven. The others looked at are close to a second meeting of the same curves.

### Alternatives

| Option | Why not |
|---|---|
| CGAL | Excluded by requirement: pure Rust only |
| `rust_decimal` as the numeric base | Not fixed-point: its scale floats and results are rounded to 96 bits, so `1/3 × 3 ≠ 1`. Without exact division there are no exact constructions. Its square root takes about 1 µs |
| Integer grid (`i64`/`i128`) | The fastest exact predicates, but every intersection is rounded to the grid, which can change the topology |
| `hyperreal`, `nacre-exact`, `neco-geometry-foundation` | Closest in purpose, but all are from 2026 and little used. Too young to be the base of everything; worth reviewing again, and useful as a comparison |
| `malachite-q` | Good rationals, but under LGPL |
| Indirect predicates (Attene 2020) | Faster than lazy numbers for a fixed set of constructions, but each needs its own derivation. A later optimisation inside `numeric` |

`dashu-ratio` supplies the big rationals: pure Rust, MIT or Apache-2.0, widely used, and it compiles for wasm. It stays
private to `numeric`, so it can be replaced.

## Consequences

- `kernel` keeps its public types and tests. What changes is how it decides. `Region2` moves from `i_overlay`'s integer
  grid to an exact arrangement of the chords. `i_overlay` remains until that passes the same tests, and then only as a
  reference in tests.
- The `grid` tolerance only applies to the ends of the chords, before anything is decided. It makes ends that should coincide do so.
  Crossings are no longer rounded to it.
- Sectioning a mesh is exact from the first version, so vertices and edges on the plane are ordinary cases.
- The offset of `Region2` is already the Minkowski sum with a disc. What is missing is an exact arrangement and a
  certified bound.
- Minkowski sums of general polyhedra are costly. In space, convex pieces are used where possible, and the distance
  field where a certified approximation is enough.
- Firmware such as Marlin or Klipper plans its own acceleration. For those machines, the certificate covers the path and the
  requested speeds, not what the firmware does with them.
- Most of the risk is in speed and memory. Milestone 3b therefore ends with measurements, and slicing does not start before.

## References

- C. K. Yap (1997), *Towards exact geometric computation*,
  [doi:10.1016/0925-7721(95)00040-2](https://doi.org/10.1016/0925-7721(95)00040-2)
- S. Pion and A. Fabri (2011), *A generic lazy evaluation scheme for exact geometric computations*,
  [doi:10.1016/j.scico.2010.09.003](https://doi.org/10.1016/j.scico.2010.09.003)
- H. Brönnimann, C. Burnikel and S. Pion (2001), *Interval arithmetic yields efficient dynamic filters for computational
  geometry*, [doi:10.1016/S0166-218X(00)00231-6](https://doi.org/10.1016/S0166-218X(00)00231-6)
- J. R. Shewchuk (1997), *Adaptive Precision Floating-Point Arithmetic and Fast Robust Geometric Predicates*,
  [doi:10.1007/PL00009321](https://doi.org/10.1007/PL00009321)
- M. Attene (2020), *Indirect Predicates for Geometric Constructions*,
  [doi:10.1016/j.cad.2020.102856](https://doi.org/10.1016/j.cad.2020.102856)
- Q. Zhou, E. Grinspun, D. Zorin and A. Jacobson (2016), *Mesh arrangements for solid geometry*,
  [doi:10.1145/2897824.2925901](https://doi.org/10.1145/2897824.2925901)
- R. Wein (2007), *Exact and approximate construction of offset polygons*,
  [doi:10.1016/j.cad.2007.01.010](https://doi.org/10.1016/j.cad.2007.01.010)
- P. Hachenberger (2008), *Exact Minkowksi Sums of Polyhedra and Exact and Efficient Decomposition of Polyhedra into
  Convex Pieces*, [doi:10.1007/s00453-008-9219-6](https://doi.org/10.1007/s00453-008-9219-6)
- S. F. Frisken, R. N. Perry, A. P. Rockwood and T. R. Jones (2000), *Adaptively sampled distance fields*,
  [doi:10.1145/344779.344899](https://doi.org/10.1145/344779.344899)
- H. Pham and Q.-C. Pham (2018), *A New Approach to Time-Optimal Path Parameterization Based on Reachability Analysis*,
  [doi:10.1109/TRO.2018.2819195](https://doi.org/10.1109/TRO.2018.2819195)
- [Interval arithmetic](https://en.wikipedia.org/wiki/Interval_arithmetic),
  [Boundary representation](https://en.wikipedia.org/wiki/Boundary_representation),
  [Quaternions and spatial rotation](https://en.wikipedia.org/wiki/Quaternions_and_spatial_rotation)
