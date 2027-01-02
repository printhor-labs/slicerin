# Slicerin architecture

Status: draft. The way from a model or a drawing to G-code for 3D printers, lasers and milling machines exists, in the command line and in the browser; see
[the features](../README.md#features) for how mature each part is. These decision records explain the reasons and alternatives:

- [0001](decisions/0001-exact-kernel-and-services.md): exact numbers, hybrid solids, simulation, certified motion and services. The
  exact numbers, the booleans built on them and the certified bounds in the plane exist. The rest does not yet.
- [0002](decisions/0002-kernel-modules.md): one kernel with a module per engine. The existing code follows it.
- [0003](decisions/0003-motion-and-output.md): speed planning, its certificate, and output only from verified programs.
- [0004](decisions/0004-printing-and-services.md): how a print is planned, and how the services of `engine` work.
- [0005](decisions/0005-browser-app.md): the browser app, its worker and its scene.
- [0006](decisions/0006-print-quality.md): seams, cooling, travels, bridges, supports and infill patterns.
- [0007](decisions/0007-arcs-strokes-and-several-objects.md): arcs in the sections of meshes, beads of variable width, several
  objects and 3MF, and no native splines.
- [0008](decisions/0008-performance.md): budgets, faster offsets, and layers shared by several workers.
- [0015](decisions/0015-languages-access-and-updates.md): languages, the accessible version of the page, updates and Printhor.
- [0009](decisions/0009-ai-clients.md): the MCP server, and tools of the page for the assistant of the browser.
- [0010](decisions/0010-making-parts.md): recipes that people and AI clients can edit, and exact booleans of solids.
- [0011](decisions/0011-finishing-and-reshaping.md): edges, threads, letters, paths and changes of surfaces.
- [0012](decisions/0012-chat-with-claude.md): a chat with Claude in the app, with the key of the user.
- [0013](decisions/0013-point-clouds.md): solids from the points of a scanner, and exported models.
- [0014](decisions/0014-photos.md): objects from photos on a printed sheet.
- [0016](decisions/0016-own-ai-server.md): a server of the user in the place of Claude, with simpler tools.
- [0017](decisions/0017-exact-faces-and-work-away-from-the-page.md): exact faces of solids, and no long work on the thread of the interface.
- [0018](decisions/0018-printing-by-usb.md): printing by USB, with a dry run and step by step.
- [0019](decisions/0019-lasers-and-milling-machines.md): profiles for lasers and milling machines, drawings, and the simulation of a cutter.
- [0020](decisions/0020-extension-for-claude-desktop.md): an extension for Claude Desktop, with a view in 3D in the conversation.
- [0021](decisions/0021-bezier-curves-for-printhor.md): Bézier curves in the G-code for Printhor.
- [0022](decisions/0022-indexed-milling.md): milling several sides with rotary axes (3+2).
- [0023](decisions/0023-continuous-five-axes.md): milling with all five axes at once.
- [0024](decisions/0024-heads-that-tilt.md): heads that tilt, planned as a table that turns the other way.
- [0025](decisions/0025-triangles-propose-surfaces-confirm.md): triangles propose the topology and exact surfaces confirm it, the way to a B-rep and
  STEP. It replaces what 0017 says about sections and coincident surfaces. Phases 0 to 2 of 6 exist.
- [0026](decisions/0026-selection-repair-and-cuts.md): one selection in the session that decides what can be done, repair, and cuts.
- [0027](decisions/0027-curved-layers.md): curved layers (CLFDM) as one field over the plane, which planning does not know about.
- [0028](decisions/0028-z-antialiasing.md): Z anti-aliasing moves the visible beads of a finished flat program to the surface.
- [0029](decisions/0029-supports.md): supports touch what they hold up, stand on something, and are chosen by points on the overhangs.
- [0030](decisions/0030-continuous-solid-infill.md): infill without gaps as one bead for each connected area.
- [0031](decisions/0031-own-gcode-volumes-and-settings-of-the-machine.md): G-code of the user around a print, volumetric extrusion, and the settings that the
  machine tells.

Slicerin turns geometry into machine motion. It targets FDM printing first, then cutting (laser, plasma, drag knife) and
milling with three to five axes. It is written in Rust and runs entirely in the browser as WebAssembly:
no server, no uploads. It also creates objects and reconstructs them from scans and photos, and lets an AI service
operate it if the user chooses to.

## 1. Principles

1. **Readable first.** Each algorithm is a small pure function whose documentation states the formula it implements.
2. **Curves are the truth.** Lines, arcs, Béziers and NURBS are first-class from input to G-code. A polyline is a
   derived approximation, always produced with an explicit tolerance.
3. **One geometric core, several processes.** Printing, cutting and milling differ in how they *plan*, not in how they
   represent geometry or motion.
4. **The browser is a host, not a dependency.** All logic runs and is tested natively. Only the app crate knows about
   the web.
5. **Deterministic.** The same input and settings produce the same bytes, natively and in wasm.
6. **No speculative abstraction.** The design leaves room for cutting and milling, but their code is written when
   work on them starts.
7. **Grounded in the literature.** Every algorithm cites a paper or a Wikipedia article, and is compared with the state
   of the art before it is chosen.
8. **Services over common models.** `engine` is a set of services with typed operations. The UI, the CLI and MCP call the
   same ones; none has its own logic.
9. **Decisions are exact, approximations are certified.** Topology never depends on rounding, and every approximate result
   has a known bound of its error.

## 2. The unifying idea

Every supported process moves a tool along a curve while it is engaged with material:

| Process | Region to cover | Tool offset | Engagement along the curve |
|---|---|---|---|
| FDM | Inside of the section | Half a bead width, inwards | Deposits a cross-section `A(s)` |
| Cutting | Boundary of the drawing | Half the kerf, to the waste side | Beam power or blade depth |
| Milling | Stock minus part | Cutter radius, away from the part | Removes the swept cutter volume |

All three therefore share one pipeline:

```text
 import        section           plan             post
 bytes ──► Model ──► Region(s) ──► Program ──► G-code
           mesh /    curves,       curves +
           drawing   with holes    engagement
                                      │
                                      └──► simulate, verify, preview
```

`Program` is the central intermediate representation. Previews, time estimates, checks and G-code all read the same
`Program`, so none of them needs to know which process produced it.

A `Model` is either a `Solid` or a drawing, which is a list of `Path2`. Import, creation and reconstruction all produce one.

## 3. Mathematical foundation

Units are millimetres, seconds and radians throughout. Coordinates are right-handed, with Z up. Region
boundaries keep **material on the left**: outer loops run counter-clockwise and holes clockwise.

### Numbers

The module `numeric` of `kernel` evaluates predicates and constructions exactly and lazily. A number is an `f64`
interval plus the operations that produced it. If the interval does not settle a decision, the exact rational value is
computed.

- Input and output are `f64`. Every finite `f64` is an exact rational, so nothing is lost on the way in.
- Results are rounded to `f64` only when they leave the kernel, never between two decisions.
- Rotations are quaternions, or complex numbers in the plane, with rational components that are not normalised. Dividing by
  their squared norm replaces the square root, so applying and composing them is exact.
- Roots, trigonometry and intersections of free-form curves are not rational. They are enclosed in intervals that are
  refined until the decision is certain or the tolerance is reached. The second case is reported.

### Concepts

| Concept | Used for |
|---|---|
| Points and vectors as distinct types (`p - q` is a vector; `p + q` does not compile) | Making invalid geometry unrepresentable |
| Complex numbers (plane) and quaternions (space) | Every rotation. They compose without trigonometry and have no gimbal lock. Of unit length today, of any length once they are exact |
| Dot and cross products, orientation predicate | Projection, turning direction, winding |
| Level sets: a layer is `{x : h(x) = c}` with `h(x) = n · x` | Slicing. Another `h` would later give non-planar layers |
| Projections, distances, intersections and reflections of points, lines and planes | The vocabulary in which algorithms are written |
| Derivatives, tangent `T`, normal `N`, curvature `κ` | Offsets, feed limits, seam placement |
| Offset curve `c(t) + d N(t)`, regular while `1 - κd > 0` | Walls, kerf compensation, cutter compensation |
| Arc length `∫ ‖c'(t)‖ dt` | Extrusion, time, power |
| Green's theorem: `area = ½ ∮ (x dy - y dx)` | Exact area and centroid of curved regions |
| Divergence theorem: `volume = ⅓ ∮ x · n dS` | Mesh volume and validity |
| Winding number | Inside/outside, unions, offset clean-up |

Singular cases, such as the direction of a zero vector or the crossing of parallel lines, are part of the result type
and never a special number. Angles come from `atan2`, which stays accurate where the arccosine does not. Matrices
(`Affine2`, `Affine3`) appear only where a transform may also scale, shear or mirror.

These identities double as test oracles. For example, the mesh volume must match the integral of its section areas, and
the extruded volume must match `∫ A(s) ds`.

## 4. Curves

### 4.1 Representation

```rust
pub enum Curve2 {
    Line(Line<Point2>),
    Arc(Arc2),              // centre, radius, start angle, signed sweep
    Bezier(Bezier<Point2>), // cubic
    Nurbs(Nurbs<Point2>),   // degree, knots, control points, weights
}
```

An enum, not a trait object: the set is closed, matches are exhaustive, and values are easy to print and serialise.

- Quadratic Béziers are degree-elevated to cubic, which is exact.
- Ellipses become rational quadratic NURBS, which is also exact.
- Arcs could be NURBS too, but keep their own variant: their offset is exact, their length is closed-form, and
  machines execute them natively (`G2`/`G3`).
- All curves run over `t ∈ [0, 1]`; NURBS knots are scaled to that interval, and their ends are clamped.
- `Bezier<P>` and `Nurbs<P>` are generic over the point type, because de Casteljau and de Boor only need affine
  combinations. The same code serves 2D and 3D.

Every curve supports: evaluate, first and second derivative, split, trim, reverse, transform, bounding box, arc length,
closest point, Green integral, offset within a tolerance, and flatten within a tolerance. The traits `Curve` (plane and
space) and `PlanarCurve` define these operations once, and `Curve2` forwards them to its variant. A non-uniform
transform turns an arc into a NURBS.

`Path2` is a connected sequence of curves. `Region2` is a set of closed, non-crossing loops: outer boundaries and holes.

3D motion uses `Curve3` with the same four variants. Its arc carries a plane frame and an axial pitch, so it also
represents a helix (vase mode, helical entry). A layer lifts `Curve2` into `Curve3` through its frame.

### 4.2 Booleans on curves: flatten, resolve, lift

Exact booleans between arbitrary NURBS are difficult to make robust. Slicerin uses an exact arrangement of straight segments to
decide the **topology**, then restores the original **geometry**:

1. **Flatten** each curve to chords within `ε`, tagging each chord with its source curve.
2. **Resolve** the boolean exactly. Only the ends of the chords are moved to a 1 nm grid, so that ends that should coincide do. From there
   on, crossings are exact and nothing is rounded until the result is returned (`boolean/subdivision.rs`).
3. **Lift** each run of edges with the same tag back to a trimmed piece of its source curve. Shared endpoints are
   refined with Newton's method on the two original curves. A test with intervals (Krawczyk, Moore) then proves that the
   curves cross there, and only once within the distance that the chords could have moved the crossing
   (`boolean/crossing.rs`).

The first spike of this approach, with lines, arcs, `ε = 1 µm` and crossings rounded to 1 nm, gave:

| Case | Result | Area error, chords only | Area error, after lifting |
|---|---|---|---|
| Intersection of two circles | 2 arcs | 2.5e-2 mm² | below 1e-11 mm² |
| Inward offset that splits a dumbbell in two | 2 loops of 3 arcs | 2.5e-2 mm² each | below 2e-8 mm², the accuracy of the numerical reference |

The implementation reproduces both cases. Random regions that mix the four curve types satisfy the area identities of
the booleans.

Known limits, which the implementation handles rather than hides. Each operation returns a list of notes with the
places where the last four happen:

- Two curves that coincide within a few `ε` become one: the curve that was added first is kept.
- Parts and holes thinner than about `2 ε` are dropped.
- At tangent curves Newton's method is ill-conditioned. If it does not converge to a point near the grid vertex, the
  nearest points of both curves are used, which may leave a small gap.
- Where two curves are almost parallel, or meet twice in a very short distance, a single crossing may be impossible to
  prove. The result is the same as before, but it is reported.
- The area of each lifted loop is compared with that of its polygon. If they differ by more than the tolerance
  allows, the polygon is returned instead of the curves.

### 4.3 Offsets

An offset is a [Minkowski sum](https://en.wikipedia.org/wiki/Minkowski_addition) with a disc, or an erosion by it: the
strip that the boundary sweeps when it moves is added to the region or removed from it.

1. Offset each curve. Lines and arcs are exact. Béziers and NURBS generally have no rational offset, so they are
   approximated by cubic Béziers, subdividing until the error is proven to be below tolerance. The error is bounded by the
   coefficients of polynomials in the Bernstein basis, calculated with intervals, so it holds for the whole curve and
   not only for some samples (`morphology/offset_bound.rs`).
2. Divide the strip between each curve and its offset into triangles, all with the same orientation. Where the curve bends
   more than the distance allows, the sides of the strip cross, so it is divided there first. Fill the wedges that
   open at corners with arcs (or mitres where requested).
3. Run the region and the triangles through the boolean above and keep the area with positive winding.

The result carries the largest of these errors and of those of the crossings, `Resolved::error`. It does not include the
chords: they decide which boundaries exist, so details smaller than a few `ε` may be merged or dropped.

Collapsing walls, vanishing holes and splitting regions all come out of step 3 with no special cases. Using only the
offset curves instead of the strips is simpler and common, but it is wrong where a curve bends more than the offset
distance allows: a disc of radius 1 offset inwards by 2 would come back as a disc of radius 1.

### 4.4 Where curves come from and where they go

- SVG and DXF contain real curves, and they are preserved.
- STL and most 3MF files contain only triangles, so their sections are polylines. `Region2::with_arcs` recovers arcs with
  a proven Hausdorff distance. It improves output size and motion smoothness but cannot recover detail the mesh has
  already lost. Sections get no Béziers, because their offsets would only be approximate; see
  [0007](decisions/0007-arcs-strokes-and-several-objects.md).
- Each post-processor declares which curves the machine accepts. Everything else is lowered:

```text
NURBS ──► cubic Bézier ──► arcs ──► lines
```

Exact lowering is used where possible (a non-rational NURBS splits exactly into Béziers); otherwise the tolerance applies.
Arcs are widely supported, while splines (`G5`, `G5.2`) depend on the firmware and its configuration, so only Printhor
gets `G5`, if the user wants it. For that, `Path2::with_beziers` joins short movements of the finished paths, with a proven
distance; see [0021](decisions/0021-bezier-curves-for-printhor.md). Lines are always available.

### 4.5 Tolerances

One `Tolerance` value travels explicitly through the pipeline; there are no global epsilons.

| Name | Initial default | Meaning |
|---|---|---|
| `grid` | 1 nm | Grid for the ends of chords in booleans, so that ends that should coincide do |
| `chord` | 1 µm | Flattening error when resolving topology |
| `fit` | 10 µm | Curve fitting and offset approximation |
| `output` | 10 µm | Lowering curves for the machine |

With a 1 nm grid, coordinates up to about 4500 km are whole numbers in an `f64`. Exceeding the range is an error.

### 4.6 Solids

A `Solid` has one topology of shells, faces, edges and vertices, and two kinds of faces:

```rust
pub enum Face {
    Surface(TrimmedSurface), // plane, cylinder, cone, sphere, torus or NURBS, bounded by curves
    Mesh(MeshPatch),         // triangles, from a file or a reconstruction
}
```

- An imported STL is a solid with a single mesh face. A created part has surfaces. Both can be combined.
- Sectioning gives exact curves from surfaces and segments from triangles, all in the same `Region2`.
- A mesh derived from a surface keeps a reference to it and the bound of its error, so curves can be recovered.
- Today every `Solid` is one mesh, also a created one, whose triangles are at most `fit` away from the true surface and may know it.
  Triangles propose the topology and surfaces confirm it. Faces, edges and vertices of their own are the next phases of
  [decision 0025](decisions/0025-triangles-propose-surfaces-confirm.md), which leads to STEP.

**From triangles to a solid.** An STL file repeats the corners of each triangle. Corners at most `grid` apart become one
vertex, found with a hash table of cells. If gaps remain, only the vertices at their borders are joined, at most `fit`
away, so closed surfaces never change. What cannot be repaired is reported with its position: holes, triangles that face
the wrong way, edges with more than two triangles, and parts that touch at a point.

**Sections.** `solid.section(frame)` cuts with any plane, and `solid.sections(frame, heights)` with many parallel ones,
visiting each triangle only where it can be cut.

1. Each vertex is compared with the plane exactly. One that lies on it counts as above, so every triangle is either not
   cut, or cut at exactly two edges. The section at the height of a flat face is therefore the one just below it.
2. The loop continues in the neighbour of each triangle, so it closes without comparing coordinates.
3. At a gap, ends at most `fit` apart are joined. A line that stays open is left out and reported.
4. The loops become a `Region2` with the rule that anything enclosed is inside, which unites parts that overlap.

A crossing is calculated once per edge and rounded only then. Edges inside a flat face give no corner. Where the triangles know their
surface, a run of them becomes the line, circle or ellipse in which the plane cuts it (`geometry/trace.rs`).

**Coincident surfaces.** Before a boolean decides anything, surfaces that differ by less than `grid` become one, and cylinders and
cones on one surface get the same division into triangles (`boolean/shared.rs`). Films that remain after rounding are closed
(`geometry/fold.rs`).

**Selection and repair.** `morphology/selection.rs` finds a surface, a border, a ring or a hole from a point, and makes the plug of a hole;
`passage.rs` finds windows and doors, whose other side is not closed.
`repair.rs` divides what is not manifold, closes holes and turns parts that face the wrong way
([decision 0026](decisions/0026-selection-repair-and-cuts.md)). The selection is geometry, never numbers of triangles, and belongs to the `Session` of
`engine`, not to the document.

**Union, intersection and difference.** `boolean/solids.rs` cuts all triangles at each other with exact numbers, triangulates each
face again, and keeps the pieces that have the wanted volume on one side only, which it finds from the winding numbers of both
solids. Faces in the same plane, solids that touch and surfaces that cross themselves need no special case. Only the corners of
the result are rounded. Triangles that are only a line afterwards are removed (`geometry/sliver.rs`), so that a long chain of
operations does not become slower and slower.

**Making solids.** Extrusion, revolution, cones, balls and rings come from regions and profiles (`morphology/swept_solid.rs`). An
offset is the Minkowski sum with a ball (`solid_offset.rs`). A lattice is an implicit surface turned into triangles with a
certified bound of its error (`lattice.rs`). An outline can follow a path (`path_sweep.rs`), and a thread is a helicoid with the ISO
profile (`thread.rs`).

**Changing solids.** Edges are rounded or chamfered by adding or removing the volume next to them, one tool for each edge, joined at
the corners (`edge_finish.rs`). `reshape.rs` moves points: it refines, deforms, simplifies and adds textures. `detail.rs`
flattens surfaces and removes details. `smoothing.rs` is a low-pass filter for rough surfaces. `side.rs` finds the face that looks in
a direction, also a rough one, so that a shape of a recipe can stand on it (`on`).

**Exact faces.** Each triangle may know the exact surface that it lies on (`geometry/surface.rs`): a plane, cylinder, cone, sphere, torus or
NURBS. Extrusions and revolutions create them, and booleans and movements keep them; other changes leave faces of triangles.
`faces.rs` joins triangles into faces, moves a whole face, and gives the outline of a flat one with exact arcs. Decision
[0017](decisions/0017-exact-faces-and-work-away-from-the-page.md) has the reasons. Decision [0011](decisions/0011-finishing-and-reshaping.md) has the reasons.

**Recipes.** `engine::recipe` describes a part as named dimensions and named steps. `edit_object` replaces a dimension or a step
and makes the part again. A model from a file is a recipe with one step, so it can be drilled or cut too. Jobs keep the recipe,
not the triangles.

## 5. Motion

```rust
pub struct Program {
    pub steps: Vec<Step>,
}

pub enum Step {
    Travel(Travel),           // not engaged with material
    Work(Work),               // engaged
    Event(Event),             // temperature, fan, dwell, homing, retraction, beam, spindle, tool, coolant
}

pub struct Work {
    pub curve: Curve3,
    pub speed: f64,           // mm/s, if the machine allows it
    pub engagement: Engagement,
    pub role: Role,           // outer wall, infill, roughing... for preview and statistics
}

pub enum Engagement {
    Deposit { width: Profile, height: Profile },
    Beam { power: f64, width: f64 },
    Mill { width: f64, .. },
}
```

`Profile` is a value varying linearly with arc length, so variable-width walls need no new structure. The stock and the
part are in the `Blank` of the `Machine`, and the work offset belongs to the output (`gcode::Settings::origin`).

For FDM, a bead of width `w` and height `h` has the cross-section `A = h(w - h) + πh²/4`. Filament advance is
`∫ A ds` divided by the filament area. The planner stores physical bead dimensions; only the post-processor knows about `E`.

### Verification

`motion::verify` checks a `Program` against a `Machine`: finite values, connected curves, the work area, a nozzle that is hot
enough, filament that is not retracted, a beam or spindle in the right state, a nozzle and a head that do not touch the print
(`nozzle.rs`, only if the nozzle is ever lower than the print), the simulation of a cutter, and the certificate below. It returns all problems, or a `Verified` program with its statistics. `gcode::write`
only accepts a `Verified` one.

### Kinematics

`plan_speed` in `kernel::kinematics` assigns a speed to each point of the path within the speed, acceleration and jerk of each axis
([decision 0003](decisions/0003-motion-and-output.md)):

1. Curves are divided into stretches. The direction `d` and the curvature `k` of each one are enclosed in intervals. On each
   axis, the path takes the acceleration `d a + k v²`, which gives the largest speed `v` and change of speed `a`.
2. At a corner, the jump `J` of the velocity is spread over a time `2h`. That takes the acceleration `J / 2h` and leaves the
   path by `‖J‖ h / 4`, so the allowed deviation gives the largest speed there.
3. A backward and a forward pass lower the speed where the machine could not brake or accelerate in time.
4. If the machine has a limit of jerk, this plan is only a ceiling. Below it, ramps with constant jerk cross as many stretches as they
   need (`kinematics/smooth.rs`).

The result includes a certificate: a bound, computed with intervals, of the deviation from the path and of the use of each
limit. The limit of jerk counts along the path and not at corners. It changes the estimated time and the preview, never the
G-code.

### Output

`gcode` lowers curves to lines and, if the machine accepts them, to arcs of at most half a turn, which may rise. Curves of
other kinds become lines within `tolerance.output`, minus the rounding of the numbers. The error of rounding the filament is
carried to the next movement, so the total is right. The parser reads the same commands back for the tests.

### Simulation

Today `motion::verify` simulates a cutter on a field of heights (`HeightField` in `kernel::morphology`), which is complete for three axes; [0019](decisions/0019-lasers-and-milling-machines.md)
tells its limits. The target is more general: removed material is represented by an adaptive signed distance field: an octree that is refined only near the surface. The stock
minus the swept cutter is a maximum of distances. That gives correct signs but only a bound of the distance, so the
error of each cell is stored and compared with the tolerance. The part is compared with the simulated stock to find
gouges and leftover material.

For tools that lean while they cut, `kernel` has this field (`MaterialField`) and collisions that are certain between positions
too (`Obstacles`). `motion::verify` uses both for each `Step::Lean`, after the 3+2 part of the program, and `mill` plans such steps with the
finish `leaning` ([0023](decisions/0023-continuous-five-axes.md)).

## 6. Workspace

```text
slicerin/
├── Cargo.toml            workspace
├── docs/                 architecture, decision records
├── crates/
│   ├── kernel/           geometry kernel, with a module per engine
│   ├── cam/              later: layers, passes, nesting, cutter location; shared by the processes
│   ├── formats/          STL, 3MF  ↔  solids; PLY, XYZ  →  points; later SVG, DXF
│   ├── motion/           Program, statistics, verification, simulation of a program
│   ├── fdm/              FDM settings and planner
│   ├── cut/              later
│   ├── mill/             later
│   ├── gcode/            Program  →  G-code dialects; parser for round-trip tests
│   ├── reconstruct/      point clouds and photos  →  Model
│   ├── engine/           services, document, history, jobs, progress, cancellation, stage dumps
│   ├── cli/              native host
│   ├── mcp/              engine operations for AI clients, through standard input and output
│   └── app/              egui app: native window and browser
├── extension/            manifest and build script of the extension for Claude Desktop
├── tests/                cross-crate integration tests and golden files (own crate)
└── fixtures/             small models with known properties
```

Dependencies point one way only:

```text
app, cli, mcp ──► engine ──► formats, reconstruct, fdm, cut, mill, gcode
                             │
             fdm, cut, mill ───────► cam, motion ──► kernel
             gcode ────────────────► motion
             formats, reconstruct ─────────────────► kernel
```

Process crates never depend on each other. If two need the same algorithm, it moves down into `cam`, or into `kernel` if
it says nothing about manufacturing strategy. Crates are created when work on them starts, not before.

### The kernel

Four mathematical domains are never mixed:

| Domain | Question | Modules |
|---|---|---|
| Topology | What is connected to what, and what is inside? | `topology` |
| Geometry | Where is it, and where do things meet? | `geometry`, `boolean`, `distance` |
| Morphology and manufacturing | What does a tool cover, add or remove? | `morphology` |
| Kinematics | How does it move, how fast, and does it collide? | `kinematics` |

They are the engines of one crate, over a common numerical base ([decision 0002](decisions/0002-kernel-modules.md)):

```text
5  Manufacturing    cam::planar                        cam::multiaxis
                    slicing, nesting, offset passes,   cutter location, swept volumes,
                    cutting                            tool orientation, collision checks
   ────────────────────────────────────────────────────────────────────────────────
1  Interface        root of `kernel`: common types and all services
2  Engines          kinematics
                    morphology
                    boolean          distance
                    geometry
4  Acceleration     spatial
   Common types     primitives: Point, Vector, Transform, Tolerance
3  Robustness       numeric          topology (needs no numbers)
```

A module only uses modules below it. `cam` decides the strategy, and takes swept volumes from `morphology` and
collisions from `kinematics`.

| Module | Services | Today | Later |
|---|---|---|---|
| `numeric` | Decisions independent of rounding | Adaptive orientation, intervals, lazy exact numbers | Algebraic numbers `a + b√c` if needed |
| `topology` | Connectivity, incidence, orientation, components, holes | Winding rules, half-edges, meshes and their defects | B-rep |
| `primitives` | Points, vectors, rotations, transforms, planes, boxes | Complete for `f64`; exact points, planes and rotations | – |
| `spatial` | Candidates that may touch or be near | Bounding volume hierarchy, welding of points with a hash table, k-d tree of points | GPU |
| `geometry` | Evaluate, split, measure and convert shapes | Curves in the plane and in space, NURBS, helices, paths, regions, solids made of triangles, arcs and Bézier curves for polygons, exact surfaces of triangles | |
| `boolean` | Regularised union, intersection, difference; clipping | 2D and 3D with exact arrangements, hatching, plane sections of solids | – |
| `distance` | Closest point, inside or outside, deviation | Point location in a region, with the winding rule of `topology`; ways around its edge; middle lines of narrow places; closest point of a mesh, and the height of what looks up | Distance fields |
| `morphology` | Offset, Minkowski sum, swept volume, tool compensation, removed material | Offsets of curves, regions and solids; extrusion, revolution, sweeps, threads and lattices; finished edges, changed surfaces and moved faces; selection of holes, surfaces and borders, and repair; shapes of cutters, where they touch a surface, and what they remove; free places for footprints | Adaptive field of removed material |
| `kinematics` | Rigid motion in time, limits, collisions | Speed along a path, with a certificate; rotary tables and heads that tilt, also while they turn | Collisions |

`Tolerance` and the notes about lost accuracy are part of the interface: every service that approximates takes the first
and returns the second.

There are two levels of services. Those of the kernel are pure functions on shapes. Those of `engine`, below, are
complete tasks on a document, and are the ones that MCP exposes.

### Extending with a process

Each process crate exposes its settings and one function:

```rust
pub fn plan(input: &FdmInput, settings: &FdmSettings, monitor: &dyn Monitor) -> Result<Program, PlanError>;
```

`engine` dispatches over the enum `Profile` ([0019](decisions/0019-lasers-and-milling-machines.md)). There is no plugin trait: the set is small and known, and an enum
keeps settings typed. `Monitor` is defined in `cam`. It receives progress, diagnostics and the stages of each layer, and
answers whether the job was cancelled.

`fdm` cuts the solid into layers, surrounds each connected part with walls, fills completely what the neighbouring layers
leave uncovered, fills the rest with a pattern, and visits everything by the nearest neighbour. Decision
[0004](decisions/0004-printing-and-services.md) explains the widths and distances of the beads, and
[0006](decisions/0006-print-quality.md) the seams, bridges, supports, patterns, travels and cooling. All objects of a
document are planned together: their sections are united first, so later stages know nothing about objects.

With `solid_infill_pattern = continuous`, `fdm/src/continuous.rs` fills each connected area without gaps with a single bead, which goes from some lines to the next
along a strip at the edge ([decision 0030](decisions/0030-continuous-solid-infill.md)).

`Solid::overhangs` (`kernel::morphology`) finds what hangs in the air, and which of it is a bridge; `engine/src/operations/supports.rs` keeps the choice of the user
as points in the coordinates of the recipe. `fdm/src/support.rs` plans the supports of all layers before the first one is planned, as sheets of lines or as branches
(`organic.rs`), cuts off what stands on nothing and lets them go on up until they touch the part ([decision 0029](decisions/0029-supports.md)).

With `layer_shape = conformal` the layers follow the top of the part ([decision 0027](decisions/0027-curved-layers.md)). `LayerField` (`kernel::morphology`)
moves the parts to a space in which these layers are flat, `fdm` plans there, and `fdm/src/curved.rs` moves the program back. `motion::verify`
then follows what is printed on a field of heights (`Printed`) and refuses the program if the nozzle or the head touches it.

Not all surfaces of a part can be followed at once: the level end of a chimney stands in a roof with a slope, and a bow may rise more than the room
below the head. The field follows the largest area exactly and lets the rest give way completely, instead of making everything a little wrong. Each
surface that it follows is where a layer ends. The limits of slope, height and room always hold, before `motion::verify` checks them again.

With `layer_shape = antialiased` the layers are flat, and `fdm/src/antialias.rs` moves the beads that nothing covers in the finished program
([decision 0028](decisions/0028-z-antialiasing.md)). `Tops` (`kernel::distance`) knows the height of the surface, and `Locator::distance` how far a bead is from what the
next layer covers.

### Services and common models

Decided in [0001](decisions/0001-exact-kernel-and-services.md). `engine` offers services. Each groups related
operations, and all of them share the same models.

| Service | Operations |
|---|---|
| Documents | Create, open, save, list objects, undo, redo |
| Exchange | Import STL, 3MF, PLY and XYZ, later SVG and DXF; export 3MF and STL |
| Inspection | Measure, section, check validity, render a preview |
| Placement | Move, rotate, scale, arrange by boxes or by outlines |
| Construction | Primitives, extrude, revolve, booleans, offset, cut with a plane or a box |
| Selection | Select a hole, surface, ring, loop or the defects of an object; list its holes; fill, repair or change what is selected |
| Planning | Settings, plan a job for a process; compare alternatives |
| Verification | Limits, collisions, simulation, certificates |
| Output | G-code for a machine |
| Reconstruction | Point clouds and images to a solid |

| Common model | Meaning | Defined in |
|---|---|---|
| `Model`, `Solid`, `Region2`, `Path2` | Geometry | `kernel` |
| `Tolerance`, `Note` | Requested accuracy, and where it was not reached | `kernel` |
| `Program` | Machine motion | `motion` |
| `Document` | Objects, their placement, settings and history | `engine` |
| `Diagnostic` | A warning with a code, an object and a position | `engine` |

Rules for every operation:

1. It is a function from a serialisable request to a serialisable response. Both have documented fields with units and a
   JSON Schema derived from the Rust type.
2. It refers to objects by stable identifiers and never needs a pointer, a window or a file path of the host.
3. It declares whether it only reads, changes the document or destroys something, and whether repeating it has a further
   effect.
4. A change is a command in the history, so it can be undone and replayed ([command
   pattern](https://en.wikipedia.org/wiki/Command_pattern)).
5. Errors say what was wrong and which values would be accepted, because the caller may be a program.
6. Large results are returned as an identifier and a summary. The content is read separately.
7. Long operations report progress and can be cancelled.

What a host only needs to draw, `Session::triangles` and `Session::preview`, is not an operation: it consists of flat lists
that go to the graphics card or to another thread, and are too large for JSON.

Services do not call each other. Shared logic moves down to the crates below.

### AI integration

Decided in [0009](decisions/0009-ai-clients.md). `mcp` exposes `engine` operations as
[Model Context Protocol](https://modelcontextprotocol.io) tools. It translates and
validates messages, and contains no slicing logic. The correspondence is direct: an operation is a tool, its types are the
input and output schemas, what it declares about its effects are the tool annotations, and the models are resources. Tools
that build objects and tools that operate the program follow the same rules.

- An AI service only proposes operations. They are validated, can be undone, and are recorded in the job file, so replaying a
  job needs no AI and stays deterministic.
- In the browser, `app` registers a safe part of the operations as tools of the page, after the user allows it.
- AI is optional. Nothing leaves the device until the user connects a service and accepts it.
- A client that can show pages in the conversation gets a view in 3D ([0020](decisions/0020-extension-for-claude-desktop.md)): `engine` writes a
  `Scene`, `mcp` passes it on, and `slicerin-viewer`, a second program of `app`, draws it.
- No tool can bypass the verification described in section 11.

### Reconstruction

Decided in [0013](decisions/0013-point-clouds.md) and [0014](decisions/0014-photos.md). `reconstruct` turns measurements into an
ordinary `Model`: photos → point cloud → mesh. The rest of the pipeline does not know that a model was reconstructed. The report says which areas
were guessed, because a plausible surface is not a measured one.

| Module | Work |
|---|---|
| `samples` | Even density, outliers, noise, directions of the points |
| `align` | Puts several scans together |
| `orient` | Decides which side is the outside |
| `field` | The function that is positive inside, on a sparse grid |
| `surface` | The triangles where this function has its middle value |
| `photos` | Points from photos of an object on a printed sheet: marks, cameras, matching of pairs, and what they agree on. `outline`, `cut` and `hull` complete plain and shiny surfaces from the outlines. `sight` judges each photo while they are taken |

A scan and a set of photos are shapes of a recipe. A host with an interface calls `Session::defer_scans`; then an operation that needs
something that takes long (a surface, a part with more than a few simple steps, a large file) answers `NeedsScan` with the work to do
(`recipe/away.rs`), and the host repeats the operation when a worker has finished.

## 7. Browser and native hosts

The app uses `egui`/`eframe`, so the same UI runs as a native window (with an ordinary debugger) and in the browser. Decided
in [0005](decisions/0005-browser-app.md).

| Part of `app` | Contents |
|---|---|
| `studio` | What the user works on: a `Session`, the files, the values being edited and the latest result. No drawing |
| `job` | `Job`, `JobRunner`, and `slice`, which repeats a job file from the start |
| `host` | What the interface needs from its system: files and jobs. Answers arrive as messages |
| `chat` | The conversation with Claude: what was said, which tool or call comes next. No drawing and no network |
| `claude` | The only connection with Claude, or with a server of the user that has the same API, through its SDK |
| `simple` | Fewer and flat tools for the small model of such a server, translated to the operations of `engine` |
| `ui`, `theme` | Pages and panels, in the style of Printhor Studio |
| `view` | Camera, picking, the cut that the user moves, and the `wgpu` scene |
| `native`, `thread` | The host of the native window |
| `web`, `worker` | The host in the browser |
| `printer`, `ui/printer`, `web/serial.js` | Work by USB: the shared `Stream` of `gcode` with its protocols (Marlin, Printhor, GRBL), its card, and the port of the browser |
| `language` | Translations of the interface; everything else is in English |
| `accessible`, `text_view`, `web/text-view.js` | The interface as HTML elements, made from the tree of AccessKit |
| `saved`, `ui/saved` | Settings that the user keeps under a name |

- Slicing never runs on the UI thread. Natively it uses a thread; in the browser, a Web Worker with its own wasm
  instance. Both sit behind one small `JobRunner` interface with serialised messages.
- A busy worker cannot read messages, so cancelling in the browser terminates all of them and starts one again. Natively,
  it sets a flag read by `Monitor`.
- Layers are planned in groups by several threads, or by up to eight workers. Each worker opens the same job, the page gives a
  group to whoever is free, and the first worker puts them together (`Session::prepare_plan` and `finish_plan`). This avoids
  `SharedArrayBuffer` and the special HTTP headers it requires. Decided in [0008](decisions/0008-performance.md).
- The page keeps the document and runs its small operations. Everything else, also a part of an operation, is a job, and what the user
  does meanwhile waits in a queue (`studio.rs`). A job goes to the worker as a job file with its models, so the
  worker does the same as `slicerin slice --job`.
- Files are read and saved locally through browser APIs. Settings live in browser storage. A service worker keeps the app
  itself, so it starts without a network.
- The preview can also follow the nozzle, by time or segment by segment. The times come from `Verified::timeline`, the same
  motion that has the certificate.
- On a phone (`Room::Upright`, `Room::Low`) the page takes the place of the scene where that shows nothing, the header has a menu, and controls
  have sizes for fingers.
- The preview renders curves flattened to screen tolerance; it never modifies the `Program`.

## 8. Dependencies

| Crate | Purpose | Contained in |
|---|---|---|
| `i_overlay` | Reference for results and speed of booleans | tests of `kernel` |
| `dashu-ratio` | Rational numbers of any size | `kernel::numeric` |
| `schemars` | JSON Schema of the operations | `engine`, and the crates that define their types |
| `base64` | Files inside JSON requests; the data of the view in 3D | `engine`, `mcp` |
| `flate2` | Compresses the data of the view in 3D | `mcp` |
| `postcard` | Planned layers from one worker to another; scenes for the view in 3D | `engine` |
| `rmcp` | Official SDK of MCP, only as the client in tests | `mcp` |
| `robust` | Exact orientation predicate | `kernel::numeric` |
| `libm` | Same mathematical functions natively and in wasm | `kernel` |
| `serde`, `serde_json` | Settings, jobs, stage dumps, worker messages | all |
| `thiserror`, `tracing` | Errors and logs | all |
| `eframe` | UI and rendering, with `wgpu` inside | `app` |
| `anthropic` | Official SDK for the chat with Claude; `fetch` in wasm, `tokio` and TLS in Rust natively | `app` |
| `futures-util` | Stops a call to Claude | `app` |
| `image` | The icon; pictures for AI clients as PNG | `app`, `engine` |
| `bytemuck` | Numbers as bytes for the graphics card | `app` |
| `rfd` | File dialogs of the native window | `app` |
| `proptest` | Property tests | dev only |

`dashu-ratio`, `robust` and `eframe` were checked to compile for `wasm32-unknown-unknown`. Vector and curve types are our
own: they are the heart of the project, must be easy to read, and no single crate covers all four curve types with typed
points. Third-party types never appear in a public API of `kernel`.

`proptest` needs `default-features = false, features = ["std"]`: its default process-forking support does not build for wasm.

## 9. Debugging

- **Native first.** The CLI and the native app run exactly the code that runs in the browser.
- **Stage dumps.** `slicerin slice part.stl --dump out/ --layer 42` writes each stage (section, walls, solid, infill, bridges, supports, motion) as
  JSON and as SVG with real curves, control points and direction arrows.
- **Reproducible jobs.** A job file contains the settings and a reference to the input. A bug seen in the browser can be
  exported and replayed with the CLI.
- **Diagnostics are data.** Each one carries a code, a layer, a position, the numbers that it was decided with
  (`Evidence`) and, if it has one, a size, so the UI, CLI and tests show the same thing. `engine` groups them into places, with the cause, the advice and whether they affect the
  print (`Severity`), and `app` marks the places in the scene and
  follows the path to the movement that each one is about (`Session::occurrences`,
  `Preview::movement_near`).
- **In the browser**, a panic hook and `tracing` write to the console, and debug builds keep symbols.

## 10. Testing

| Level | What | Where |
|---|---|---|
| Unit | Each function, against closed-form answers | next to the code |
| Property | Invariants over random input (below) | next to the code |
| Structure | Modules only depend on those below them | `crates/kernel/tests/layers.rs` |
| Integration | Model → `Program` → G-code on fixtures | `tests/` |
| Golden | Reviewed G-code of small models | `tests/golden` |
| Parity | Native and wasm produce identical G-code | the golden tests, on both targets |
| Interface | Pages, fields and gestures, without a window | `crates/app/tests/ui.rs` |
| Browser | Load, slice, download and cancel, without a network | `tests/browser/smoke.mjs` |
| Fuzz | Parsers and sections never panic on arbitrary bytes | `crates/formats/fuzz` |

Core invariants:

- Splitting, reversing or converting a curve preserves its points, within tolerance where the conversion is approximate.
- Flattening error never exceeds the requested tolerance.
- `area(A ∪ B) + area(A ∩ B) = area(A) + area(B)`.
- A lazy decision always agrees with rational arithmetic, also for degenerate input.
- An error never exceeds its certified bound.
- Every point of an offset boundary lies at distance `|d|` from the original boundary, within tolerance.
- Section areas integrate to the mesh volume.
- Parsing the generated G-code reproduces the `Program`'s path and deposited volume within `output` tolerance.
- No working move leaves the machine volume.
- A simulated motion never exceeds the deviation, speed and acceleration of its certificate.

Native/wasm parity needs care: `sin`, `cos` and similar functions may differ between platforms. `kernel` therefore uses
one implementation (`libm`) everywhere, and `clippy.toml` rejects the standard ones.

## 11. Safety

Cutting and milling can damage machines and injure people. Before either is released, `motion` must verify that rapids
do not cross stock, that moves stay within the machine limits, and that the spindle or beam is in the right state. A
program that fails verification is not exported.

## 12. Out of scope for now

Control of a machine beyond moving it by hand and sending it a program by USB, and cloud features. STEP is a goal and comes with the B-rep
([decision 0025](decisions/0025-triangles-propose-surfaces-confirm.md)).

## 13. Open decisions

| Question | Current position |
|---|---|
| First cutting technology | Laser |
| Exact line and circle intersections (`a + b√c`) | Certified intervals are enough so far; add them if slicing needs them |
| Own B-rep or an existing crate such as `truck` | Own topology; evaluate reusing surfaces |
