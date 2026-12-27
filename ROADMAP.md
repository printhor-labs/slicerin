# Roadmap

The plan for building Slicerin step by step. Design and rationale are in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

Each milestone leaves something that works and can be demonstrated. A milestone is finished when its **Done when** list
holds, not when its tasks are ticked.

| # | Milestone | Result |
|---|---|---|
| 0 | Foundations | Empty app running natively and in the browser, with CI |
| 1 | Vectors | Typed vector algebra |
| 2 | Curves | Lines, arcs, Béziers and NURBS |
| 3 | Regions | Booleans and offsets that preserve curves |
| 3b | Exact kernel | Decisions that never depend on rounding |
| 4 | Slicing | Mesh to layers |
| 5 | Motion and G-code | Curves to a verified machine program |
| 6 | First print | A usable FDM slicer from the command line |
| 7 | Browser app | The same slicer, in the browser |
| 8 | Print quality | Real-world parts |
| 9 | Performance | Large models |
| 10 | Cutting | SVG/DXF to laser |
| 11 | 2.5D milling | Pockets, contours, drilling |
| 12 | 3D milling | Roughing and finishing of meshes |
| 13 | AI integration | An MCP server that operates Slicerin |
| 14 | Object creation | Sliceable solids built from operations |
| 15 | Point clouds | Scans to sliceable models |
| 16 | Stereo vision | Photographs to sliceable models |
| 17 | 5-axis machining | Tilted tools without collisions |

Numbers identify milestones; they are not a strict order. 13 can start once 7 is finished, 14 after 13, and 15 after 7.
16 needs 15, and 17 needs 12.

## Goals

| Goal | Where it is delivered |
|---|---|
| Intuitive, clear and efficient, with well-separated responsibilities | Every milestone; kernel modules in 3b; usability in 7, speed in 9 |
| Runs on the web, with native builds for debugging | Both targets from 0; full slicer in the browser in 7 |
| Exact decisions and certified approximations | Kernel in 3b; motion in 5; simulation in 11 |
| An AI service can adjust objects, support decisions and create objects through MCP | Services in 6 and 7; MCP in 13; creation in 14 |
| Processes existing objects, and later reconstructs them | Existing objects in 4 to 12; reconstruction in 15 and 16 |

## Rules for every milestone

- Code, comments and documentation are in English.
- Every algorithm, formula or numerical technique cites a scientific paper or a Wikipedia article in its documentation.
- Algorithms are compared with the state of the art before they are chosen, and the reason for the choice is recorded.
- Each crate and each module of `kernel` has one responsibility and only uses those below it, and functionality is never
  available only through the UI.
- Public items are documented; geometric functions state their formula, units and tolerance.
- `cargo fmt --check`, `cargo clippy -- -D warnings` and all tests pass, natively and for wasm.
- Every bug fix starts with a failing test.
- A task is ticked as soon as it is finished and verified, in the same change.
- Decisions that change the architecture get a record in `docs/decisions/` and update `docs/ARCHITECTURE.md` in the same
  change.

## 0. Foundations

- [x] Convert the package into a workspace with `geometry` (now `kernel`), `cli` and `app`; add the others when needed.
- [x] Pin the toolchain and wasm target in `rust-toolchain.toml`; share lints and dependency versions in the workspace.
- [x] Minimal `eframe` app that runs natively and through `trunk serve`.
- [x] Logging and panic hook in both hosts.
- [x] CI: format, lint, native tests, wasm tests, web build.
- [x] README explaining how to run, test and debug.

**Done when** a fresh clone can run, test and debug both hosts using only the README.

## 1. Vectors

- [x] `Point2`, `Vec2`, `Point3`, `Vec3` with only the meaningful operators.
- [x] Dot, cross, norm, normalise (fallible for zero length), projection, rotation.
- [x] Rotations as unit complex numbers in the plane and unit quaternions in space.
- [x] Angles, norms, reflections, distances to lines and planes, intersections, and operations by component.
- [x] Affine transforms, planes, frames, bounding boxes.
- [x] Robust orientation predicate.
- [x] `Tolerance` type.

**Done when**

- Property tests cover the algebraic identities (bilinearity, `a × a = 0`, `T⁻¹T = I`).
- `Point + Point` is shown not to compile by a `compile_fail` doc test.

