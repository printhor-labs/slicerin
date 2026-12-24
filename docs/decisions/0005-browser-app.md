# 0005: the browser app

Status: accepted and implemented for one part per job.
Date: 2026-12-23.

## Decision

1. **The interface stays in `egui`**, drawn on a canvas, so that the native window and the browser run the same code. Its
   look is that of Printhor Studio: the same colours, cards, buttons and numbered steps, all in `theme.rs`.
2. **The document lives in the page, and a job is repeated somewhere else.** Small operations (settings, placement, undo)
   run at once. To slice, `JobRunner` receives a job file with its models, and another instance of the program opens it,
   plans it and writes it. That is what `slicerin slice --job` does, so the result cannot depend on what the user did before.
3. **The worker is the same wasm module**, already compiled by the page, so there is nothing else to download or to build.
   `main` finds out where it runs. Cancelling ends the worker and starts a new one, because a busy one cannot read messages.
4. **The scene is drawn with `wgpu`**, which uses WebGPU, or WebGL 2 where that is missing. It is drawn into a picture with
   its own depth and smooth edges, and only when something changed. A bead is one instance of a prism.
5. **A placement is an offset from the middle of the bed, a quaternion and three factors.** The lowest point always touches
   the bed. An object that was not turned or scaled uses its original mesh, so its G-code does not change by a digit.
6. **The path is followed with the verified motion.** `motion::Timeline` keeps the instants at which the acceleration of the
   speed plan changes, so a segment drawn gradually accelerates and brakes as planned, and waits while the filament is pulled
   back. A segment is one movement of the `Program`; the average speed is its length divided by its time.
7. **What is only for drawing is not an operation**: `Session::triangles` and `Session::preview` return flat lists. They
   would be too large as JSON and say nothing to an AI client.
8. **The editor of the settings is made from the JSON Schema** of `change_settings`. A new setting appears with its
   description, its unit and its limits without writing any interface.
9. **The page works without a network.** A service worker keeps the files of one version, and stores a new version only when
   it has all of them.
10. **A real browser tests it** (`tests/browser/smoke.mjs`): with the server stopped, it slices a model and compares the
   G-code with that of the command line. The script uses the DevTools protocol directly, so it has no dependencies.

## Alternatives

| Alternative | Why not |
|---|---|
| Leptos and CSS, as Printhor Studio | Better text and accessibility, but no native window to debug, and a second interface to the scene |
| `glow` for the scene | Its calls are `unsafe`, which this workspace does not allow, and it has no WebGPU |
| A second, smaller program for the worker | Faster to load, but two builds that must match; the module is already compiled anyway |
| Threads with `SharedArrayBuffer` | It needs HTTP headers that static hosting such as GitHub Pages cannot send |
| Playwright for the test | A large dependency for the few messages that are needed |

## Consequences

- The text on the canvas cannot be read by screen readers. The page only announces the latest news in a hidden element.
- Models and results exist twice for a moment, in the page and in the worker.
- Only one part can be on the bed: opening another one replaces it.
- Importing and drawing a model happen in the page, so a very large file stops it for a moment.
