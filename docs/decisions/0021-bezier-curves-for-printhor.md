# 0021: Bézier curves for Printhor

Status: accepted and implemented. Parts have been printed with Printhor, and its curved toolpaths validated.

It replaces point 8 of [0007](0007-arcs-strokes-and-several-objects.md) (no native spline output) and changes point 5 of
[0015](0015-languages-access-and-updates.md) (`G5` when arcs are on).

## Decision

1. **`bezier_curves` is a setting of the printer next to `arcs`**, off at first. Only the firmware Printhor gets `G5`; the others ignore the
   setting, so changing the firmware never makes a program that the controller does not know.
2. **The curves are fitted to the finished paths of the nozzle**, not to the sections. `Path2::with_beziers` runs at the end of the plan of a
   layer, after walls, infill, brim and supports exist. Sections and offsets still have only lines and arcs.
3. **Arcs of more than 45° stay**, because `G2` and `G3` are exact for them. Corners and straight sides stay too, and so do beads whose
   width changes, because each width belongs to a joint.
4. **Neighbouring curves share their direction at a joint**, unless there is a corner.
5. **The distance has a proven bound**: a bound of the Fréchet distance between chords of both paths, plus the error of the chords. The limit
   is `arc_tolerance_mm`. It counts for each step, so a wall may be twice as far from the sides of the model: once for the arcs of the
   section, and once for the curves.
6. **Lines of at most 5 µm between two movements are not written** while printing (`SLIVER` in `gcode/src/write.rs`). The next movement starts
   where the last one ended and takes their filament, and a curve after one of them gets a tolerance that is smaller by its length. Their
   direction and their flow were mostly rounding: a firmware braked as at a corner, and with pressure advance the extruder skipped steps.

## Reasons

- 0007 left Béziers out because their offsets are not Béziers. Fitting after the offsets avoids that.
- `gcode` already divided splines until the speed along their parameter is almost even, because Printhor spreads the filament over the parameter.

## Alternatives

| Alternative | Why not |
|---|---|
| Fitting the sections of the model | Each wall would approximate its offset again, with more pieces each time |
| Fitting in `gcode` | The preview, the estimated time and the verification would not see the real path |
| `G5` with Marlin | It depends on how the firmware was compiled (`BEZIER_CURVE_SUPPORT`) |
| Samples to measure the error | They prove nothing |

## Consequences

- `Settings` of the crate `gcode` has the new field `splines`, which no longer depends on `arcs`. Its next version is not compatible with 0.1.1.
- A job without the setting gives the same G-code as before.