## 2. Curves

- [x] `Line` and `Arc`.
- [x] Cubic `Bezier`: evaluation, derivatives, splitting (de Casteljau).
- [x] `Nurbs`: evaluation (de Boor), rational derivatives, knot insertion, splitting, validation of knots and weights.
- [x] `Curve2`: common operations, exact conversions (quadratic to cubic, ellipse and arc to NURBS, NURBS to rational
      Bézier pieces).
- [x] Arc length and its inverse, closest point, bounding box, Green integral.
- [x] Adaptive flattening with a guaranteed error bound.
- [x] `Path2`, and SVG export for debugging.

**Done when**

- A circle written as a NURBS has the same points, length and area as the equivalent `Arc`.
- Derivatives agree with finite differences for all curve types.
- Property tests show that flattening never exceeds its tolerance, including at cusps and inflections.

## 3. Regions

The riskiest milestone. An arc-and-line spike of the approach succeeded; its two cases became the first tests here.

- [x] `Region2` with orientation and nesting; area, centroid, point containment.
- [x] Wrap `i_overlay` in one private module, with range checks on the integer grid.
- [x] Booleans: flatten, resolve, lift.
- [x] Fallback and diagnostics for tangent, coincident and sub-tolerance cases.
- [x] Per-curve offset: exact for lines and arcs, adaptive for Béziers and NURBS.
- [x] Region offset with round and mitre joins.
- [x] Hatching: clip a family of lines against a region.

**Done when**

- Booleans and offsets work with any mix of the four curve types, and untouched curves keep their type.
- The area identity and offset-distance invariants hold over random regions.
- A documented set of degenerate cases (tangent circles, shared edges, cusps, vanishing holes) passes.

**If lifting proves unreliable for splines**, convert them to arcs within `fit` tolerance before booleans and keep the
public API unchanged.

## 3b. Exact kernel

Design and reasons: decisions [0001](docs/decisions/0001-exact-kernel-and-services.md) and
[0002](docs/decisions/0002-kernel-modules.md). It comes before slicing, because sectioning meshes is the
first algorithm that should be built on it.

- [x] `kernel` crate with a module per engine, and a test of the direction of their dependencies.
- [x] `numeric`: `f64` intervals with outward rounding, identical natively and in wasm.
- [x] Lazy exact numbers with `+ - × ÷`, comparison and sign, on `dashu-ratio`.
- [x] Exact points, lines and planes; adaptive orientation tests in the plane and in space, also for constructed points.
- [x] Rotations with rational quaternions and complex numbers.
- [x] `topology`: half-edge structure (DCEL) without coordinates.
- [x] `spatial`: bounding volume hierarchy to find the segments that may cross.
- [x] Exact arrangement of segments that keeps the source of each edge; use it in `Region2` instead of `i_overlay`.
- [x] Certified crossings when lifting curves, and a certified error bound for offsets.
- [x] Measurements natively and in wasm: time, memory, and how often the exact value is needed.

**Done when**

- All tests of milestone 3 pass on the exact arrangement, and its results agree with `i_overlay` within the grid.
- Degenerate input (collinear, coincident and tangent within one unit in the last place) gives the topology that
  rational arithmetic gives.
- Region booleans in wasm take no more than 5 times as long as with `i_overlay`. Otherwise, indirect predicates are
  tried before continuing.

## 4. Slicing

- [x] `formats`: binary and ASCII STL, with size limits and useful errors.
- [x] `Model`, and `Solid` with mesh faces on the half-edge structure: vertex welding with spatial hashing, manifold
      check, volume, bounding box.
- [x] Section a mesh with a plane using the exact kernel: consistent handling of vertices and edges on the plane;
      segments chained into loops.
- [x] `cam` crate with `planar`: layer heights, including a different first layer.
- [x] Repair of small gaps; clear diagnostics for the rest.
- [x] `cli`: `slicerin inspect` and `slicerin section --layer N --svg`.
- [x] Fuzz the STL parser.

**Done when**

- Section areas integrate to the mesh volume for a cube, sphere, torus and a multi-part model.
- Slicing exactly through vertices and flat faces gives closed, correctly oriented loops.

## 5. Motion and G-code

