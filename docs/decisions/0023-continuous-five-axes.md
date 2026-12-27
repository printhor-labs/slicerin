# 0023: Continuous motion with five axes

Status: accepted and implemented.
Date: 2026-12-27.

## Decision

1. **A tool is a set of convex bodies around its axis** (`ToolBody`): the part that cuts, the shaft and the holder. The signed distance from each one is
   exact, so it is a convex function that never changes faster than the place. All bounds below follow from these two facts.
2. **Collisions are decided between positions, not only at them** (`Obstacles::first_contact`). The distance says how far the tool can certainly go before
   the next look (conservative advancement, Tang, Kim and Manocha 2009). The triangles of the part, the table and the chuck are used themselves, without
   a grid, so the accuracy does not depend on one.
3. **The material is a signed distance field with samples only near the surface** (`MaterialField`), in cubes of 8 × 8 × 8. Cutting takes the larger one of the
   old value and the negative distance of the tool. Three axes and 3+2 keep the field of heights of [0019](0019-lasers-and-milling-machines.md) and
   [0022](0022-indexed-milling.md), which is faster and more exact there.
4. **All axes move linearly together, as a controller moves them** (`TableMotion`). Seen from the work, the tip then leaves the straight line. `deviation` bounds this
   from the turning and the distance to the axes, and the planner divides a path until the bound is within the tolerance.
5. **The certified swept volume is a union of positions.** They are so close that no point of the tool moves by more than a given spacing, so what is still
   there of the swept volume is less than half of it deep. Nothing is removed that the tool does not touch.

6. **`Step::Lean` moves all axes at once** and holds the `TableMotion` itself, so the plan, the simulation, the preview and the G-code cannot differ. After the
   first one only such steps may move, because the side that is up is no longer known.
7. **The finish goes around the part, level by level.** The centre of the ball is where the distance to the part is its radius, which also works below an
   overhang. On each line the tool leans by the same angle from the axis of the table: the cradle stands still and the singular position is never crossed. The first
   angle without contact is used; the direction is smoothed over the radius of the ball. Where the sides left more than the ball can take, farther lines come first.
8. **Surfaces that are almost level get parallel lines** across X, because the levels of 7 are too far apart there (below 4°), and so do surfaces that look down.
   On each line the tool keeps one of 8 directions; what is not free gets another one. A chuck cannot lean the tool enough for this.
9. **A neck stands between the foot and the part** with this finish: 0.1 mm narrower than the part at its lower end, and as high as the radius of the ball.
   Without it, the ball could not reach the lower edge next to the flat foot.
10. **The G-code gives the time of each movement** (`G93`), because the meaning of a speed in degrees and millimetres differs between controllers.

## Consequences

- The planner and `motion::verify` calculate the contacts independently. The planner is stricter (0.02 mm instead of 0.05 mm), so a plan is seldom refused.
- The planner compares the holder with the material before the finish, which never becomes more. So it may leave out a place that could be reached later, and says so
  (`unfinished_surface`).
- The spindle above the holder is a cylinder (`Nose`) and part of the tool for all contacts. Its size is a setting, and without it nothing is checked there.
- Not covered: the end of a part in a chuck, and the frame of the machine. Heads that tilt are in [0024](0024-heads-that-tilt.md).
- Printhor has no rotary axes yet; see 0024. **No real machine has run one yet.**

## Alternatives

- **An octree of distances** (Frisken et al. 2000), as [0001](0001-exact-kernel-and-services.md) names it. Two levels of a grid (Museth 2013) save the same memory next to a
  surface, and a sample is found without a search.
- **The exact surface of the swept volume** (Lee and Nestler 2011) gives triangles that must then be subtracted from the stock with exact booleans, thousands of times.
- **Checking only positions** at small distances is simple, but it proves nothing about what lies between them.

- **Lead and tilt chosen at each place** lets both axes turn all the time, which small tables do slowly and with play. One angle for each line is easier to prove free.
- **A speed for the tip (`G43.4`, RTCP)** would be independent of the origin, but few controllers of small machines have it.

## Measured

On the computer of the project owner, native, one thread, all of planning, simulation and writing: 15 s for a spool of 24 mm (2.6 m of finish), and 62 s for a
wavy vase of 60 mm with 11712 triangles (18 m of finish, ball of 6 mm, 113,000 lines). Two changes made the contacts about ten times faster than at first: the speed of
the tip is bounded by its way as seen from the work, and the distances at both ends of a movement bound everything in between.
