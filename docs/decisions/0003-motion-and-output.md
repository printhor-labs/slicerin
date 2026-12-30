# 0003: motion planning and verified output

Status: accepted and implemented for machines that move along X, Y and Z.
Date: 2026-12-22. Limits of jerk added on 2026-12-28.

## Decision

1. **The speed is planned on curves, with bounds for whole stretches.** Each curve is divided into stretches where the
   direction and the curvature hardly change. Both are enclosed in intervals, so the largest speed and acceleration hold for
   every point of a stretch, not only for samples.
2. **Corners are rounded in time, not by changing the path.** The jump of the velocity at a corner is spread over a short
   time with constant acceleration. The deviation, `v² ‖t‖ max(tᵢ / aᵢ) / 4` for a change `t` of the unit tangent and
   limits `a`, decides the speed at the corner.
3. **The plan carries a certificate**, calculated with intervals from the finished plan: the largest deviation and the
   largest use of the speed, acceleration and jerk of any axis.
4. **Only a `Verified` program can be written.** `motion::verify` is the only way to get one, so a program that fails cannot
   reach a machine by mistake. It returns all problems, not only the first.
5. **`Program` does not know any machine format.** Beads have a width and a height; filament, rounding and commands belong to
   `gcode`.

6. **A limit of jerk is planned below the plan without one**, and is off until the user sets it (see the next section).

## Jerk

The limit of an S-curve, `M800 J` in Printhor. It is not `M205`, which some firmware also calls jerk and which is a jump of the speed.

- **The plan with limits of speed and acceleration is the ceiling.** Below it, the speed rises and falls in ramps in which the
  acceleration changes at a constant rate. A ramp crosses as many stretches as it needs, because stopping the acceleration at each short
  curve would make the plan far slower than a machine that looks ahead.
- **The jerk is limited along the path, and corners are not included.** Of the axes, the one that allows least decides. Printhor does the
  same. A corner has the model of point 2 of the decision, whose acceleration changes at once.
- **Printhor is planned with two thirds of its setting.** It makes the acceleration grow along `3 t² - 2 t³`, whose largest slope is 1.5
  times the average one, so the change takes as long as one with a constant jerk of two thirds.
- **The G-code does not change.** It has a path and speeds, and the controller plans the rest. The limit makes the time and the preview
  true. The times of `G93` for five axes come from the requested speed of the cutter, so they do not change either.
- **Zero means no limit**, and gives exactly the plan of before.

Compared with the planner of Printhor itself (its simulator `s_plot`, with the same limits), for a box and a disc:

| Speeds | Limit of jerk, mm/s³ | Error of the time without the limit | With it |
|---|---|---|---|
| Normal | 5000 | -15.6 %, -17.0 % | -1.9 %, -0.9 % |
| Normal | 40 000 (its default) | -6.9 %, -7.3 % | -0.8 %, -0.6 % |
| 250 to 400 mm/s | 5000 | -48.5 %, -52.4 % | -7.9 %, -7.0 % |
| 250 to 400 mm/s | 40 000 | -24.9 %, -26.7 % | -4.1 %, -3.7 % |

Most of what is left comes from corners: Printhor allows a jump of the speed (`M205 X`) there, and Slicerin a deviation from the path.

## Alternatives

| Alternative | Why not |
|---|---|
| Limits at a grid of points, as in the reachability analysis of [Pham and Pham (2018)](https://doi.org/10.1109/TRO.2018.2819195) | Faster motion on some curves, but nothing is proven between the points |
| Circular blends that replace corners ([Kunz and Stilman 2012](https://doi.org/10.15607/RSS.2012.VIII.027)) | They need straight lines on both sides, and change the path |
| Stopping at every corner | No deviation, but the time would be far from that of a real machine |
| Ramps of jerk inside each stretch only | Simple, but the acceleration stops at each short curve, so the time is far too long |
| Time-optimal control with jerk over the whole path | A numeric optimisation, whose result is not proven between its points |
| `G5` splines instead of lines | Few controllers accept them. Decided later, in [0007](0007-arcs-strokes-and-several-objects.md) and [0021](0021-bezier-curves-for-printhor.md) |

The corner method extends the parabolic blends of [Taylor (1979)](https://doi.org/10.1147/rd.234.0424) to paths that curve and
change speed next to the corner. For that, half of the acceleration is reserved near corners.

## Consequences

- The certificate describes the planned motion. Marlin and Klipper receive a path and speeds, and plan the acceleration
  themselves, so the certificate does not cover what they do. The estimated time is close, not exact.
- Bounds of a whole stretch are pessimistic: a circle is followed at 80 to 90 % of its physical limit.
- The flow of material limits the requested speed in `fdm`, not the speed plan.
- With a limit of jerk, the plan is not the fastest possible one: it stays below the ceiling, which already keeps the acceleration.