- [x] `Curve3`, including helical arcs, and lifting from a layer frame.
- [x] `Program`, `Step`, `Work`, `Engagement::Deposit`, `Profile`.
- [x] Statistics: length, deposited volume, first time estimate.
- [x] Verification: machine limits, continuity, valid state.
- [x] `kinematics`: speed planning within the speed and acceleration of each axis, with a certified bound of the deviation
      ([decision 0003](docs/decisions/0003-motion-and-output.md)).
- [x] Lowering of curves to what the machine accepts.
- [x] One G-code dialect (Marlin), with `G1` and optional `G2`/`G3`.
- [x] Minimal G-code parser for round-trip tests.

**Done when** parsing generated G-code reproduces the path and volume of the `Program` within `output` tolerance, with
arcs enabled and disabled.

## 6. First print

- [x] `fdm` settings: machine, material and process, with validation and units in names.
- [x] Walls by repeated inward offset.
- [x] Solid top and bottom detected by comparing neighbouring layers.
- [x] Rectilinear sparse infill.
- [x] Skirt, retraction, temperatures, fan, start and end sequences.
- [x] Prime line along a side of the bed, off at first.
- [x] Simple ordering: islands, then nearest neighbour.
- [x] `engine` with `Monitor`, job files and stage dumps; `slicerin slice`.
- [x] First services of `engine` (documents, exchange, inspection, planning, verification, output) with the rules of the
      architecture: serialisable types with a JSON Schema, stable identifiers, declared effects, history.
- [x] Golden tests for small fixtures.

**Done when**

- Deposited volume matches the expected solid volume for a part at 100% infill, within a documented margin.

