# 0017: Exact faces, and no work on the thread of the interface

Status: accepted and implemented. Partly replaced by [0025](0025-triangles-propose-surfaces-confirm.md): surfaces are now also used for sections and for faces that coincide.
Date: 2026-12-26.

## Decision

1. **Triangles decide the topology, and each one may know its exact surface** (`Surface`: plane, cylinder, cone, sphere, torus or NURBS). A
   solid can have both kinds of faces. This is what `Region2` does with curves: it flattens them, decides exactly, and lifts the result back.
2. **Surfaces are kept where they stay true**: extrusions, revolutions and primitives create them, and booleans, cuts, movements and
   uniform scales keep them. Round edges, threads, sweeps along a path, offsets, lattices and deformations give faces of triangles. A scale
   that turns a cylinder into something else drops its surface.
3. **A face is found, never numbered** (`Solid::faces`): connected triangles on the same surface. Flat areas of a file count as planes. Steps
   of a recipe choose a face by its direction or by a box, because numbers change whenever the part is made again.
4. **A whole face can be pushed or pulled** (`move_face`). Its points move and its neighbours stretch, and the exact arrangement resolves
   where the result crosses itself. A round face gets another radius, if its neighbours are at a right angle to it. **The outline of a flat
   face is a shape** (`face_outline`), with exact arcs.
5. **A session of a host with an interface never makes something that takes long.** `NeedsScan`, which was for scans, now also stands for
   any part that is more than a few booleans of simple shapes, and for files of more than 150 kB. The host has it done by a worker, gives the
   result to the session and repeats the operation. The solid comes back exactly as it was, with its surfaces.
6. **Every tool that looks at something runs in a worker**, except a short list of those that only read what is known. A new one is
   slow until it is on that list.
7. **What the user does meanwhile waits in a queue.** Of several changes of one dimension, only the last one counts.
8. **The form of a turned or scaled object is kept**, because one operation asks for it several times.

## Alternatives

| Alternative | Why not |
|---|---|
| Exact booleans between curved surfaces (as in B-rep kernels) | Their intersections are not rational, so decisions would need certified bounds everywhere. The arrangement of triangles is exact already |
| Moving a flat face by adding or removing a prism | It leaves slivers beside faces that share its border. It is only used beside slanted neighbours |
| The whole document in a worker | Every click and every frame would have to wait for messages |
| A list of the slow operations | It was wrong twice: what is slow depends on the model |

## Results

The longest time in which the page did nothing else, in Chrome on a Mac with a graphics card, for one use of each tool:

| Model | Longest pause |
|---|---|
| Object from photos, 28,624 triangles: smooth, drill, add, split, copy, turn | 74 ms |
| Ring of 200,000 triangles: open, drill, turn, copy, split | 241 ms |
| The same, saved as 3MF | 318 ms |

## Consequences

- A part is still as exact as its triangles: at most the tolerance `fit` from its surface. Sections used
  only the triangles until [0025](0025-triangles-propose-surfaces-confirm.md).
- The triangles of a round face that moves keep their number, so their error grows with the radius.
- Reading STEP files can build on these faces, but does not exist; [0025](0025-triangles-propose-surfaces-confirm.md) has the plan.
- A part is sent to the worker and back, which costs some milliseconds and memory for both copies.
