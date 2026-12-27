# 0024: Heads that tilt

Status: accepted and implemented. Tested with simulations only; no real machine has run it.
Date: 2026-12-28.

The project owner plans to have a mill with a head that tilts, with the firmware Printhor. Its axes are not chosen yet, so the model is general.

## Decision

1. **A head that tilts is planned as a table that turns the other way.** In a frame that tilts with the head the tool always points along Z, and the work turns below it. So sides,
   contacts, material, preview and the finish `leaning` of [0022](0022-indexed-milling.md) and [0023](0023-continuous-five-axes.md) are the same for all machines.
2. **Only the linear axes differ** (`TiltingHead` in `kernel::kinematics`). They carry the pivot, so they are at `p + l (T z - z)` for a tip at `p`, with the tilt `T` and the distance
   `l` from the pivot to the tip. This is the form of She and Lee (2000) for general machines. With the head upright they show the place of the tip.
3. **Three places for the axes** (`rotary.place`): all under the work; the first one (A or B) in the head and C in the table; both in the head. A head with one axis alone is
   refused, because it does not reach all around.
4. **Bounds, not samples.** The linear axes go straight on, and the tip does not. `TableMotion::deviation` and `rate` have terms for the pivot, so the division of paths, the contacts
   between positions and the certificate of the speeds stay valid. A property test compares them with the real way.
5. **The head turns in small steps**, so that the tip keeps its place within the output tolerance and never comes lower than the plan says.
6. **Speeds on a tilted side** are those that no axis of the machine exceeds (`Turn::limits`): a movement along the tool may need X and Z at once.
7. **Tools are only changed with the head upright.** Their length is measured and added along Z. `motion::verify` refuses anything else.
8. **The origin is on the table** at its axis, or below the middle of the material. The angles in the G-code are those of the head, positive counter-clockwise.
9. **Slicerin calculates the pivot, not the controller.** So a firmware only has to move its axes together. It depends on the measured `pivot_mm` and the length of each tool.
10. **Arcs become lines while the head is tilted**, because `G2` and `G3` are in the XY plane.
11. **The dialect of Printhor has rotary axes now**, before its firmware does. The firmware ignores unknown words, so by USB a program is refused without `Cap:ROTARY_AXES`,
    and the text and the page warn about files.

12. **The part above the pivot, which does not tilt, is an upright cylinder** (`Ram`). A table under such a head only turns about Z, so the ram is also vertical seen from the
    work, and the field of heights of the stock is enough to compare them. It is compared with the material as it was at the start, so a contact is never missed, but one with
    material that is gone by then is reported too. The planner leaves out the sides and the directions of the tool that need such a place.

## Consequences

- A test calculates the place of the tip from the G-code with formulas of its own, for sides and for a waist, and compares it with the preview (within 0.02 mm).
- The machine needs much more room than with a table: to tilt by 90°, the pivot goes sideways and down by its distance to the tip. The planner calculates it and says what is missing.
- An error `e` of the pivot moves the tip by up to `1.4 e` at 90°, and nothing notices it. The user must measure it.
- The frame of the machine is not checked. The ram and the wide part of the spindle are only checked if their sizes are in the settings.

## Alternatives

- **RTCP in the controller** (`G43.4`) would make the G-code independent of the pivot and the tools. Printhor plans it (C4.3 of its roadmap); then it can become a choice.
- **A second planner in the coordinates of the machine** would repeat everything for a tool that leans, with fields of heights that only exist along Z.
