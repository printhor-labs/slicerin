# 0028: Z anti-aliasing moves the visible beads of a flat program

Status: accepted and implemented; not yet validated by printing.

## Decision

1. **The layers stay flat, and only the beads that nothing covers move** (`process.layer_shape = antialiased`, or with curved layers, see 7). At each place the nozzle goes to the
   surface of the part, up or down. The surface of a layer leaves it by at most half a layer, so no bead has to move more (Song et al. 2017).
2. **It changes the finished program** (`fdm/src/antialias.rs`), layer by layer, as curved layers do (decision 0027). Walls, infill, order, seams and cooling
   are planned as always. Only outer and inner walls and infill without gaps move. The first layer, bridges, supports and infill with gaps never do.
3. **What the next layer lies on stays level.** A bead moves by at most `m · (d − w / 2)`, where `d` is the distance to the section of the next layer or its
   supports, `w` the width of the bead and `m` the largest slope. Along a bead the same slope is a limit too. This also leaves steep surfaces
   as they are, whose treads are narrower than a bead, without a threshold for an angle.
4. **The bottom of a bead does not move**, so a bead that rises by `r` is `h + r` high, within `min_layer_height_mm` and `max_layer_height_mm`. It also gets
   `r (1 − π / 4)` wider: then it fills the same distance between its neighbours, and the volume is that of the part. Where it is thicker it may be slower,
   because of the largest flow.
5. **Travels go over the beads that were raised in the same layer**, and only these.
6. **`motion::verify` checks the nozzle** against the print as for curved layers, without exceptions.
7. **Curved layers can have it too** (`conformal_antialiased`). They follow what the head and the limits allow, and the beads hide the steps that are
   left. The beads move where the layers are flat, before the program is lifted, so both techniques stay apart: the surfaces are those of the
   flattened parts. The limits are those of the lifted bead: its height is `(h + r) ρ`, where `ρ` is the factor of the layer, and its slope
   only what the slope of the layer leaves. The lift takes lines that are not level.
8. **A bead may be as high as it is wide**, but not more than `max_layer_height_mm`. If that is not more than the height of a layer, beads can only sink, and
   the diagnostic `OnlySinking` says so.
9. **It is an option**, off by default, and a flat program keeps its G-code byte by byte. If no bead moves, a diagnostic says so.
10. **The surface is looked for a little beyond half a layer** (`FLATNESS`, 4 µm), and the move is then cut to what is allowed. A level top is often exactly
   in the middle of a layer, such as the deck of 3DBenchy at 8.5 mm. Without this margin, rounding found it at some places and not at others, and the
   nozzle went up and down by half a layer every 0.3 mm.

## Alternatives

| Alternative | Why not |
|---|---|
| A switch next to the shape of the layers | Files with `antialiased` would need a translation, and one list is easier to choose from |
| Moving the surface into the layers before planning, as curved layers do | It is decision 0027. It is better for a large smooth top, but one field cannot follow many small slopes, and needs room for the head |
| The height of the next layer also follows, so that all beads may move (Song et al. 2017, for some surfaces) | Each layer then depends on the one below, and layers can no longer be planned in any order |
| Thinner layers where the slope is gentle | Many more layers, and the steps only get smaller |
| Ironing | It melts the steps with a second pass, but their height stays |

## Measurements

Distance between the top of the print and a dome of 30 × 24 × 6 mm, with layers of 0.2 mm, read from the G-code by a separate program: root of the mean
square around the mean, at points 0.1 mm apart and at least 2 mm from the sides.

| Layers | Error | Points more than 0.02 mm too low |
|---|---|---|
| Flat | 0.065 mm | 37 % |
| Antialiased | 0.042 mm | 20 % |
| Conformal, nozzle 10 mm below the head | 0.012 mm | 1 % |

What is left is mostly the level border beside the next layer. In the middle of the treads, the highest beads leave the surface by less than 0.001 mm on average (the test
`the_beads_of_a_dome_lie_on_its_surface`; 0.034 mm with flat layers).

Time from the file to the G-code for the lens of 80,000 triangles (`performance antialiased`): 1.1 s natively. Curved layers take 6.1 s on the same computer.

## Consequences

- A border of about a bead beside the next layer stays level, so the steps get lower and narrower but do not disappear.
- Only surfaces that look up are followed. Below an overhang the steps stay.
- Arcs and Bézier curves become lines where a bead moves.
- Z changes its direction within a layer, so backlash shows. Printhor has the feature `with-z-antialiasing` for the speed and the timing of Z.
- The estimated time does not know a limit for the jumps of the speed of Z.

## References

- H.-C. Song, N. Ray, D. Sokolov, S. Lefebvre (2017), *Anti-aliasing for fused filament deposition*,
  [doi:10.1016/j.cad.2017.04.001](https://doi.org/10.1016/j.cad.2017.04.001)
