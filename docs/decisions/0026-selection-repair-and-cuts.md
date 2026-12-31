# 0026: The selection decides what can be done

Status: accepted and implemented.

## Decision

1. **The session has one selection**: a hole, a surface, a ring, a loop or the defects of an object (`Select`, `GetSelection`, `ClearSelection`).
   It belongs to `engine`, so whatever shares the session sees the same: the page, its chat and its WebMCP tools. It is not in the document and cannot be undone.
2. **A selection is geometry, not numbers of triangles.** It remembers the point and the angle, and an operation finds the place again. An object that
   changes its form loses its selection.
   - A **surface** ends at edges that are sharper than an angle.
   - A **loop** is the border of a surface that is nearest to the point.
   - A **ring** is a surface that goes around. Where none does, as on a box, it is the faces around the axis along the nearest edge.
   - A **hole** is what a flat cap would close, and also a cavity inside a closed solid. `ListHoles` finds those that nobody can click.
   - **Windows and doors** are holes too (`morphology/passage.rs`), although a cover over one does not close the room behind it. They are found by
     the edge of the mouth alone: convex, clockwise around the opening, closed or ending at a floor on both sides. They are as deep as the thinnest side of
     the wall around them. A notch in an outer edge is no door.
   - A click also gives the place of the eye (`from_mm`), because nothing is behind a window. The first mouth on that line counts.
3. **One operation edits the selection** (`EditSelection`), and the selection lists the actions that it allows: fill, make a plug with a clearance (0 at first),
   repair, move, flatten, smooth, round and chamfer. Each is an ordinary step of a recipe.
4. **Repair changes only what is wrong** (`morphology/repair.rs`): it divides edges and corners that are not manifold, closes holes and turns
   parts that face the wrong way.
5. **Filling never makes a surface worse.** A simple hole gets covers instead of its walls, without a boolean. A window or a door needs a union, which
   also finds places far away where a file touches itself; the parts are moved apart there. If defects would remain that were not there before, it
   is an error. With `simplify`, vertices of the filling within flat areas and on straight edges disappear (`Solid::without_spare_vertices`), and that
   result is only taken if it has no more defects.
6. **A cut has a plane or a box** (`CutObject`) and keeps the inside, the outside or both, each as an object. `CutTool::outline` gives the lines
   where it meets the object. It is only for drawing and decides nothing.
7. **The page has three contexts, and shows one at a time**:
   - The **whole part**: name, position, orientation, dimensions, export.
   - A **detail**: what is selected and only its actions.
   - A **cut**: the tool, how it moves, and what remains.

   Buttons over the scene choose what a click selects, and the cut is beside them. `Enter` and `Escape` leave “Lay on a face”. `Escape` leads back to the whole part. The parts are a list, and look different from the buttons that act on all of them.
8. **A cut moves in the scene** by arrows along the axes, or freely by its middle. The user can allow a single axis. Fields do the same without a pointer.
9. **Suggested sizes fit the part**: a radius or chamfer starts at a tenth of the shortest side of the selection, at most 1 mm.

## Alternatives

| Alternative | Why not |
|---|---|
| All tools in one page, some of them disabled | It was the first version. Nobody could tell what a button acts on |
| Selection of single triangles | Useless after the next change, and an assistant cannot name them |
| A menu at the pointer | Not reachable by keyboard, screen reader or finger |

## Consequences

- A new action needs an entry in `EditSelection` and appears wherever its kind of selection does.
- `slicerin-mcp` is a program of its own with its own session. It has the same operations, but does not see what is selected in the page.
- Round edges accept the faceted round faces of files, whose sections differ more than those of our own solids (`edge_finish.rs`).
- Tried with a model of the 3DBenchy (225,154 triangles): both doors and both windows of the cabin are found, filled without defects, and get a part
  that fits. Natively, a simple hole is filled in 0.2 s (14 s with a union), and a window in 15 s.
- The end of the filling inside a room is flat where the wall does not say where it ends.
- Larger models are not measured.
