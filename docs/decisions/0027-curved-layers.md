# 0027: Curved layers are one field over the plane

Status: accepted and implemented; not yet validated by printing.

## Decision

1. **A curved layer is `z = b + ρ(x, y) (t − b)`** (`kernel::morphology::LayerField`). `t` is the height of the flat layer, `b` the top of the first
   layer, which stays flat, and `ρ` says how much thicker or thinner the layers are at a place. So the layers at one place are equally thick,
   and never cross.
2. **`ρ` is linear on the triangles of a grid.** A straight line of a flat layer becomes a chain of straight lines without approximation, the height
   of its bead is linear, and the slope is constant on each triangle. Slope and height are therefore checked everywhere, not at samples.
3. **The field comes from one sparse linear system.** A layer has the slope of the surface above it if `∇ ln ρ = ∇T / (T − b)`. This is linear in
   `ln ρ`, so it is solved with conjugate gradients in a fixed order, several times with new weights:
   - **Surfaces give way completely or not at all.** The more the layers are wrong at a surface, the less it counts (Black and Rangarajan 1996), and
     small ones give way first. So the end of a chimney does not bend the large roof around it.
   - **The head needs room only where there is material.** From a place with material up to `H` to one within the radius of the head with material up to
     `H'`, a layer rises by at most `min(H (eᵈ − 1), H' (1 − e⁻ᵈ))`, where `d` is the change of `ln ρ`. Where this is too much, one end gives way, the low or
     the high one. Both are calculated, and the one that follows more area is taken.
   - **Each surface is where a layer ends.** Otherwise a surface in the middle of a layer belongs to it at some places and not at others.
   - At the end, whatever still is outside of a limit is made smaller; this always works, but takes the smooth top away, so it is only the last resort.
4. **Planning does not know about it.** `fdm` flattens the parts (`LayerField::flatten`, with a proven bound of the error), plans as always, and moves
   the finished program back (`fdm/src/curved.rs`). Walls, infill, supports and seams are not written twice.
5. **Travels follow the layer.** All that is printed is below the surface of the current layer, so a travel on it touches nothing and hardly needs Z.
6. **`motion::verify` checks the head by itself** (`motion/src/nozzle.rs`, `kernel::morphology::Printed`): tip, cone and head against what has been
   printed, with a closed form for the whole way. It is skipped if the nozzle is never lower than the print, which is so for flat layers and helices. A program that is
   not so needs the shape of the head, or it is refused.
7. **It is an option** (`process.layer_shape`), off by default, and flat layers keep their G-code byte by byte. If no surface is worth it, the
   layers stay flat, and a diagnostic says so. Another one tells when only a part of the top is followed.
8. **A program knows its layers** (`Program::layers`), because curved ones overlap in height.

The beads that nothing covers can follow the surface where the layers do not: see decision 0028.

## Alternatives

| Alternative | Why not |
|---|---|
| Curved skin on flat layers (Ahlers et al. 2019) | The border between both kinds of layers needs its own order and leaves a seam |
| A deformation of the whole volume (Etienne et al. 2019) | A mesh of tetrahedra and a quadratic program are heavy for a browser |
| Adding a height to each layer instead of a factor | The slope then depends on where the change of the layers begins and ends, and parts of different height need a value each |
| The same reduction everywhere if a limit is broken | It was the first version. A top that is followed halfway has as many steps as a flat one: 0.061 mm instead of 0.059 mm |
| Least squares without giving way, and the room for the head without looking at the material | It was the second version. One place without room made all changes 2.8 times smaller: the roof of a 3DBenchy kept its steps |
| Lifting the nozzle for each travel | Z is slow in most printers, and it is not needed |

## Measurements

Steps of the top, read from the G-code by a separate program: the spread of the distance between the highest bead at each place and the surface
(root of the mean square). The lens has 100 × 80 mm, a radius of 250 mm, and layers of 0.2 mm.

