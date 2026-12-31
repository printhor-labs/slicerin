# 0029: Supports touch what they hold up and stand on something

Status: accepted and implemented; not yet validated by printing in this form.

## Decision

1. **The choice is a list of points** on the overhangs, in the coordinates of the recipe, and belongs to the object. Numbers of triangles change whenever the
   part is made again. Without a choice, the setting `supports` decides for all of them.
2. **A bridge is an overhang with a direction in which nearly every line across it has both ends on something** (`Overhang::span`). With `support_skip_bridges`,
   those of up to 30 mm are left out when all are marked at once. It is an estimate from 12 directions and 40 lines in each, so a click decides otherwise.
3. **The gap above the supports is a height in mm** (`support_air_mm`), not a number of layers, and zero at first. With layers of 0.4 mm, one empty layer
   was so high that nothing touched. A gap lower than a layer makes the highest bead thinner.
4. **Supports go on up until they touch** (`Supporting::fill_up`). Below a slope a support is beside the wall of its own layer, so it only touches the edge
   of the bead for which it was made. Where the part is at most three layers higher and a bead fits, it goes on.
5. **What stands on nothing is cut off** from the lowest layer up, and everything that only it would hold, with the warning `LooseSupport`.
6. **Branches** find their way like a robot in its space of configurations: from the bed up, the places from which the bed can be reached are calculated, and a
   branch never leaves them. Without a way to the bed it stands on a wide place of the part. They are hollow, but filled with lines from wall to wall
   where they become thin, because rings would hang in the hollow layer below.
7. **Sheets have a closed wall and straight lines without connections**, always in the same place, so that each bead lies on another one.
8. **Ties are optional**: at regular heights a line goes from each support to the nearest place of the outline, at most 15 mm away, printed last in its layer.

## Alternatives

| Alternative | Why not |
|---|---|
| Painting supports on triangles | It is lost when the part changes, and an assistant cannot do it |
| Branches made by joining tips greedily, without knowing where the bed can be reached | Some end in the air and have to be removed |
| No supports beside walls | A slope is always beside its wall, so it would hang |

## Measurements

The beads of the preview are measured, not the plan (`tests/supporting.rs`): the part of the beads over the air with a support right below, and those of supports
with nothing below.

| Model | Lines | Branches |
|---|---|---|
| A figure of 80 mm with many slopes, layers of 0.2 mm | 97 %, 4 pieces of 31,821 loose | 73 % right above and 95 % at most 1.5 mm beside, none loose |
| A ball of 24 mm on a leg | | 99.7 %, none loose; 75 % without point 4 |

## Consequences

- With a gap of zero, supports may be harder to remove. Only a print can tell which gap is best for a material.
- Between two branches, about 2 mm of a bead are free.
- Engraved text on the bottom of a part is too low for supports, and is mostly a bridge.
- Sheets take much longer to print than branches.

## References

- R. Schmidt and N. Umetani (2014), *Branching support structures for 3D printing*,
  [doi:10.1145/2619195.2656293](https://doi.org/10.1145/2619195.2656293)
- J. Vanek, J. A. G. Galicia and B. Benes (2014), *Clever Support: Efficient Support Structure Generation for Digital Fabrication*,
  [doi:10.1111/cgf.12437](https://doi.org/10.1111/cgf.12437)
