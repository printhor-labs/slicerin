# 0013: point clouds and exported models

Status: accepted and implemented. The project owner asked for milestone 15 before cutting and milling, and for a way to export
imported and changed models.

## Decision

1. **A scan is a shape of a recipe.** `Shape::Scan` names its files and says how to make a surface of them: unit, scale, detail, and how the
   scans join. The result is an ordinary solid, so every other step also works on it, an AI client changes a value and gets the part
   again, and the job file repeats everything from the original points. No later stage knows that a part was scanned.
2. **`reconstruct` works in four steps**: clean, align, orient, and find the surface. It knows nothing about files or recipes.
3. **The surface is that of screened Poisson reconstruction** ([Kazhdan and Hoppe 2013](https://doi.org/10.1145/2487228.2487237)): a function that is positive inside, whose gradient
   follows the directions of the points. We solve it with finite differences on blocks of 8 x 8 x 8 cells that are fine only near the
   points, from coarse to fine, and follow it with marching tetrahedra. The result is always closed. Its corners lie on a
   smooth function through the grid (a quadratic B-spline), because on the values between the nodes the grid was visible as waves.
4. **Directions** come from the file, if it has them. Otherwise they come from the nearest points, a spanning tree makes them agree, and
   a coarse solution of the same equation corrects what is still wrong, as in iPSR ([Hou et al. 2022](https://doi.org/10.1145/3528223.3530096)).
5. **Scans are aligned twice**: each one on those that have their place, the best fitting one first, and then each one on all others. They need
   no first position if the object turned by at most about 45° between scans that follow each other. Points at the edge of a view do not
   attract others. Scans that overlap by less than a quarter are refused with an explanation.
6. **The report tells measured from guessed**: the distance from the points to the surface, the noise, how each scan was aligned, the
   part of the area without points, and where the largest gaps are.
7. **It never runs on the thread of the interface.** A session of a host with workers answers `NeedsScan`. The host calculates the
   surface in a worker, gives it to the session, and repeats the operation. The other hosts calculate it in place.
8. **Models are exported as 3MF or STL.** 3MF is the recommended one: it is an open standard, and keeps the unit, the names, several parts and
   the exact coordinates. STL is for programs that read nothing else.

## Why not a newer method

| Method | Why not |
|---|---|
| Neural networks | They need a trained model and much more memory. Learned methods give better surfaces when the scans are like those of the training, but traditional ones cope better with the defects of real scans: *A Survey and Benchmark of Automatic Surface Reconstruction from Point Clouds* (2023), [doi:10.48550/arXiv.2301.13656](https://doi.org/10.48550/arXiv.2301.13656) |
| Winding numbers of points without directions: *Fast and Globally Consistent Normal Orientation based on the Winding Number Normal Consistency* (2024), [doi:10.48550/arXiv.2405.16634](https://doi.org/10.48550/arXiv.2405.16634) | Its advantage is finding directions, where we only need a correction. It adds a sum over all points for each step |
| Smooth winding numbers with optimised directions and weights: *Joint Orientation and Weight Optimization for Robust Watertight Surface Reconstruction via Dirichlet-Regularized Winding Fields* (2026), [doi:10.48550/arXiv.2602.13801](https://doi.org/10.48550/arXiv.2602.13801) | Promising for clouds with noise and uneven density, but very recent |
| Joining the points with triangles (ball pivoting, Delaunay) | The noise stays in the surface, and gaps stay open |

We found no measurements that compare all of these. The step that finds the surface is separate, so another one can replace it.

## Results

Measured distances between the original and the result, for solids of about 40 mm with 8000 points (`crates/reconstruct/src/tests.rs`). `d`
is the detail and `n` the noise:

| Part of the surface | Distance at most |
|---|---|
| Half | 0.05 d + 0.35 n |
| 99 % | 0.5 d + n |
| All | d + n |

**A real object**: the ten original scans of the [Stanford bunny](https://graphics.stanford.edu/data/3Dscanrep/), 362,272 points, starting
from the positions that come with them. The result is closed, one piece, 156 mm high, with 73,704 triangles and a detail of 0.78 mm. The corners of
the surface that Stanford made from the same scans are at 0.16 mm (half of them) and 0.37 mm (99 %) from ours. 0.6 % of the area is
guessed, mostly the base. The files are not in the repository, because their licence does not allow commercial use.

Six of these scans without any position, as somebody would open them, also find their place. Then 11 % is guessed, because nobody
scanned the base.

This object showed two faults that the clouds of known solids did not: errors of alignment that added up around the object and opened the
ears, and the visible grid. Both have a test now.

**In wasm**, one worker: a cloud of 400,000 points becomes a surface in 19 s and a printed ring in 32 s, with 534 MiB. The budget in CI is
90 s and 768 MiB.

## Consequences

- Edges and corners are rounded by about the size of the detail. A scan is not a drawing: for an exact hole, remove a cylinder from it.
- The scanner decides the smallest thing that can be seen. Finer cells than the distance between the points only show their pattern.
- What nobody measured is closed with a smooth surface, which may be wrong. The report says where.
- A round object looks the same after a turn, so its scans need a position, which is part of the recipe.
- A thin wall needs points that are closer to each other than its thickness, or directions in the file.
- Every part is still made of triangles, so there is nothing curved to export. A curved face is within 0.01 mm of its shape. Formats with
  curved faces, such as STEP, can build on the exact faces of [0017](0017-exact-faces-and-work-away-from-the-page.md), but do not exist yet.
