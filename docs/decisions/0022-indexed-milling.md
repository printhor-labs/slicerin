# 0022: Milling several sides with rotary axes (3+2)

Status: accepted and implemented. Tested with simulations only; no real machine has run it.
Date: 2026-12-27.

## Decision

1. **The part is turned, and then stands still while the tool cuts** as on three axes. So the planner, the finish, the drill and the simulation of
   [0019](0019-lasers-and-milling-machines.md) work for each side. Continuous motion with five axes comes later.
2. **Machines:** a chuck about X (A), or a table that turns about Z (C) on a cradle about X (A) or Y (B). `RotaryTable` in `kernel::kinematics` has
   the forward and the inverse calculation, for axes in any direction. All axes must meet in one point. Heads that tilt came later ([0024](0024-heads-that-tilt.md)).
3. **The curves of a `Program` stay in the coordinates of the machine**, in which the tool is always vertical. `Event::Turn` turns the work below it.
   All checks (reach, speeds, gaps) stay as they are, and so does the G-code of three axes.
4. **The material after several sides is what lies below the surfaces of all of them.** Seen from each side, a cutter leaves a field of heights, and
   removing material only lowers it. The intersection is therefore exact, except for the distance between the lines. `Material` in `motion` follows
   it, for the planner and again for the verification. The adaptive distance field is only needed when a tool leans while it cuts.
5. **The program finds the sides.** The first one is up at the start. Then comes the side that reaches most of the surface that is still hidden
   (greedy set cover, Chvátal 1979), among the directions of the machine, of flat faces and of round holes. What no side reaches is a warning.
6. **The first side removes everything around the part**, so that the others are open. Each later side only mills where it finds material that no
   earlier one could see. Material where the cutter of an earlier side did not fit stays, as on three axes.
7. **A foot holds the part.** It is material between the part and the table or the chuck that is never milled, and the user cuts it off. The foot, the
   table and the chuck count as part for the verification, so no tool touches them.
8. **The work only turns while the tool is above everything that turns**: above a ball around the point where the axes meet. `motion::verify` refuses
   anything else. This needs more height than the smallest way out, but it is right for every machine and every order of the axes.
9. **The G-code has its origin where the axes meet.** Then no controller has to know the geometry of the machine. The angles are rounded to 0.001°
   first, and the part is planned with the rounded ones.
10. **The dialects of GRBL and Printhor turn.** The original GRBL refuses `A`; grblHAL and FluidNC have it. Printhor does not have rotary axes yet, and
    ignores the word, so the tool would hit the part. Since [0024](0024-heads-that-tilt.md) its program is written with a warning, and by USB it is only sent if the
    firmware announces the axes.

## Limits

- A wall that another side made is known up to about one and a half lines of the simulation (0.15 to 0.4 mm). What is nearer to the part than that is
  taken for the part.
- Each tool is taken only once: all sides are cleared, then drilled, then finished, and each phase begins at the side that is already up. This costs a
  few turns more, which take seconds, while a change by hand takes minutes. The finisher also meets less material, because all sides are open by then.
- The scene shows the material and the tool with a field of distances of its own (`Turned` and `Removal` in `engine/src/removal.rs`), with at most
  110 samples along the longest side. So an edge may look round by up to one of them. Colours for the difference from the part come from
  the distance to its surface at the same samples (`Wanted`), so what is within half of a sample counts as right.
- The path is stored around the part as it stands at first. While the user follows it, the scene turns the part as the machine does (`Turned::place`), so
  the tool only tilts if the head has that axis. `motion::verify` plans each turn with the limits of the rotary axes (`Slew`), so it is in the
  estimate, and the preview has it as a movement in which the tip goes around the part.
- The material must be centred on the table or the chuck.

## Alternatives

- **A field of distances for all sides** would also serve continuous motion, but it needs much more memory and time for the same decisions here.
- **`G68.2` and `G43.4`** let the controller calculate the turned coordinates. Small controllers do not have them.
- **The user chooses the sides.** This is more work for the user and for an AI client, and easy to get wrong. The largest number of sides can be set.
