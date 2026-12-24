# 0004: planning a print, and the services of `engine`

Status: accepted and implemented. [0007](0007-arcs-strokes-and-several-objects.md) added several objects.
Date: 2026-12-22.

## Decision

1. **The distance between beads comes from their volume.** Neighbours are `w - h (1 - π / 4)` apart, so their material is
   exactly that of the layer. The outer wall is the exception: its side touches the outline, so the part has its nominal
   size, and the corners beside its round side stay empty.
2. **Every wall is an offset of the section**, not of the previous wall, so approximations do not add up. Inner walls are
   morphological openings: they only exist where both sides fit.
3. **Solid infill adapts the distance of its lines** to fit a whole number of them in each part, and the width of the beads
   with it. Sparse infill has fixed positions, so the lines of different layers rest on each other.
4. **Retraction and homing are events of `Program`.** Their lengths and speeds belong to `gcode`, as filament does.
   `verify` rejects depositing while the filament is retracted.
5. **`Monitor` is in `cam`**, the lowest crate that all processes share. It receives progress, diagnostics and stages, and
   answers whether to stop.
6. **An operation of `engine` is a type** that implements `Operation`: the request, its response, its name and its declared
   effects. `catalogue` lists all of them with JSON Schemas derived from the types.
7. **The history keeps each command with the document before it.** Undoing restores that document; redoing applies the
   command again. Models are shared, so a document is small.
8. **A job file refers to its models** by name, size and checksum, and has all settings. Only the latest plan is kept in
   memory.
9. **Golden files are compared by an ordinary test** in the crate `tests`, natively and in wasm. The same file for both also
   proves that they give the same bytes.

## Alternatives

| Alternative | Why not |
|---|---|
| Beads of variable width ([Kuipers et al. 2020](https://doi.org/10.1016/j.cad.2020.102907)) | Best for thin parts. `Program` already allows it; done in [0007](0007-arcs-strokes-and-several-objects.md) for narrow places |
| Undoing with an inverse for each command | More code, and every new command could get it wrong |
| An enum of all operations | Every response would need an enum as well, and callers would have to unpack it |
| `insta` for the golden files | It reads files, which tests in wasm cannot do |
| A cryptographic checksum in the job | It only has to find mistakes; a dependency for that is not justified |

## Consequences

- With 100 % infill, the volume is 0.3 % below that of a 20 mm cube and of the plate in `fixtures`, and 1 % below that of the
  smaller step. The tests allow from -3 % to +1 %.
- Places narrower than two beads get too much material, and gaps narrower than two beads may remain between inner walls.
  Places narrower than one bead are left out and reported.
- There were no supports, bridges or minimum time for each layer, and the seam was wherever the nozzle arrived, until
  [0006](0006-print-quality.md).
- An operation cannot be chosen by its name at run time. The server of milestone 13 needs that and will add it.
