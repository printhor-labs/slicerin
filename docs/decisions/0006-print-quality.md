# 0006: print quality

Status: accepted and implemented. Not tried on a printer yet: see "Printed tests" in the [roadmap](../../ROADMAP.md).
Date: 2026-12-23.

## Decision

1. **A seam has a cost, and the cheapest corner gets it.** The cost is how visible the corner is, plus the distance to the
   seams of the layer below. Corners that go into the part hide a seam best. A wall can also start at the back (`aligned`) or
   as near as possible (`nearest`).
2. **A layer that is too short gets a common limit of speed.** The fastest beads change first, so the outer wall keeps its
   speed as long as possible. The time to accelerate is not counted, which only makes a layer slower than requested. If the
   lowest speed is not slow enough, there is a warning.
3. **A travel that would cross a wall goes around it, inside the same island**, without pulling the filament back, if that is
   at most `max_detour_mm` longer. The way follows the edge of the inside and is then shortened. Otherwise the filament is
   pulled back and the nozzle goes straight.
4. **Bridges are solid areas over the air.** Their lines go in the direction in which most of them rest on both ends. The
   parts of walls over the air are printed slowly.
5. **Supports are the projection of what hangs**, down to the bed or to the part, with gaps on all sides. They are off by
   default, and a part of a layer that starts in the air is reported if they are off.
6. **A gyroid is evaluated, not traced.** At a fixed height, one coordinate follows from the other one, so its curves need no
   grid and are the same on every platform.
7. **What is removed afterwards has its own roles** (`Skirt`, `Brim`, `Support`), so the volume of the part can be checked
   without it.
8. **Klipper is a dialect** of the G-code writer. It only differs in how it waits for a temperature.

All decisions about what is inside or outside use `Outline` in `kernel::distance`, which divides paths where they cross
the edge of a region and finds ways around it.

## Alternatives

| Alternative | Why not now |
|---|---|
| Shortest ways with a visibility graph ([Lozano-Pérez and Wesley 1979](https://doi.org/10.1145/359156.359164)) | Quadratic in the corners of a section, which can be thousands. Following the edge is linear, and the result is only sometimes longer |
| Supports as trees ([Vanek et al. 2014](https://doi.org/10.1111/cgf.12437)) | Less material and easier to remove, but they need collision tests for every branch |
| Pausing instead of printing slowly | The hot nozzle stays on the part and leaks |
| A gyroid with marching squares | Needs a grid for each layer, and its accuracy depends on it |

## Consequences

- The seam, the travels and the speeds of small layers change the G-code of all parts.
- Small parts take longer: the default is at least 8 s for each layer.
- The lines that connect the infill along the walls are not part of its density, so a small area gets more material than
  requested.
- Supports have no dense layers below the part, so the surface that rests on them will be rough.
- Nothing about the default values has been measured on a printer: angles, gaps and speeds are usual ones.
