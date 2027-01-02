# 0031: Own G-code, volumes of filament and the settings of the machine

Status: accepted and implemented. Only tried with simulated machines.

## Decision

1. **The G-code of the user is text around the verified program**, not a part of it. It comes between the preparation and the first movement, and
   after the last one. After it, the modes are written again and no position is assumed, so that it cannot change the meaning of the print.
   What it does not do itself (heating, homing) is done before it, and everything is still turned off after it.
2. **Names become values, and nothing else.** An unknown name, a calculation or a condition is an error before planning. Names of other slicers
   work if they mean the same.
3. **Volumetric extrusion is only written for Printhor.** The writer divides by an area of 1 mm². `M200 S0` comes before the G-code of the user at the end, so that
   their filament is always a length. A stream that turned volumes on turns them off when it stops early.
4. **Firmware retraction only writes `G10` and `G11`.** Length and speed belong to the machine then (`M207`), and nothing overwrites them. **Pressure advance** has
   three states, because turning it off is a command too, which a firmware without it refuses: leave it alone, off, and on with a factor.
5. **The settings of the machine are read with `M503` and `M115`**, only when the user asks. Differences are shown, and only the user
   applies them, as one change that can be undone. Values that no setting has are notes.

## Consequences

- The settings have texts, so they are cloned and not copied.
- The time and the preview leave out what the G-code of the user does.
- `M503` tells the settings in use. Reading those of the EEPROM itself (`M501`) would discard changes that were not stored.

## Not done

| Option | Why |
|---|---|
| Expressions as in PrusaSlicer | A language of its own, and its mistakes would move a hot nozzle |
| Own G-code for lasers and mills | Their origin and tools are set by hand; decided later |
| `$$` of GRBL | Another format with other meanings; decided later |
| Writing settings into the machine | Printhor Studio does that |