The physical prints are left for the end; see [Printed tests](#printed-tests).

## 7. Browser app

- [x] `JobRunner` with thread and Web Worker implementations.
- [x] Open by dialog or drag and drop; download G-code.
- [x] 3D view: model, build volume, move, rotate, scale, place on bed.
- [x] Preview by layer, coloured by role or speed.
- [x] Object edits go through `engine` operations, with undo.
- [x] Settings editor with validation messages; persistence and import/export.
- [x] Progress, cancellation and visible diagnostics.
- [x] Export a job file that the CLI can replay.
- [x] Follow the path of the nozzle: by time, drawing each segment gradually, or segment by segment; with the state of the
      tools and the average speed.
- [x] Warnings with the numbers behind them, which can be hidden and lead to their segment of the path; discard a result.
- [x] The real model, cut open where the layer below the visible one ends, to compare it with the filament of that layer.
- [x] Print by USB from the browser, with a dry run and step by step
      ([decision 0018](docs/decisions/0018-printing-by-usb.md)); tested with a simulated printer.
- [x] Pause, cancel, home and disconnect the printer, clear its alarm, and follow the nozzle in the scene while it prints; tested with a simulated printer.
- [x] Parity test and headless browser smoke test in CI (`tests/browser/smoke.mjs`).
- [x] Deployment as a static site: [GitHub Pages](https://printhor-labs.github.io/slicerin/), after each CI run that passes
      (`.github/workflows/pages.yml`).

**Done when**

- A user can go from STL to G-code in the browser with the network disconnected.
- The UI stays responsive while slicing.
- G-code from the browser is identical to the CLI's.

## 8. Print quality

Independent tasks, ordered by expected benefit:

- [x] Fit arcs to mesh sections, with a proven Hausdorff distance. Béziers were left out on purpose; see
  [0007](docs/decisions/0007-arcs-strokes-and-several-objects.md).
- [x] Seam placement (hidden in concave corners, aligned, nearest).
- [x] Cooling and minimum layer time.
- [x] Brim; travel that avoids crossing walls.
- [x] Bridges and overhangs.
- [x] Supports.
- [x] Gyroid and other infill patterns.
- [x] Variable-width walls for thin features.
- [x] Time estimate with acceleration (done in milestone 5).
- [x] Klipper dialect.
- [x] 3MF import; several objects.
- [x] Decide on native spline output: none, because it depends on the firmware (0007); later `G5` for Printhor, as an option next
  to arcs ([0021](docs/decisions/0021-bezier-curves-for-printhor.md)).

**Done when** each strategy has golden tests and its deposited volume is checked. The physical prints are left for the end; see
[Printed tests](#printed-tests).

## 9. Performance

- [x] Benchmarks on small, medium and large models, natively and in wasm (`tests/performance.rs`).
- [x] Agree time and memory budgets from those measurements ([0008](docs/decisions/0008-performance.md)).
- [x] Check them in CI.
- [x] Fewer crossings between the strips of wide offsets, which took seconds.
- [x] Fix what profiling shows: spatial indexing, allocations, verifying twice.
- [x] Split layers across several workers.
- [x] Decide on WebGPU to find candidates: not used, because they take an eighth of the time (0008).

**Done when** the budgets are met and output is unchanged.

## 10. Cutting

- [x] Before that, limit the time of `Curve2::offset` next to an almost cusp. The error cannot be proven there, so the curve is
  divided millions of times. One case, offset by -27.933763772922344: the Bézier (362.48837399931335, 46.11600704319401),
  (260.8524450275309, 95.17814902245158), (670.5239613102351, 992.8652561850056), (490.761943681802, 585.07983187635).
- [x] SVG and DXF import, preserving arcs, Béziers and splines.
- [x] `cut` crate and `Engagement::Beam`.
- [x] A profile (printer, laser or milling machine) that the user chooses in the interface and that brings its own settings
  ([decision 0019](docs/decisions/0019-lasers-and-milling-machines.md)).
- [x] Kerf compensation to the correct side; inner contours before outer ones.
- [x] Lead-ins, lead-outs, holding tabs, multiple passes.
- [x] Engraving by hatching.
- [x] Nesting of several parts on a sheet by their outlines, in four directions (`arrange_objects` with `"by": "outlines"`). It looks for
  free places on a grid of squares (`morphology::nesting`), so it needs no R-tree.
- [x] GRBL dialect with laser mode.
- [x] Protocol of GRBL and Printhor by USB: pause, stop, origin and change of tools by hand
      ([decision 0018](docs/decisions/0018-printing-by-usb.md), [specification](docs/printhor-protocol.md)); tested with simulated machines.
- [ ] Try GRBL by USB on a real machine, above all how it stops.
- [x] Safety checks: beam off during travel, work area limits.

**Done when**

- Inner and outer test pieces fit each other to the expected clearance after kerf calibration.
- No change was needed in `fdm`. If one was, the shared design is reviewed before continuing. *Done: only the names of the new roles and
  the common `InvalidSetting` of `cam` reached it, and its G-code did not change. The test pieces have not been cut yet.*

## 11. 2.5D milling

- [x] Stock, work offset, clearance heights, and three tools: cutter, finisher and drill.
- [x] A library of tools that is kept between projects (`list_tools`, `keep_tool`, `use_tool`, `forget_tool`).
- [x] `mill` crate and `Engagement::Mill`; feeds and speeds as explicit inputs.
- [x] Contours with cutter compensation, climb or conventional.
- [x] Pockets by repeated offset; places where the cutter does not fit are reported.
- [x] Drilling, including peck cycles.
- [x] Ramps along the path, also around a circle; tabs.
- [x] `morphology`: what a cutter removes along a curve, on a field of heights. This is complete for three axes.
- [ ] Jerk limits in the speed planning. Left for later by decision of the project owner (2026-12-27): the G-code only has speeds, so they
      would only improve the estimate of the time.
- [x] Verification: no rapid through stock, no gouging, spindle state; export blocked on failure.

**Done when**

- Simulated stock matches the target part within tolerance for every fixture.
- Deliberately unsafe programs are all rejected.
- An air cut, then a soft-material part, have been completed on a real machine.

## 12. 3D milling

- [x] Cutter shapes: flat, ball and bull nose (`morphology::cutter`).
- [x] Drop-cutter against meshes, with a bounding volume hierarchy.
- [x] Closest point of a mesh (`NearSurface`).
- [x] Layered roughing that leaves an allowance.
- [x] Finishing: parallel and waterline passes with scallop-height control.
- [x] Adaptive clearing with limited cutter engagement (`mill::adaptive`). It has not been tried on a machine yet.
- [x] Collisions of the tool holder with the part and the stock.

**Done when** the simulated surface deviates from the model by no more than the requested scallop height plus tolerance.

## 13. AI integration

- [x] `mcp` crate: a [Model Context Protocol](https://modelcontextprotocol.io) server that exposes each service of
      `engine`: operations as tools, models as resources ([0009](docs/decisions/0009-ai-clients.md)).
- [x] Decide how an AI service reaches the app in the browser, which cannot accept incoming connections: the page registers
      its tools with [WebMCP](https://webmachinelearning.github.io/webmcp/).
- [x] Read-only tools: inspect a model, its sections, settings, diagnostics, statistics and previews.
- [x] Editing tools: move, rotate, scale and place objects; change settings.
- [x] Decision support: compare orientations and settings by time, material and supports.
- [x] Validated inputs, size limits, undo, and user approval of changes.
- [x] A clear choice by the user before any data leaves the device; everything else works without AI.
- [x] A chat with Claude in the app, with the key of the user and the same operations
      ([0012](docs/decisions/0012-chat-with-claude.md)).
- [x] A server of the user with the same API in the place of Claude, with simpler tools for a small model
      ([0016](docs/decisions/0016-own-ai-server.md)).
- [x] An extension for Claude Desktop in one file, and a view in 3D inside the conversation
      ([0020](docs/decisions/0020-extension-for-claude-desktop.md)).
- [ ] Try the extension inside Claude Desktop on macOS and on Windows.
- [ ] Try the chat with a real key: make a part, change it and slice it.
- [ ] Try the page with the assistant of a real browser, when one offers WebMCP without a trial.

**Done when**

- An MCP client can open a part, improve its orientation and settings, and slice it.
- Replaying the recorded operations without AI gives identical G-code.
- Invalid or unsafe requests are rejected with useful errors, and no tool can bypass verification.

## 14. Object creation

- [x] Analytic faces in `Solid` (plane, cylinder, cone, sphere, torus, NURBS), combined with mesh faces.
- [x] Implicit surfaces, for shapes such as lattices.
- [x] Primitives; extrusion and revolution of `Region2`.
- [x] Union, difference and intersection of solids, and offsets as Minkowski sums.
- [x] Long chains of unions take a time proportional to the triangles.
- [x] Round edges and chamfers, chosen by their place; metric threads; letters; outlines along a path.
- [x] Changes of surfaces: flatten, erase details, refine, simplify, smooth, textures, bend, twist and taper.
- [x] Shapes that stand on a face or are cut into it, chosen by its direction, and objects cut into pieces.
- [x] Push and pull a whole face, and extrude the outline of a face.
- [x] Parametric history: change a dimension and rebuild.
- [x] Printability checks: closed surface, wall thickness, overhangs, build volume.
- [x] The same operations in the app, the CLI and MCP.

**Done when**

- Volumes of created solids match their closed-form values within tolerance.
- An AI client creates a bracket with holes from a written description, and it slices without repairs.

## 15. Point clouds

Decided in [0013](docs/decisions/0013-point-clouds.md).

- [x] `reconstruct` crate; PLY and XYZ import in `formats`.
- [x] Cleaning: outliers, downsampling, normal estimation and consistent orientation.
- [x] Alignment of several scans ([iterative closest point](https://en.wikipedia.org/wiki/Iterative_closest_point)).
- [x] Surface reconstruction, starting from Kazhdan and Hoppe (2013), *Screened Poisson Surface Reconstruction*,
      [doi:10.1145/2487228.2487237](https://doi.org/10.1145/2487228.2487237), compared with newer methods.
- [x] Scale calibration, hole filling, and a report of which areas were measured and which were inferred.
- [x] Memory and time limits suitable for the browser: at most 90 s and 768 MiB for 400,000 points.
- [x] Export of imported, scanned and changed models as 3MF or STL, and a name for each part.

**Done when**

- Clouds sampled from known solids, with noise, give closed meshes within a documented distance of the original.
- A real scan goes from file to G-code in the browser.

## 16. Stereo vision

Decided in [0014](docs/decisions/0014-photos.md).

- [x] Camera calibration and image rectification
      ([epipolar geometry](https://en.wikipedia.org/wiki/Epipolar_geometry)).
- [x] Dense matching, starting from Hirschmüller (2008), *Stereo Processing by Semiglobal Matching and Mutual Information*,
      [doi:10.1109/TPAMI.2007.1166](https://doi.org/10.1109/TPAMI.2007.1166), compared with newer methods.
- [x] Triangulation to a point cloud with an uncertainty for each point, then the pipeline of milestone 15.
- [x] Several views around an object, with camera poses estimated and refined.
- [x] Capture from the device's cameras in the browser.
- [x] Plain and shiny objects from their outlines, in uneven light and with shadows.

**Done when**

- Depth error on a public stereo benchmark is measured and documented.
- A reference object of known size is photographed, reconstructed and printed, and its measurements recorded.

The first one holds ([decision 0014](docs/decisions/0014-photos.md), "Results"). The second one does not yet: the only real photos so far show
an object of unknown size.

## 17. 5-axis machining

- [x] `kinematics`: tables and chucks with one or two rotary axes, forward and inverse, with their singular positions.
- [x] `kinematics`: heads that tilt, with the other axis in the table or in the head too ([0024](docs/decisions/0024-heads-that-tilt.md)).
- [ ] A part cut on a real machine with a head that tilts. The project owner plans to have one.
- [x] Tool orientation along the surface: lead, tilt, and smooth changes. Lines around the part with a ball end, also below overhangs, with a table or
      a chuck; the cradle stands still on each line.
- [x] Continuous finish of surfaces that are almost level or look down, and of the strip next to the foot. Not on a chuck, which cannot lean
      the tool enough for the end of a part.
- [x] `kinematics`: all axes of a table moving together, with a certified bound of how far the tip leaves its line.
- [x] Swept volume of a tool that moves and turns ([decision 0023](docs/decisions/0023-continuous-five-axes.md)).
- [x] Simulation of material removal with an adaptive signed distance field. Three axes use a field of heights, which the project
  owner accepted on 2026-12-27 ([decision 0019](docs/decisions/0019-lasers-and-milling-machines.md)); `MaterialField` is for a tool that leans.
- [x] Collisions of the tool and the holder with the part, the foot and the table, between positions as well as at them.
- [x] Collisions of the spindle above the holder (`head_diameter_mm`, `head_height_mm`), with three axes, 3+2 and leaning tools.
- [x] Collisions of the part of a head that does not tilt (`ram_diameter_mm`, `ram_height_mm`).
- [ ] Collisions of the frame of a machine: columns, a gantry and the cradle. They need the measurements of a real machine.
- [x] Speed planning for all axes together, with a certified bound at the tool tip.
- [x] Indexed machining (3+2) before continuous motion: sides found by the program, material followed from side to side, simulated only
      ([decision 0022](docs/decisions/0022-indexed-milling.md)).
- [x] Indexed machining: each tool is taken only once.
- [x] Indexed machining and leaning tools: the material and the tool in the scene.

**Done when**

- Simulated parts match their targets within tolerance, and all deliberate collisions are detected.
- A 3+2 part, then a continuous one, have been machined on a real machine.

## Libraries

- [x] `kernel`, `motion`, `gcode`, `formats` and `reconstruct` as packages for crates.io, with their own READMEs and tested examples.
- [x] Publish them.

## Interface for everybody

- [x] Spanish, chosen at the top, with a test that finds missing translations.
- [x] Settings under a name, a notice of new versions, and a question before work is lost.
- [ ] Accessible version of the page for WCAG 2.2 AAA: implemented and checked by programs; people with screen readers must try it.

## Printed tests

Left for the end by decision of the project owner (2026-12-23). They do not stop the milestones that they come from, but
until they are done, nobody knows how the G-code really prints, and the documentation must say so.

- [ ] Print a 20 mm calibration cube (`fixtures/cube.stl`) and a part with holes (`fixtures/plate.stl`), and record their
      measurements (milestone 6).
- [ ] Print a published set of test parts acceptably on at least two different printers (milestone 8).
- [ ] Print by USB on a real printer: first a dry run step by step, then a dry run, then a part (milestone 7).

## Next step

By decision of the project owner (2026-12-27), milestones 10, 11 and 12 are next, with a profile of the machine that the user chooses:
printer, laser or CNC. All of them share the same pipeline, and only what a process needs is different.

Milestones 13, 14, 15 and 16 came before them, because the main goal is that an AI client can create, edit and manipulate models. The
tasks of 14, 15 and 16 are done. What is left of them needs people: a photographed object of known size and a printed part (16), and the
chat with a real key (13).
