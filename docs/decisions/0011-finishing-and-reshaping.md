# 0011: Finishing and reshaping parts

Status: accepted and implemented.
Date: 2026-12-23.

Almost every useful part needs round edges, threads or letters, and existing models need changes of their surface.

## Decision

1. **Edges are chosen by geometry**: outer or inner, inside a box, along a direction. Numbers of edges would change whenever a
   dimension changes. `list_edges` shows what a choice finds.
2. **A finished edge is a boolean.** For each edge, the space between the edge and a rolling ball (or a flat cut) becomes a solid,
   which is removed from outer edges and added to inner ones. Inner edges come first.
3. **Threads have the ISO basic profile**, as a helicoid. The clearance moves the whole surface outwards or inwards.
4. **Letters are outlines** from the two fonts that the app already contains, so that a job gives the same part everywhere.
   A font from the system would differ between computers and is not available in the browser.
5. **An outline along a path** keeps its direction with frames of minimal rotation ([Wang et al. 2008](https://doi.org/10.1145/1330511.1330513)), and has mitred corners.
6. **Refinement moves new points to the estimated round surface** (after [Vlachos et al. 2001](https://doi.org/10.1145/364338.364387)) and keeps edges that are sharper
   than an angle. It is an estimate: the true form of a coarse model is not known.
7. **Simplification contracts sides** in the order of quadric errors ([Garland and Heckbert 1997](https://doi.org/10.1145/258734.258849)), but its limit is the distance to
   each original plane, in mm, because a user can understand that.
8. **Flattening moves points into the plane** and closes the area with one face. Cutting and filling with booleans was tried first:
   the walls of holes were then almost, but not exactly, in the same place twice, which was slow and left defects.
9. **Bending, twisting and tapering** follow [Barr (1984)](https://doi.org/10.1145/800031.808573), on triangles that are divided until they are close enough.

## Consequences

- Edges where more than three finished ones meet, or where faces are narrower than the radius, give an error that names the place.
- Changes of surfaces work on triangles. After them, a cylinder is no longer known to be one.
- Letters are limited to the characters of the two fonts, and an error names a missing one.
- The program contains both fonts for the engine too. Their licences allow it, and `epaint_default_fonts` includes the texts.
