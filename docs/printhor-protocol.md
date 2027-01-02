# The protocol between Slicerin and Printhor

How Slicerin speaks with a machine with the firmware [Printhor](https://github.com/printhor-labs/printhor) by USB, for printing, lasers and
milling. The code is `Protocol::Printhor` in `crates/gcode/src/stream.rs` and `stream/`. The reasons are in
[decision 0018](decisions/0018-printing-by-usb.md).

It is the numbered protocol of Marlin with three additions. The firmware announces each one, so a firmware without them works too, only with
less comfort. Nothing is guessed from a version.

## Greeting

```text
> N0 M110 N0*125
< ok
> N1 M115*39
< FIRMWARE_NAME:PrinThor ...
< Cap:ARCS:1
< Cap:HOST_WINDOW:8
< Cap:REALTIME_COMMANDS:1
< ok
```

| Line | Meaning | Without it |
|---|---|---|
| `Cap:HOST_WINDOW:<n>` | Up to `n` numbered lines may be on their way, and answers have the number of their line | One line at a time |
| `Cap:REALTIME_COMMANDS:1` | `?`, `!` and `~` work at any time, also in the middle of a line, and have no `ok` | They are never sent |
| `Cap:ROTARY_AXES:<letters>` | The firmware has these axes in degrees, for example `BC` | A program with `A`, `B` or `C` is refused, because the firmware would ignore them |
| `Cap:ARCS:0`, `Cap:BEZIERS:0`, `Cap:VOLUMETRIC:0` | The firmware was built without `G2`/`G3`, `G5` or `M200` | They are sent, and an unknown command ends the work |

A program with commands that the firmware lacks is refused before anything heats or moves.

## Lines and answers

Each line is `N<number> <command>*<checksum>`; the checksum is all bytes before `*` combined with exclusive or. Each one gets exactly one
answer, and the answers come in the order of the lines.

With `HOST_WINDOW`:

- `ok N<number>`: this line and all before it were accepted. Text may follow, such as temperatures.
- `Resend: <number>`: this line is missing, because it was damaged or lost. All later lines on their way are lost as well, and each gets the
  same answer. No `ok` follows. Slicerin sends all of them again, once.
- A line that arrives twice, because its answer was lost, is not done again. The answer is `Resend:` with the next number that is missing.
- A refused command first gets a line that begins with `Error:` or `echo:Unknown command`, and then its `ok N<number>`.
- `Error:ParserError` before `Resend:` is a damaged line too. Slicerin does not take it for a refused command.
- Commands without a number have the answer `ok` without a number.

The window counts lines that wait for their answer. The firmware needs room for `n` lines of 96 bytes, in its queue or in the buffer of the
port. Slicerin never uses more than 32.

Only movements (`G0`, `G1`, `G2`, `G3`, `G5`) follow each other in the window. Before and after any other command, Slicerin waits for the
answer. So `M109` can answer late while the firmware reads on, and no movement passes a heater that is not ready.

Without `HOST_WINDOW`, the answer is a plain `ok`, also after `Resend:`. `error:<number>` alone is an answer too, as in GRBL.

## Status

Slicerin sends `?` four times a second. The answer is that of GRBL:

```text
<Run|MPos:10.000,5.000,0.200|FS:1200,0|Ln:57>
```

`Ln` is the number of the line whose movement is under way. With it, the preview shows exactly where the machine is; without it, the place is
estimated. It is left out if the movement has no number.

## Pause, stop and alarm

| What | Printing | Laser and mill |
|---|---|---|
| Pause | `M400`, then the nozzle goes up and pulls the filament back | `!`, and the machine stands still on its path when the status is `Hold:0`. Without `REALTIME_COMMANDS`: `M400` |
| Resume | The way back, and the speed of before | `~` |
| Cancel | `M108`, `M410`, `M104 S0`, `M140 S0`, `M107` | `M410`, `M5`, `M9`. `M410` also ends a hold |
| Emergency stop | `M112` | `M112` |
| Leave the alarm | `M999 S1`, then a new greeting | The same |

After a program that turned on volumes with `M200 S1`, cancelling and leaving the alarm also send `M200 S0`.

A nozzle never waits in a hold, because it would melt the part.

## Settings

If the user wants it, Slicerin sends `M115` and `M503` while the machine has nothing to do, and compares the answers with its own settings. It
understands `M203`, `M201`, `M204 P`, `M205 X` or `J`, `M800`, `M207`, `M900`, `M200`, `M302`, `M220` and `M221`, in lines such as `echo:  M203 X200.0 Y200.0`, and
`Cap:ARCS`, `Cap:BEZIERS`, `Cap:VOLUMETRIC`, `Cap:AUTOLEVEL`, `Cap:THERMAL_PROTECTION` and `Cap:ROTARY_AXES`. It never changes the settings of the machine.

## Lasers and mills

The dialect differs from that of GRBL:

- `M4 S<0-255>` sets the power before a cut, and not a word `S` in a movement. The beam is off in each `G0`.
- `M3 S<0-255>` is the share of the highest speed of the spindle in the settings.
- `G4 P` counts milliseconds.
- There is no `G54`. The user sets the origin with `G92`.
- Each travel has a speed, except when rotary axes turn.
- Rotary axes use the words `A`, `B` and `C`, in degrees. `G0 X… Z… B… C…` moves all axes so that they begin and end together, as fast as the slowest one can. With a head that
  tilts, many short ones follow each other, and the tip only stays in its place if all axes keep to their lines.
- `G93` and `G1 X… Y… Z… B… C… F<n>`: all axes begin and end together, in `60 / n` seconds. `F` only counts for its own line. `G94` goes back to speeds.
- Slicerin calculates the pivot of a head. The firmware must not compensate it (`G43.4`).
- `M0` never goes to the firmware by USB. Slicerin waits with `M400` and lets the user change the tool, move the machine and set the origin.
