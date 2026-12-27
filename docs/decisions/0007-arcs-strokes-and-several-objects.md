# 0007: arcs, walls of variable width and several objects

Status: accepted and implemented. Not tried on a printer yet: see "Printed tests" in the [roadmap](../../ROADMAP.md).
Date: 2026-12-23.

## Decision

1. **Sections of meshes get arcs, but no Béziers.** `Region2::with_arcs` replaces at least three sides by the longest arc
   within `arc_tolerance_mm` (0.025 mm by default, 0 turns it off). The Hausdorff distance has a closed formula, so it is
   proven, not sampled. The topology is resolved again afterwards.
2. **An arc that is almost straight stays straight.** Below a thousandth of the tolerance, only rounding bends it, and its
   centre would be too far away to calculate its ends.
3. **Where two walls do not fit, one bead of variable width follows the middle.** Its width is that of the place, down to
   `min_bead_width_mm`. The middle comes from the largest discs inside the region (`Region2::middle_lines`), and `Program`
   already allowed a width that changes along a curve.
4. **A document has any number of objects, and one plan prints all of them**, layer by layer at the same time. The sections
   of each layer are united before anything else is planned, so skirts, seams and travels need no special cases, and objects
   that overlap become one.
5. **One operation imports every format of models** (`import_model`). The content decides which one it is, not the name. The
   objects of a 3MF file keep their places relative to each other. `arrange_objects` puts all of them on shelves.
6. **A job refers to each file once.** An object of a job is a file and a position in it, so a 3MF file with ten objects is
   given once.
7. **The 3MF reader is small and strict about sizes.** It reads meshes, groups, transforms, units and the production
   extension, which Bambu Studio and others use. It ignores colours, materials and settings of other programs. The archive
   and the XML come from the crates `zip` and `quick-xml`, in pure Rust.
8. **There is no native spline output.** The machine gets lines and arcs only. *Replaced by
   [0021](0021-bezier-curves-for-printhor.md) for Printhor.*

## Reasons

- **Béziers in sections would not help.** The offset of an arc is an arc, while that of a Bézier is not a Bézier and must be
  approximated again for each wall. The output would lower them to arcs anyway.
- **`G5` and `G5.2` depend on the firmware and how it was compiled**, and a printer that does not know them would skip the
  movement. Arcs within `output` tolerance need few more commands. This can be reviewed if a machine needs splines, because
  `Program` keeps the curves until the end.

## Alternatives

| Alternative | Why not |
|---|---|
| The fewest arcs possible ([Maier 2014](https://doi.org/10.1016/j.cagd.2014.02.011)) | Much slower. Taking the longest arc each time gives at most a few more |
| Variable width for all walls ([Kuipers et al. 2020](https://doi.org/10.1016/j.cad.2020.102907)) | Better in places a little wider than two beads, but it needs an exact medial axis. Now only the narrow places vary |
| Printing the objects one after another | Fewer travels, but the head can hit what is already printed. It needs the collision tests of a later milestone |
| Best packing of the real outlines | The boxes of the objects are enough until beds are full |

## Consequences

- G-code of round parts is less than half as long, and slicing them is faster, because all later stages have fewer curves.
- `plan_object` is now `plan_objects`, and `import_stl` is `import_model`. Jobs that were saved before still open.
- Opening a file in the app adds it to the bed. Before, it replaced the part.
- Supports and settings are the same for all objects.
