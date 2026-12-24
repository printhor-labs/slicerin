# 0008: performance

Status: accepted and implemented. The project owner agreed with the budgets.
Date: 2026-12-23.

## Decision

1. **`tests/performance.rs` measures the whole way from the bytes of a model to G-code**, natively and in wasm, with three
   models: a plate, a ring of 36,000 triangles, and one of 200,000 with waves, whose section changes in every layer. It prints
   a hash of the G-code, because an optimisation must not change it.
2. **Budgets are for wasm with one worker**, which hardly depends on the number of processors. CI checks them:

   | Model | Time | Memory |
   |---|---|---|
   | Small, plate | 1 s | 32 MiB |
   | Medium, 36,000 triangles | 15 s | 256 MiB |
   | Large, 200,000 triangles | 90 s | 1536 MiB |

   The times are about three times those measured below, because the machines of CI are slower. The large model needs less
   than half of the 4 GiB that wasm can address.
3. **The strips of an offset are divided where their sides cross**, which is next to the evolute of the boundary. Beyond it,
   all sides of a strip crossed each other. Now those that two triangles share cancel on both parts.
4. **What cancels is added together**, so most of the auxiliary edges of an offset disappear before anything is sorted.
5. **Candidates are found with a sweep, or with a hierarchy if too many boxes share a vertical line.** Both give the same
   pairs. The hierarchy follows a Hilbert curve, which is faster to build than the best division at each level.
6. **Layers are planned in groups by several threads or workers.** In the browser each worker opens the same job and cuts it,
   the page gives a group of layers to whoever is free, and the first worker puts them together. There are at most eight, and
   the helpers end with the job, because the memory of wasm never shrinks. If a helper stops, for example without memory, the
   others do its part.
7. **Groups travel in `postcard` format.** It writes numbers as they are. JSON would be larger, and `serde_json` only reads
   every number exactly with an option.
8. **There is no WebGPU for candidates.** Finding them takes about an eighth of the planning time, and copying them back
   and forth would take part of that.

## Measurements

On an Apple laptop with eight processors. The G-code is identical in all cases.

| Case | Before | After |
|---|---|---|
| Large model, wasm, one worker | 38 s, 1623 MiB | 31 s, 1299 MiB |
| Medium model, wasm, one worker | 6.5 s, 267 MiB | 5.2 s, 180 MiB |
| Large model, Chrome | one worker | 16 s with eight |
| Medium model, Chrome | one worker | 2.7 s with eight |
| Offset inwards by 5 mm, 60 waves, native | 2.1 s | 0.044 s |

The time in Chrome includes the preview. Before, there was only one worker, so it was at least that of the first two rows.

## Alternatives

| Alternative | Why not |
|---|---|
| Threads with `SharedArrayBuffer` | It needs HTTP headers that static hosting cannot send; see [0005](0005-browser-app.md) |
| Cutting once and sending the sections to the workers | Cutting takes about a second and all workers do it at the same time. Sending would save little, and only memory |
| The offset as one curve with winding numbers, without strips | Fewer edges, but it gives false results where the curvature is greater than `1 / distance` |
| Z-order curve for the hierarchy | As fast in the measurements, but it jumps, so its groups may overlap more |

## Consequences

- Wide offsets of boundaries with hundreds of waves are still slow, because the strips of different waves really overlap.
- Each worker has its own copy of the model and its layers.
- Verifying the program and writing it are not divided. They take about 3 s in wasm for the large model.
