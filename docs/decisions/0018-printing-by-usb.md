# 0018: Printing by USB

Status: accepted and implemented. Tested with a simulated printer, also in Chrome, with the simulator of Printhor, and
on a real printer with Printhor; Marlin, lasers and mills not yet on a real machine. Extended on 2026-12-27 with lasers, mills, GRBL and Printhor.
Date: 2026-12-26.

## Decision

1. **The page sends the G-code to the printer through the Web Serial API.** Only Chrome, Edge and similar browsers on computers have it.
   Elsewhere, and in the native window, the card says so and the G-code can be downloaded.
2. **The protocol is in `gcode` (`Stream`), without input or output.** Bytes go in and out, so all of it is tested without a printer. The host
   only carries them (`web/serial.js`, `Host::print`).
3. **One line at a time**, with a number and a checksum. The next one waits for `ok`. A damaged line is sent again, at most ten times.
4. **The host answers the printer without the interface.** A hidden page draws no frames, and a printer that waits leaves a hot nozzle on the
   part.
5. **Two modes, both off at first and never kept for the next visit:**
   - *Dry run* (`rehearse`): the same path and speeds without filament and heat. Heaters that were on are turned off. Only known commands
     pass; any other one is an error, and nothing is sent.
   - *Step by step*: each command is shown and explained before it is sent. `M400` follows it, because `ok` only says that a movement was
     accepted, not that it ended. The mode can change during a print.
6. **Whatever is wrong ends the print and turns off the heaters**: a command that the printer refuses, a line that is missing, a printer that
   started again. The commands that stop do not wait for each other, so a lost answer cannot leave a heater on.
7. **Pause, cancel and the emergency stop (`M112`) are visible on every page** while the printer is at work.
8. **The connection outlives a print.** The user connects once, homes the axes, prints as often as wanted, and disconnects. Homing and
   disconnecting need a printer without work: `G28` would drive the nozzle into the part, and nobody could turn off the heaters of a
   printer that was left alone. After a cancelled print that gets no answer, disconnecting is possible.
9. **A pause** ends what the printer has accepted (`M400`), pulls the filament back by 1 mm and raises the nozzle by 5 mm, but never above the
   highest place of the program, which the machine is known to reach. It does not move sideways, where it could hit another part. The
   heaters stay on, because a part that cools down comes off the bed. Resuming undoes this and restores the speed.
10. **The scene can follow the printer.** `write_with_lines` tells which lines of the G-code belong to each step, and `Preview::time_after`
    turns the last line that was sent into a time of the program. A printer accepts movements before it makes them, so the place is an
    estimate: it advances in real time, never beyond the last accepted command and never more than 32 commands behind it. With steps
    and in a pause the machine stands still, and the place is exact.
11. **An alarm keeps the connection**, so that the user can clear it with `M999`. After an emergency stop, or if the printer says that it has
    halted, nothing is sent until the user does so, because only a person can judge whether it is safe. Printhor leaves every
    alarm and then wants to be homed. Marlin only leaves those in which it still listens; after `M112` it has to be turned off and on, and
    the page says so.

`gcode::write` still needs a `Verified` program. A dry run only takes things away from its text.

## Three protocols

`Protocol` says how a machine speaks. All of them share the states of `Stream`, so the page has one card.

| Protocol | Lines | Pause of a tool | Cancel | Position |
|---|---|---|---|---|
| `Marlin` | Number and checksum, one at a time | `M400` | `M410` and the heaters off | Estimated |
| `Printhor` | The same; several movements at a time if the firmware offers it (Go-Back-N) | `!` if offered | `M410` | Status and line, if offered |
| `Grbl` | Plain, one at a time | `!` | `!`, wait for `Hold:0`, then `Ctrl-X` | Status |

- **Printhor announces what it can do** (`Cap:` lines of `M115`), and [the specification](../printhor-protocol.md) says what Slicerin does with it.
  Unknown abilities are never assumed, so firmware of any age works.
- **GRBL is stopped before it is reset.** A reset while moving loses the position (`ALARM:3`). If the hold does not end within 3 seconds, the reset
  comes anyway. The emergency stop resets at once.
- **One line at a time for GRBL too.** Counting characters is faster, but without checksums and with lines on their way after an error, the
  machine would go on with the rest of a wrong program.
- **The host handles `M0`.** GRBL does not move by hand in such a pause, and the user must set Z again for the new tool. So the machine only
  gets the command to finish its movements, and the page waits.
- **The user sets the origin** on the page, with movements by hand. Nothing starts while the machine moves.
- **A dry run** of a laser keeps its beam off. A mill has none, because a cutter that stands still breaks in the material.
- `Host` calls `Stream::tick` four times a second. `Stream` itself has no clock.

## Alternatives

| Alternative | Why not |
|---|---|
| OctoPrint, Moonraker or PrusaLink | They need a server, its key and its permission for the page (CORS), and a page with `https` cannot call one with `http`. It is the way for Klipper, and can come later |
| Several lines on their way | Faster for very short segments, but more is lost or repeated after an error. To be measured with a real printer |
| `M114` to ask for the position | In Marlin it usually tells the end of the planned movements, not where the nozzle is, and each question takes time from the print |
| `M0`, `M25` or `M600` to pause | They depend on the firmware, a memory card or a screen |
| `M37`, the dry run of Printhor | Other firmware does not have it, and here the page can prove what it sends |
| A crate for the native window | The web is the product, and `serialport` binds libraries of the system |
| A tool for AI clients | A machine that heats up is started by a person next to it |

## Consequences

- The page must stay open and the computer awake. If the connection is lost, nobody can turn off the heaters but the printer itself.
- After cancelling, the nozzle stays where it is. Raising it could be wrong before homing or at the top of the machine.
- A pause leaves a hot nozzle above the part. The page says that the heaters stay on, but does not limit the time.
