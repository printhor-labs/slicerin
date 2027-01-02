![Minimum Rust: 1.100](https://img.shields.io/badge/Minimum%20Rust%20Version-1.100-green.svg)
![CI](https://github.com/printhor-labs/slicerin/actions/workflows/ci.yml/badge.svg)
[![Coverage Status](https://coveralls.io/repos/github/printhor-labs/slicerin/badge.svg?branch=main)](https://coveralls.io/github/printhor-labs/slicerin?branch=main)
[![Slicerin](https://img.shields.io/badge/Slicerin-open-blue.svg)](https://printhor-labs.github.io/slicerin/)
![FDM: beta](https://img.shields.io/badge/FDM-beta-f5b84b.svg)
![Laser: alpha](https://img.shields.io/badge/Laser-alpha-e05d44.svg)
![CNC: alpha](https://img.shields.io/badge/CNC-alpha-e05d44.svg)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)

<p align="center">
  <img src="docs/logo/slicerin-logo.svg" alt="Slicerin" width="400" />
</p>

<h3>Slicerin: From 3D models, drawings, scans and photos to G-code, entirely in your browser</h3>

<h5><p align="center"><i>If you are using this product or like the project, please <a href="https://github.com/printhor-labs/slicerin/stargazers">★</a> this repository to show your support! 🤩</i></p></h5>

> [!WARNING]
> **Slicerin is a beta for 3D printing (FDM), and an alpha for lasers and CNC milling.** It can still fail while it runs. Parts have been printed with the firmware Printhor, but none has been cut or milled yet. Save your work often,
> look at the layers and check the G-code before you print, and never leave the machine alone. It comes without any
> warranty.

# Overview

Slicerin turns geometry into machine motion: 3D printing, cutting with a laser and milling with three axes. It is written in Rust and is
meant to run entirely in the browser as WebAssembly. The native builds run the same code and exist mainly for debugging.

Please consider supporting printhor-lab with a donation

<a href="https://liberapay.com/printhor-labs/donate">
  <img src="https://liberapay.com/assets/widgets/donate.svg" alt="Liberapay">
</a>

## Status

| Machine | Status |
|---|---|
| FDM (3D printing) | Beta |
| Laser | Alpha |
| CNC (milling) | Alpha |

The web app and the command line turn STL and 3MF files, and point clouds of scanners, into G-code for printers with Marlin, Klipper or Printhor, and these files or SVG and DXF drawings into G-code for lasers and milling machines with GRBL. See
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the design and [docs/decisions](docs/decisions) for the reasons behind it.

## Features

| Maturity | Meaning |
|---|---|
| **Verified** | It works and has been tested |
| **Beta** | It is complete and passes the automated tests, but needs more use in practice |
| **Alpha** | It is incomplete, or has hardly been tried outside tests and simulations |

| Feature | What it does | Maturity |
|---|---|---|
| Scan reconstruction | Cleans and aligns point clouds (PLY, XYZ), closes them into a solid, and reports which areas were measured and which were guessed | **Verified** |
| Curved toolpaths | Keeps curves from the model to the G-code: arcs (`G2`/`G3`) and, for Printhor, Bézier curves (`G5`), with a proven limit of the error; validated by printing with Printhor | **Verified** |
| AI integration | Lets an assistant make, change, check and slice parts: MCP server, extension for Claude Desktop, and chat in the app, tested with the real API of Claude | **Verified** |
| Exact geometry kernel | Booleans, offsets and sections of regions and solids, whose decisions never depend on rounding; round faces keep their exact surface, and their sections are circles and ellipses. STEP cannot be read or written yet | **Beta** |
| Geometry repair and treatment | Finds and repairs open borders, edges with more than two triangles and parts that face the wrong way, drops triangles without area, unites bodies that overlap and resolves surfaces that cross themselves. Hardly tried with damaged files from practice, and not measured with extremely large models | **Beta** |
| Selection and cuts | Selects holes, also windows and doors, surfaces, rings, loops and defects, by a click or from an assistant, and offers what can be done with them: fill, make a part that fits, move, smooth, round, chamfer or repair. Cuts with a plane or a box that moves in the scene | **Beta** |
| Part creation | Parts from named dimensions and steps: primitives, extrusions, threads, lattices, round edges, textures, and faces that can be moved | **Beta** |
| 3D printing | Walls of variable width, infill patterns, solid infill in one stroke (only tried in simulation), bridges, supports, brim, seams and cooling, for Marlin, Klipper and Printhor; parts have been printed with Printhor | **Beta** |
| Overhangs and supports | Colours what hangs in the air, and lets you choose which overhangs get supports: all, none or one by one, without those that are only bridges. Supports are lines or branches like a tree. What would start in the air is cut off, with a warning. Only tried in simulation in this form | **Beta** |
| Export for diagnostics | If the parts cannot be sliced, a ZIP file with the smallest piece that still fails and the settings, found by slicing pieces again and again; also in the command line and for assistants | **Beta** |
| Curved layers (CLFDM) | Layers that follow a top that is almost level, so that it has no steps, with a check that nozzle and head do not touch the print. Only tried in simulation; no part has been printed with it yet | **Beta** |
| Z anti-aliasing | Flat layers whose visible beads rise and sink to the surface, so that gentle slopes have lower steps. Only tried in simulation; no part has been printed with it yet | **Beta** |
| Own G-code and filament control | Your commands before and after a print, with names that become values, firmware retraction (`G10`), pressure advance (`M900`), and filament as a volume for Printhor (`M200`). Only tried in simulation | **Alpha** |
| Settings of the machine | Reads the settings and abilities of Marlin or Printhor by USB (`M503`, `M115`), shows what differs and takes it over. Only tried with simulated machines | **Alpha** |
| Verified motion | Plans speeds within the limits of speed, acceleration and jerk (S-curves) of the machine, and checks each program before it writes G-code | **Beta** |
| Browser app | Opens, places, slices and previews parts without a network, in English and Spanish, and on a phone | **Beta** |
| Accessible version | The same functions for the keyboard and screen readers; people with screen readers have not tried it yet | **Beta** |
| Photo reconstruction | Makes a part from photos around an object on a printed sheet; tried several times with real photos, but its exactness has not been measured | **Beta** |
| Printing by USB | Sends the G-code from the browser to the printer, with a dry run and step by step; tested on a printer with Printhor, and with Marlin only simulated | **Verified** |
| Lasers and mills by USB | Sends the G-code to a machine with GRBL or Printhor, and moves it by hand; tried with simulated machines only | **Alpha** |
| Laser | Cuts and engraves SVG and DXF drawings, with kerf compensation, leads, tabs, several passes and nesting | **Alpha** |
| Milling with three axes | Roughing, also with an even load of the cutter, pockets, contours, drilling and 3D finishing, with simulated material and collisions | **Alpha** |
| Milling with five axes | Mills the sides of a part (3+2) or moves all axes at once, with tables, chucks or heads that tilt; collisions with the frame of the machine are not checked yet | **Alpha** |

## Structure

| Crate | Contents |
|---|---|
| `crates/kernel` | Geometry kernel: numbers, topology, geometry, booleans, distances, morphology and kinematics, each in its own module |
| `crates/formats` | File formats: STL and 3MF, drawings in SVG and DXF, and point clouds in PLY and XYZ |
| `crates/reconstruct` | From the points of a scanner, or from photos, to a closed solid |
| `crates/cam` | Manufacturing strategy shared by all processes: layers, progress and diagnostics |
| `crates/motion` | Machine programs of any process: statistics and verification |
| `crates/gcode` | G-code for Marlin, Klipper, Printhor and GRBL, and a parser to check it |
| `crates/fdm` | 3D printing: settings, walls, infill, bridges, supports, cooling and the order of the beads |
| `crates/cut` | Lasers: kerf, leads, bridges, engraving and the order of the cuts |
| `crates/mill` | Milling with three axes: roughing, contours, drilling, finishes, bridges |
| `crates/engine` | Services over a document, used by every host: import, inspect, plan, write |
| `crates/cli` | Command line |
| `crates/app` | User interface, for the browser and for a native window |
| `tests` | Tests from a model to G-code, with golden files |

## Requirements

- [Rust through rustup](https://rustup.rs). `rust-toolchain.toml` selects the compiler version, components and wasm target.
- [Trunk](https://trunkrs.dev), to build and serve the web app.
- Node.js and `wasm-bindgen-cli`, only to run the wasm tests. The browser test needs Chrome and Node.js 22 or later.

```sh
cargo install trunk --locked
cargo install wasm-bindgen-cli --version 0.2.130 --locked
```

The `wasm-bindgen-cli` version must match the `wasm-bindgen` version in `Cargo.toml` exactly.

## Build & Run

Please consider omiting --release for debug and development

```sh
trunk serve --release                       # web app, at http://127.0.0.1:8080
cargo run -p slicerin-app --release         # the same app in a native window
cargo run -p slicerin-cli --release         # command line
```

## Build

```sh
trunk build --release                      # static site in dist/
cargo build --release -p slicerin-cli      # target/release/slicerin
cargo build --release -p slicerin-app      # target/release/slicerin-app
```

## Validate the installation

1. The command line reports its version:

   ```console
   $ cargo run -q -p slicerin-cli -- --version
   slicerin 0.1.1
   ```

2. Logs go to standard error, separate from results. This discards the results and shows only the log:

   ```console
   $ RUST_LOG=debug cargo run -q -p slicerin-cli 2>&1 >/dev/null
   ... DEBUG slicerin: no command given, printing help
   ```

3. The interface draws correctly in both targets. Each command should end with `shows_name_and_version ... ok`:

   ```sh
   cargo test -p slicerin-app --test ui
   cargo test -p slicerin-app --test ui --target wasm32-unknown-unknown
   ```

4. With `trunk serve` running, <http://127.0.0.1:8080> shows "Slicerin", "Version 0.1.1" and an empty bed. It needs a browser with WebGPU or WebGL 2.

5. A model is read and cut. The plate measures 40 x 20 x 10 mm and has a square hole of 10 mm, so its volume is
   7000 mm³ and each section has 700 mm²:

   ```console
   $ cargo run -q -p slicerin-cli -- inspect fixtures/plate.stl
   size       40.000 x 20.000 x 10.000 mm
   ...
   volume     7000.000 mm³
   closed     yes
   $ cargo run -q -p slicerin-cli -- section fixtures/plate.stl --layer 3
   layer      3 of 50
   z          0.5000 mm
   area       700.000 mm²
   ...
   ```

   With `--svg` it draws the section instead. Open the file in a browser:

   ```sh
   cargo run -q -p slicerin-cli -- section fixtures/plate.stl --layer 3 --svg > layer.svg
   ```

6. A path becomes G-code. This example writes a tube of 40 mm in diameter and 20 mm high, with a wall of one bead that rises
   without stopping. Its length is 100 turns of `2π · 20 mm`, and its volume that length times 0.0814 mm²:

   ```console
   $ cargo run -q -p slicerin-gcode --example tube > tube.gcode
   length        12566.4 mm
   volume        1023.1 mm³
   time          314 s
   ...
   ```

   Any G-code viewer can open `tube.gcode`. It has no start sequence, so do not send it to a printer.

7. A model becomes G-code. The report shows what it needs:

   ```console
   $ cargo run -q -p slicerin-cli -- slice fixtures/cube.stl -o cube.gcode
   layers     100
   ...
   ```

## Slice in the browser

Open or drop STL, 3MF, SVG, DXF, PLY or XYZ files, check the pages of the printer, the filament and the process, and press **Slice**. Nothing leaves
the computer, and after the first visit it also works without a network. **Save job** gives a file that the command line
repeats, next to the model:

```sh
slicerin slice --job part.json -o part.gcode
```

### Lasers and milling machines

The card **Kind of machine**, on the page of the machine, chooses between **3D printing**, **Laser cutting** and **Milling**. The other pages then show the
settings of that machine, and those of the others are kept. The last page calculates the path instead of the layers.

- A **laser** follows the lines of an SVG or DXF drawing, or the outline of a flat part. Closed lines are cut, open lines are drawn on the surface, and
  areas with a colour inside are cut or, with `filled` = `engrave`, filled with lines.
- A **milling machine** removes everything around the part, level by level, and a second cutter can finish slopes. Z = 0 is the top of the
  material, and `origin` says where X and Y begin. With `clearing` = `adaptive` the load of the cutter
  stays even. The page "Tools" keeps your cutters with their speeds for other projects. The whole program is simulated first: it is
  not written if a tool would hit the part or the material. The scene shows the material and the tool at each moment, and in colours how the result differs from
  the part.

The command line does the same with the setting `profile`:

```sh
echo '{ "profile": "laser" }' > laser.json
slicerin slice sign.svg --settings laser.json -o sign.gcode
```

The G-code is for GRBL or Printhor (setting `controller`). Download it, or send it by USB with the card **Work by USB**, which also moves
the machine by hand, sets the origin and waits when a tool must be changed. **No real machine has run it yet**, and the values at first are
only a start for soft material: use those for your material and your cutter, and try the program with the beam off or in the air.

If the machine has rotary axes, the part is also milled from its sides. Choose them in the settings:

```sh
cat > mill.json <<'JSON'
{ "profile": "mill", "mill": {
  "rotary": { "axes": "ac" }, "machine": { "max_height_mm": 200 },
  "cutter": { "diameter_mm": 6, "length_mm": 60, "cutting_length_mm": 40 } } }
JSON
slicerin slice part.stl --settings mill.json -o part.gcode
```

`a` is a chuck about X, and `ac` and `bc` are tables that turn and tilt. Slicerin finds the sides that are needed and turns the part between them. The
origin of the G-code is where the axes meet. The cutter must be long enough to go around the part
from above; otherwise the program is refused, and the message says how long. The part stays on a foot of material, `foot_mm`, which you cut off at the end. This needs a
controller with rotary axes, such as grblHAL or FluidNC; the original GRBL does not have them, and Printhor not yet.

For round or carved parts, also with overhangs, all axes can move while the tool cuts. Set the finish to `leaning` and use a finisher with a ball end:

```json
{ "profile": "mill", "mill": {
  "rotary": { "axes": "ac", "first_speed_deg_s": 30, "table_speed_deg_s": 60, "max_turns": 1 },
  "machine": { "max_height_mm": 200 },
  "cutter": { "diameter_mm": 6, "length_mm": 60, "cutting_length_mm": 30 },
  "finisher": { "diameter_mm": 6, "corner_radius_mm": 3, "length_mm": 60, "cutting_length_mm": 30 },
  "process": { "finish": "leaning", "scallop_mm": 0.05 } } }
```

The sides are milled first. Then the ball goes around the part and leans away from the wall, and passes farther away come first where too much is
left. Tool and holder are checked against the part, the foot and the table between all positions. In this part of the G-code each movement has its time
(`G93`). `max_turns` is how far the table may turn before it has to come back. Between the part and the foot stays a neck as high
as the radius of the ball, so that the lower edge is finished too. Surfaces that are almost level or look down get parallel lines. The calculation takes from some seconds to minutes. The scene shows how the tool moves around the part and what is left of the material.

If the head tilts the spindle, say so with `place`: `head_and_table` (it tilts by A or B, and the table turns by C) or `head` (it does both). Measure how far its axis is
above the lower end of the holder, `pivot_mm`:

```json
{ "profile": "mill", "mill": {
  "rotary": { "axes": "bc", "place": "head_and_table", "pivot_mm": 150 },
  "machine": { "controller": "printhor", "bed_width_mm": 900, "bed_depth_mm": 900, "max_height_mm": 600 } } }
```

With `ram_diameter_mm` and `ram_height_mm`, the part of the head above the pivot, which does not tilt, is checked too.

The origin of the G-code is then on the table, at its axis, for the tip of the tool with the head upright. Slicerin calculates where the linear axes have to be, so the
controller must not compensate the pivot itself (no RTCP, `G43.4`). The lengths of the tools in the settings must be the real ones. The firmware Printhor
does not have rotary axes yet and ignores them: by USB such a program is refused until the firmware announces them, and a file must not be run.

Set `head_diameter_mm` and `head_height_mm` of the machine, so that the wide part of the spindle above the holder is checked too.
Try it in the air first.

### Solid infill without stops

The infill without gaps, such as the top and the bottom, consists of parallel lines. Behind a hole or a corner the nozzle has to stop and start again at another
place. With `solid_infill_pattern` = `continuous` (page of the process), it prints a line around the area too and uses it to get from some lines to the
next ones, so each connected area is a single bead:

```json
{ "process": { "solid_infill_pattern": "continuous" } }
```

Where the nozzle passes twice, each pass has half of the material. Areas that are apart still need a travel between them, and bridges always have lines.

### Curved layers (CLFDM)

Flat layers leave steps on a surface that is almost level. With `layer_shape` = `conformal` (page of the process), the layers follow the top of the part instead:
each one rises and falls with the surface, thinner at some places and thicker at others, so that the top has no steps.

```json
{ "process": { "layer_shape": "conformal", "min_layer_height_mm": 0.05, "max_layer_height_mm": 0.3 },
  "machine": { "nozzle_length_mm": 8, "head_diameter_mm": 50, "nozzle_tip_mm": 1, "nozzle_cone_deg": 90 } }
```

- **What limits it**: the height of a layer, its slope (`max_layer_slope_deg`, and less for a wide tip or thin layers), and the room below the head. A layer
  rises less than `nozzle_length_mm` within the radius of the head. Measure your nozzle and your head: these four values decide how much is followed.
- **What it follows**: the highest surface at each place. If not everything fits, the largest area is followed exactly and the rest keeps its steps, with a message.
  Steep surfaces and those below another one always keep them.
- **What is safe**: the first layer stays flat, and no G-code is written if the nozzle or the head would touch the print. **No part has been printed with it
  yet**, so watch the first one.

### Z anti-aliasing

With `layer_shape` = `antialiased` the layers stay flat. Only the beads that nothing covers, the treads of the steps, rise and sink to the surface of the part,
by at most half a layer, with as much more or less material as they are thicker or thinner:

```json
{ "process": { "layer_shape": "antialiased", "min_layer_height_mm": 0.05, "max_layer_height_mm": 0.3 }, "machine": { "nozzle_tip_mm": 1 } }
```

- **When to use it**: for gentle slopes on parts that are otherwise steep, tall or detailed, or if the head has too little room for curved layers. Those remove
  the steps of a large smooth top better. A level top between two layers also gets its exact height.
- **What limits it**: `min_layer_height_mm`, `max_layer_height_mm` and `max_layer_slope_deg`. A wide tip of the nozzle and thin layers allow less slope. Steep surfaces
  do not change, nor do surfaces that look down, bridges and supports.
- **The printer**: Z moves to and fro within a layer, so it must not have backlash. With Printhor, turn on `with-z-antialiasing` in Printhor Studio: it limits the jumps of
  the speed of Z (`M205 Z`) and keeps Z in time with input shaping. **No part has been printed with it yet.**

### Overhangs and supports

The tool **Supports** over the scene colours what hangs in the air: with supports, without them, and bridges. A click on a surface adds or removes its
supports, and **Mark all**, **Clear all** and **Automatic** change all of them at once. The choice belongs to the part, also when it is turned.

- **Bridges** (`support_skip_bridges`, on at first): surfaces held at both ends, up to 30 mm long, are left out when all are marked at once. A click still
  adds them.
- **Form** (`support_style`): `lines` is firmer and best for large level areas; `organic` makes branches that need less material and touch the part less.
- **Gap** (`support_air_mm`, 0 at first): the supports touch what they hold up. If they are hard to remove, try 0.1 or 0.2 mm. The older settings
  `support_gap_layers` and `support_gap_mm` are read and ignored.
- **Hold on to the supports** (`support_ties`, `support_tie_height_mm`): at regular heights, a line joins each support with the nearest place of the outline of
  the part, up to 15 mm away. It leaves small marks.
- **What has nothing below it** is not printed: a support that would start in the air is cut off from there up, and a warning shows the place.

Below a steep slope a support only touches the edge of each step, because the wall of the part is beside it.

### Prime line

The setting `prime_line` prints thick lines along a side of the bed (`front`, `back`, `left` or `right`) before everything else, to clean and
fill the nozzle. It is `off` at first. Its length, width, passes, margin and speed can be changed too. If a part, its skirt or its supports
are in the way, the line is left out and a warning says so.

Three options change who takes care of the filament:

- **Firmware retraction** (`machine.firmware_retraction`) writes `G10` and `G11`, and the firmware pulls the filament back with its own length and speed (`M207`). Marlin needs
  `FWRETRACT`, Klipper `[firmware_retraction]`, and Printhor its feature `with-firmware-retraction`, without which it ignores both.
- **Pressure advance** (`material.pressure_advance`) is `machine` at first, which leaves it alone. `on` sets the factor `material.pressure_advance_factor` with `M900 K` (in Klipper
  `SET_PRESSURE_ADVANCE`), and `off` sets zero. The value stays in the machine until it starts again.
- **Volumetric extrusion** is only for Printhor; see [below](#printhor).

### Your own G-code at the start and the end

`machine.start_gcode` and `machine.end_gcode` are your own commands before and after a print, as in other slicers. They are empty at first.
What the start does not do itself comes before it: heating the bed (`M140`, `M190`) and the nozzle (`M104`, `M109`), and homing (`G28`). If it only turns
a heater on, the G-code waits for that temperature after it. The fan and the heaters are always turned off after your end.

Names in braces become values: any setting of the printer, such as `{bed_width_mm}`, and `{print_height_mm}` and `{layer_count}`. Usual names of PrusaSlicer and OrcaSlicer
work too, such as `{first_layer_temperature[0]}`, `[bed_temperature]` or `{max_layer_z}`. Calculations and conditions do not; an unknown name is an error.

```gcode
M190 S{bed_temperature}
G28
G29 ; mesh of the bed
M109 S{first_layer_temperature}
```

Filament is always a length in mm there. Slicerin does not check these commands, nor shows them in the preview, so try them with care. A dry run accepts only the
usual commands. Lasers and mills do not have this.

### Print by USB

In Chrome or Edge on a computer, the card **Print by USB** sends the G-code to a printer with Marlin or Printhor. Connect it with a USB cable, press
**Connect to the printer**, choose its port, and then press **Print now**. Two switches, both off at first, help to try it safely:

- **Dry run** makes the same movements without extruding and without heating.
- **Step by step** shows and explains each command, and waits for you before it is sent. You can turn it on and off during the print.

**Read the settings of the machine** asks the firmware for its settings (`M503`) and abilities (`M115`), also before slicing. It shows which ones
differ here (speeds, accelerations, jerk, corners, retraction, pressure advance, volumetric extrusion, arcs and others) and **Use the settings of the machine** takes them all over. They are
the settings in use: those of the EEPROM, unless a command changed them since. Firmwares do not tell the size of the bed nor of the nozzle. With Printhor it works for lasers and
mills too; GRBL has other settings (`$$`), which are not read. Until now this was only tested with simulated machines.

**Home the axes** and **Disconnect** work while the printer is free. During a print, **Pause print**, **Cancel print** and **Emergency stop**
stay visible on every page. A pause raises the nozzle a little and keeps the heaters on; cancelling turns them off.

After an emergency stop or a fault, the printer is in alarm and accepts nothing. **Clear the alarm (M999)** ends that with Printhor; home the axes
afterwards. Marlin has to be turned off and on again after an emergency stop.

**Show path in realtime** makes the scene follow the nozzle, with whole layers or along the path. The printer does not tell where it is
between two commands, so that place is an estimate; step by step and in a pause it is exact.

Keep the page open and the computer awake until the end, and
stay near the machine. This works on a real printer with Printhor. Marlin was only tested with a simulated printer, so begin with a dry run step by step. Printers with Klipper
do not take G-code by USB.

The page of the model renames a part and saves it, with all its changes, as 3MF or STL. Prefer 3MF: it is an open standard, and keeps the
unit, the names and the exact coordinates.

After slicing, **Path** follows the nozzle: **By time** draws each segment gradually, with its accelerations, and **By segment**
draws them complete, one after another. Movements without printing are thin lines. The card on the left shows the average speed,
and what the fan, the filament and the heaters do. Space plays and stops, and the left and right arrows go step by step.

The mouse turns the scene; with Shift or another button it moves it, and the wheel zooms. Dragging the part moves it on the
bed. Ctrl (or ⌘) with O opens, with Enter slices, with S downloads the G-code, and with Z undoes; Esc cancels.

The language, English or Spanish, is chosen at the top. **Settings** keeps your settings under a name in the browser, and exports and imports
them as JSON. **Install app**, which appears when Chrome allows it, opens Slicerin in its own window.

When a newer version is published, the page says so and lets you save your work first. The browser also asks before you close or
reload a page with work in it.

### Accessible version

The first press of Tab, or a screen reader, finds the link "Accessible version" (F6 leads to it from the drawing). It has the same functions made of HTML elements, for
the keyboard, screen readers, large text and your own colours. It is written for level AAA of [WCAG 2.2](https://www.w3.org/TR/WCAG22/) and checked by programs, but people with screen readers have not
tried it yet. Please report what does not work.

### Printhor

Choose the firmware **Printhor** for [Printhor](https://github.com/printhor-labs/printhor) 0.2.0 or later. It gets the commands of Marlin.
With **Bezier curves** (`machine.bezier_curves`), next to **Arcs** in the settings of the printer, chains of short movements become cubic
curves, `G5`. The firmware needs its feature `with-beziers`. Curved toolpaths have been validated on a printer with Printhor.

With **Volumetric extrusion** (`machine.volumetric_extrusion`), also for Printhor only, the G-code gives the filament as a volume in mm³. It
turns that on with `M200 S1 D…` before the first filament and off with `M200 S0` at the end, also if a print by USB is cancelled. The firmware needs its feature
`with-volumetric-extrusion`. If its EEPROM has volumes turned on, they stay off after the print until it starts again. This has not been tried on a printer yet.

Printhor moves with S-curves, which take longer than the accelerations alone. For a true time and preview, set the same limits as in the
firmware: `machine.max_jerk_xy_mm_s3` and `max_jerk_z_mm_s3` are its `M800 J`, 40000 and 20000 unless it was changed (`M503` shows it), and not
`M205`. Zero, the default, means no limit. Lasers and mills have `max_jerk_mm_s3`, and rotary axes `jerk_deg_s3`. The planner keeps these
limits along the path, but not at corners; they change the estimated time and the preview, never the G-code.

### Publish the web app

The workflow `pages.yml` publishes the web app after the workflow `lint.yml` passes on the branch `main`, without waiting for the tests of CI. In the settings of the repository, the source of Pages
must be "GitHub Actions".

## Slice in the command line

```sh
slicerin settings > settings.json          # the default settings; edit what your printer needs
slicerin slice part.stl --settings settings.json -o part.gcode --save-job part.json
slicerin slice --job part.json -o again.gcode      # the same G-code again
slicerin slice a.stl b.stl plate.3mf -o all.gcode   # several files, next to each other
slicerin slice part.stl -o part.gcode --save-failure case.zip     # if it fails, a small file to report it
slicerin slice part.stl --dump stages --layer 42   # the intermediate results of a layer, as SVG and JSON
```

A settings file only needs the values that differ from the default ones. `slicerin settings --schema` describes them all.
The defaults are for PLA on a printer with a bed of 220 x 220 mm: check at least the size, the temperatures and the
retraction before printing.

## Scans

A PLY or XYZ file with points becomes a closed solid. In the app, scans that are opened together are views of the same object and are
put together, if they overlap: turn the object by at most 45° between two scans, and open the files in that order. An AI client can do this too, and a saved job repeats it in the command line.

```sh
slicerin inspect scan.ply                           # how exact it is, and what was guessed
slicerin export scan.xyz -o part.3mf                # a model for other programs; also .stl
slicerin export --job part.json -o part.3mf         # the parts of a job, with their changes
slicerin slice scan.xyz -o part.gcode
```

The recipe of the part has the unit, the detail and a scale, to correct it with a distance that you measured. An AI client, or the chat of
the app, can change them. Areas that the scanner did not see are closed with a smooth surface, and the report says where.

## Photos

Photos of an object from all sides become a part too, for example from a phone. A printed sheet with marks under the object tells
the program its size and where each photo was taken. It has been tried several times with real photos, but **how exact the parts are has not been measured**.

1. Get the sheet, with "Copy an object from photos" in the app or with `slicerin photo-sheet`. Print it on white, matt A4 paper in actual
   size (100 %), and check that its line is 100 mm long.
2. Lay it flat, put the object in the middle, and do not move them any more. A plain or shiny object gets its shape from its
   outlines, which do not show hollows, and it must not be white or black like the sheet. Spots of a pen, tape or chalk help, and transparent
   objects need a matt powder.
3. In the app, use the camera and go slowly around the object. The page says what to do, takes each photo when it is a good one, and shows
   which sides are missing. The camera needs a page with HTTPS, such as the published one, or `localhost`.
4. Or take 20 to 40 sharp photos in two circles around it, one from about 30° above the table and one from about 60°, with 10° to 20° between
   neighbours. The object should fill a third to half of each photo, with many marks around it. Do not zoom, and use no flash.
   Open them in the app, which checks each one at once and lets you discard it with one touch. They must be JPEG or PNG files. An iPhone saves JPEG after
   Settings, Camera, Formats, Most Compatible.
5. To keep the photos, choose "Save or share the photos" before the next step. A phone opens its dialog for sharing, which saves them in the
   gallery or sends them, for example with AirDrop or by mail. Chrome on Android only shares a few at once, and downloads them otherwise. On a
   computer they are saved as files.
6. Choose "Make the part".

```sh
slicerin inspect photos/*.jpg                       # which photos were used, and how exact the points are
slicerin export photos/*.jpg -o part.3mf
```

The base becomes flat, and the photos never leave your device unless you share them.

## Use with an AI client

### Claude Desktop

Open `slicerin.mcpb` with Claude Desktop, or drag it to Settings > Extensions, and choose the folder of your models. Then ask for a part. It
appears in 3D inside the conversation, where you can turn it, and after slicing you can go through the layers or follow the path of the tool.

The CI builds the file for macOS and Windows (artifact `slicerin.mcpb`). To build it for your own computer, with Node.js and the version of
`wasm-bindgen-cli` in `Cargo.toml`:

```sh
node extension/build.mjs        # target/extension/slicerin.mcpb
```

It has been tested on macOS, but [not on Windows yet](docs/decisions/0020-extension-for-claude-desktop.md).

### Other clients

`slicerin-mcp` is a server for clients of the [Model Context Protocol](https://modelcontextprotocol.io). Build it with
`cargo build --release -p slicerin-mcp`, and let the client start it with the folder of your models:

```json
{ "mcpServers": { "slicerin": { "command": "/path/to/slicerin-mcp", "args": ["--folder", "/path/to/models"] } } }
```

A client that can show pages in the conversation ([MCP Apps](https://modelcontextprotocol.io/extensions/apps/overview)) also gets the view in
3D with `--viewer target/extension/viewer.html`.

Then describe the part that you need: "a bracket 40 mm wide with two holes for M4 screws in each arm". The assistant makes it from
named dimensions and steps, looks at it, checks whether it can be printed, and changes it when you ask. It can round and chamfer edges, make threads and
letters, move an outline along a path, flatten, bend or twist a part, add a texture, and remove details. All of this also works on
the models in the folder, which it can drill, cut, hollow or combine too.

The server does not use the network and only reads and writes files in that folder, without replacing any. What it answers goes to the
client, which may send it to its AI service.

The same recipes work without AI. `slicerin make part.json --set width=50 --save-job job.json` makes a part, and
`slicerin slice --job job.json` slices it. `slicerin make --schema` describes the format:

```json
{
  "parameters": { "width": 40, "hole": 4.4 },
  "steps": [
    { "name": "plate", "do": { "add": { "shape": { "box": { "size_mm": ["width", 20, 4] } } } } },
    { "name": "hole", "do": { "remove": {
      "shape": { "cylinder": { "radius_mm": "hole / 2", "height_mm": 6 } }, "at_mm": [0, 0, -1] } } }
  ]
}
```

### Chat in the app

Press "Chat" at the top of the app to talk to Claude, which makes and changes the parts in front of you, looks at them and slices them.
It needs an [API key](https://platform.claude.com/settings/keys) of your own account in the Claude Console, which pays for what you use;
a plan of claude.ai is separate. In the native window, `ANTHROPIC_API_KEY` or the sign-in of `ant auth login` work too.

What you write and what Claude looks at is sent to Anthropic. The key is forgotten when you close the app, unless you choose to keep it.
You can stop Claude and undo each change, and only you save files.

A server of your own can take the place of Claude, if it has the Messages API of Anthropic: write its address and its key under
"Your own server". Then nothing is sent to Anthropic. It gets [fewer tools](docs/decisions/0016-own-ai-server.md), so that a small model
can make simple parts, change them and slice them. In a browser, the server has to allow requests from the page (CORS). If it does
not, let `trunk serve` pass them on, and write the address of the page, such as `http://127.0.0.1:8080`, as that of the server:

```sh
trunk serve --proxy-backend http://my-server:1111/v1/ --proxy-rewrite /v1/
AI_SERVER=http://my-server:1111 AI_KEY=… cargo test -p slicerin-app --test ui real_server -- --ignored --nocapture    # tries it
```

In a browser with [WebMCP](https://webmachinelearning.github.io/webmcp/), tick "Assistant" at the top of the page to let the assistant
of the browser use the open document. It is off in every visit.

## Test

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --target wasm32-unknown-unknown -- -D warnings
cargo test --workspace
cargo test -p slicerin-app -p slicerin-cam -p slicerin-engine -p slicerin-fdm -p slicerin-formats \
  -p slicerin-gcode -p slicerin-kernel -p slicerin-mcp -p slicerin-motion -p slicerin-reconstruct -p slicerin-tests \
  --target wasm32-unknown-unknown
```

A real browser also tests the web app without a network. It needs Chrome, and about 5 GB of free disk space, or Chrome does not store the
app:

```sh
trunk build --release
cargo build --release -p slicerin-cli
node tests/browser/smoke.mjs dist target/release/slicerin
```

The command-line crate is left out of the wasm tests because its tests start a process.

The readers are also tested with random files. This needs `cargo install cargo-fuzz`, and stops after one minute:

```sh
cd crates/formats
mkdir -p fuzz/corpus/stl && cp ../../fixtures/*.stl fuzz/corpus/stl          # or three_mf, cloud, drawing
RUSTC_BOOTSTRAP=1 cargo fuzz run stl -- -max_total_time=60
```

`RUSTC_BOOTSTRAP=1` lets the stable compiler use the sanitizer that the fuzzer needs.

The golden files in `tests/golden` are reviewed G-code. After changing the output on purpose, write them again and review
the difference:

```sh
UPDATE_GOLDEN=1 cargo test -p slicerin-tests
```

The tests of `kernel` also check that each of its modules only uses those below it.

## Publish

### Web app

`dist/` is a static site that works in any folder of any server. `.github/workflows/pages.yml` publishes it to GitHub Pages
after `lint.yml` passes on the main branch, without waiting for the tests; first choose "GitHub Actions" as the source in the settings of the repository.

### Crates

Five crates are useful without Slicerin and are ready for [crates.io](https://crates.io), each with its own README:
[`slicerin-kernel`](crates/kernel/README.md), [`slicerin-motion`](crates/motion/README.md), [`slicerin-gcode`](crates/gcode/README.md),
[`slicerin-formats`](crates/formats/README.md) and [`slicerin-reconstruct`](crates/reconstruct/README.md). The others belong to the
program. This checks the packages without publishing anything:

```sh
cargo publish --dry-run --locked -p slicerin-kernel -p slicerin-motion -p slicerin-gcode -p slicerin-formats -p slicerin-reconstruct
```

After `cargo login`, the same command without `--dry-run` publishes them in the right order. A published version cannot be replaced or
deleted, only withdrawn with `cargo yank`. For a new version, change it in `[workspace.package]` and in the five entries of
`[workspace.dependencies]` in `Cargo.toml`, in `crates/app/web/viewer.html` and in the examples of this file. The page and the
extension have the same version.

## Debug

- Start with a native build: any Rust debugger works on `target/debug/slicerin` and `target/debug/slicerin-app`. Slicerin's
  own crates are not optimised in debug builds, so they are easy to step through.
- Set `RUST_LOG` to change what native builds log, for example `RUST_LOG=slicerin_app=debug`.
- In the browser, logs and panics appear in the developer console.

## Licence

Copyright (c) 2026 Printhor Labs community. Distributed under the MIT License; see [LICENSE](LICENSE).

The project is founded on published research, which is cited next to the code that uses it. All rights in those works belong to
their respective authors, publishers or other rights holders; see [NOTICE](NOTICE).
