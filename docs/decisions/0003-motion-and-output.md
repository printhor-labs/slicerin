# 0003: motion planning and verified output

Status: accepted and implemented for machines that move along X, Y and Z.
Date: 2026-12-22.

## Decision

1. **The speed is planned on curves, with bounds for whole stretches.** Each curve is divided into stretches where the
   direction and the curvature hardly change. Both are enclosed in intervals, so the largest speed and acceleration hold for
   every point of a stretch, not only for samples.
2. **Corners are rounded in time, not by changing the path.** The jump of the velocity at a corner is spread over a short
   time with constant acceleration. The deviation, `v² ‖t‖ max(tᵢ / aᵢ) / 4` for a change `t` of the unit tangent and
   limits `a`, decides the speed at the corner.
3. **The plan carries a certificate**, calculated with intervals from the finished plan: the largest deviation and the
   largest use of the speed and acceleration of any axis.
4. **Only a `Verified` program can be written.** `motion::verify` is the only way to get one, so a program that fails cannot
   reach a machine by mistake. It returns all problems, not only the first.
5. **`Program` does not know any machine format.** Beads have a width and a height; filament, rounding and commands belong to
   `gcode`.

## Alternatives

| Alternative | Why not |
|---|---|
| Limits at a grid of points, as in the reachability analysis of [Pham and Pham (2018)](https://doi.org/10.1109/TRO.2018.2819195) | Faster motion on some curves, but nothing is proven between the points |
| Circular blends that replace corners ([Kunz and Stilman 2012](https://doi.org/10.15607/RSS.2012.VIII.027)) | They need straight lines on both sides, and change the path |
| Stopping at every corner | No deviation, but the time would be far from that of a real machine |
| Limits on jerk as well | Better for the machine, and more complex. Added when a machine needs it |
| `G5` splines instead of lines | Few controllers accept them. Milestone 8 decides |

The corner method extends the parabolic blends of [Taylor (1979)](https://doi.org/10.1147/rd.234.0424) to paths that curve and
change speed next to the corner. For that, half of the acceleration is reserved near corners.

## Consequences

- The certificate describes the planned motion. Marlin and Klipper receive a path and speeds, and plan the acceleration
  themselves, so the certificate does not cover what they do. The estimated time is close, not exact.
- Bounds of a whole stretch are pessimistic: a circle is followed at 80 to 90 % of its physical limit.
- The flow of material limits the requested speed in `fdm`, not the speed plan.
- Jerk was part of the target design and is postponed.