| Part and settings | Least squares, second version | Now |
|---|---|---|
| Lens, flat layers | 0.061 mm | 0.061 mm |
| Lens, nozzle 15 mm below the head | 0.002 mm | 0.005 mm |
| Lens, nozzle 4 mm below a head of 60 mm (the usual settings) | 0.043 mm | 0.029 mm |
| Roof of the 3DBenchy, layers of 0.4 mm, nozzle 4 mm below a head of 60 mm | 0.108 mm, 4 steps | 0.028 mm, no step |

Time from the file to the G-code for a curved part of 80,000 triangles (`performance curved`): 6.3 s natively, and 7.8 s with 264 MiB in wasm, with the same
G-code (2.7 s and 4.1 s before surfaces gave way as a whole, because the equations are solved more often). The test allows 15 s and 512 MiB.

## Consequences

- Only the highest surface at each place is followed. Surfaces below another one keep their steps.
- Arcs and Bézier curves become lines where a layer is curved.
- The usual shape of the head is careful, and follows little on large parts. The user has to measure the nozzle.
- The tip is level, so on a slope it presses into the bead beside it. Up to the height of a layer this is allowed, and limits the slope. Nothing has
  corrected the flow for it, because there are no prints to measure yet.
- What a print looks like, its strength and the behaviour of real heads are unknown until parts are printed; see [the roadmap](../conformal_fdm.md).

## References

- M. J. Black, A. Rangarajan (1996), *On the unification of line processes, outlier rejection, and robust statistics with applications in early
  vision*, [doi:10.1007/BF00131148](https://doi.org/10.1007/BF00131148)
- J. Etienne et al. (2019), *CurviSlicer: Slightly curved slicing for 3-axis printers*,
  [doi:10.1145/3306346.3323022](https://doi.org/10.1145/3306346.3323022)
- E. Ottonello, P.-A. Hugron, A. Parmiggiani, S. Lefebvre (2024), *QuickCurve: revisiting slightly non-planar 3D printing*,
  [doi:10.48550/arXiv.2406.03966](https://doi.org/10.48550/arXiv.2406.03966)
- D. Ahlers, F. Wasserfall, N. Hendrich, J. Zhang (2019), *3D Printing of Nonplanar Layers for Smooth Surface Generation*,
  [doi:10.1109/COASE.2019.8843116](https://doi.org/10.1109/COASE.2019.8843116)
- D. Chakraborty, B. Aneesh Reddy, A. Roy Choudhury (2008), *Extruder path generation for Curved Layer Fused Deposition Modeling*,
  [doi:10.1016/j.cad.2007.10.014](https://doi.org/10.1016/j.cad.2007.10.014)
- B. Huang, S. B. Singamneni (2015), *Curved Layer Adaptive Slicing (CLAS) for fused deposition modelling*,
  [doi:10.1108/RPJ-06-2013-0059](https://doi.org/10.1108/RPJ-06-2013-0059)
- Y. Jin, J. Du, Y. He, G. Fu (2016), *Modeling and process planning for curved layer fused deposition*,
  [doi:10.1007/s00170-016-9743-5](https://doi.org/10.1007/s00170-016-9743-5)
- L. Pelzer, C. Hopmann (2021), *Additive manufacturing of non-planar layers with variable layer height*,
  [doi:10.1016/j.addma.2020.101697](https://doi.org/10.1016/j.addma.2020.101697)
- With more axes: C. Dai et al. (2018), *Support-free volume printing by multi-axis motion*,
  [doi:10.1145/3197517.3201342](https://doi.org/10.1145/3197517.3201342); G. Fang et al. (2020), *Reinforced FDM*,
  [doi:10.1145/3414685.3417834](https://doi.org/10.1145/3414685.3417834); T. Zhang et al. (2022), *S³-Slicer: A General Slicing Framework for
  Multi-Axis 3D Printing*, [doi:10.1145/3550454.3555516](https://doi.org/10.1145/3550454.3555516)
