# 0010: Making and changing parts

Status: accepted and implemented. Exact faces came with [0017](0017-exact-faces-and-work-away-from-the-page.md).
Date: 2026-12-23.

The most important purpose of the project is that an AI client can create, edit and manipulate models.

## Decision

1. **A part is a recipe**: named dimensions, and a flat list of named steps (`add`, `remove`, `intersect`, `cut`, `offset`,
   `hollow`, `fill`). A dimension is a number or a calculation such as `"width / 2"`. An AI client changes one step or one dimension by
   its name and sends nothing else.
2. **A model from a file is a recipe with one step**, so it can be drilled, cut and extended like any other. `combine_objects`
   puts the recipes of whole objects into steps, with their place on the bed.
3. **Every answer helps to notice mistakes.** Each step returns the volume that it added or removed, so a hole in the wrong
   place shows as zero. Errors name the step. `draw_objects` shows the part, and `check_object` looks for thin walls,
   overhangs, little contact with the bed, open surfaces and parts that do not fit.
4. **A job keeps the recipe, not the triangles.** Making it again gives the same bytes on every platform.
5. **Booleans of solids are our own exact arrangement**, after Zhou et al. (2016),
   [doi:10.1145/2897824.2925901](https://doi.org/10.1145/2897824.2925901), with the numbers of `kernel::numeric`. The first of
   several faces in one plane owns the area that they share, so they need no triangulation of their own. After the corners are rounded,
   a triangle with a corner at most `grid` away from its opposite side is removed by exchanging that side (`geometry/sliver.rs`).
6. **Offsets are Minkowski sums with a ball**, united with the same booleans.
7. **Lattices are implicit surfaces**, turned into triangles by marching tetrahedra, with a certified bound of the error.
8. **Quarter turns are exact.** `pi / 2` is not a finite number, and its cosine of 6e-17 would tilt faces that should share a plane.

## Alternatives

| Alternative | Why not |
|---|---|
| A tree of operations (CSG) | To change a leaf, a client must send or address nested parts. A list with names is shorter and reads like a description |
| A script language, like OpenSCAD | It needs an interpreter and limits against endless programs, and an edit is a change of text |
| The client sends triangles | Models of language place them badly, and nothing could be changed afterwards |
| Booleans with floating point, like Manifold | Faster, but rounding decides the topology, against decision 0001 |
| Plane-based booleans (EMBER) | Fast and exact, but its input is planes with limited integers, not the corners that we have |
| Keep the triangles that are only a line after rounding | They cross their neighbours, so each boolean of a chain divides them again. Ten unions of balls with 14,640 triangles each left 21,493 of them, and the tenth took 28 s instead of 0.3 s |
| Remove those by cutting the mesh with planes (Botsch and Kobbelt, 2001) | It also divides triangles far away, and an exchange is enough for corners that are already on the side |
| Dual contouring for lattices | It keeps sharp edges, which these surfaces do not have, and can cross itself |

## Consequences

- Created parts are meshes at most `fit` away from the true shape. Sections recover arcs from them as for any STL. Solids know
  their exact faces since [0017](0017-exact-faces-and-work-away-from-the-page.md), but sections do not use them yet.
- Exact booleans are slower than rounded ones.
- Edges, threads, letters and changes of surfaces came later: see [0011](0011-finishing-and-reshaping.md).
