# 0019: Lasers and milling machines

Status: accepted and implemented, except what the last section lists. Tested with simulations only; not yet with a real machine.
Date: 2026-12-27.

## Decision

1. **One document, one pipeline and one `Program`; only the planner changes.** The settings have a `profile` (`printer`, `laser` or `mill`),
   which the user chooses on the page of the machine. It decides which section of the settings is used, which crate plans (`fdm`, `cut` or
   `mill`), the dialect of the G-code and which pages the interface shows. Import, recipes, placement, jobs, undo, verification, the speed
   planning, the preview, the workers and the services for AI clients are the same code for all three.
2. **The settings of the other machines are kept and also checked**, so changing the profile never fails and never loses anything.
3. **`Engagement` got `Beam` and `Mill`**, and `Role` the purposes that go with them. `Machine` has a `Head` (nozzle, laser or spindle), so a
   program for one machine cannot be verified for another one.
4. **Drawings (SVG and DXF) are objects.** Their lines stay as curves in `Outlines`, next to a thin solid with the same outline. The laser
   follows the curves of the file, and everything else (placement, pictures, milling) works with the solid. A flat solid without a drawing
   is cut along its section at half its height. If its outline changes with the height, a warning (`UnevenPart`) shows where.
5. **A laser** cuts holes before the outlines around them, moves each line by half of the kerf to the waste side, and arrives and leaves on an arc
   in the waste. The arcs are ways in and out (`Role::Entry`), not cuts, and smaller at small outlines. In the dialect GRBL, the power is part of each movement (`M4`), and every travel has power zero.
6. **A milling machine** has Z = 0 on top of the material. For each level, what the cutter must not touch is the shadow of the part from there
   up, grown by the shape of the cutter. The rest is removed by repeated offsets (Held 1991), with ramps along the path, bridges and climb or
   conventional direction. Vertical holes may be drilled. A finish follows waterlines or parallel lines on which the cutter touches the surface.
7. **Everything that is milled is simulated before it is written.** `motion::verify` moves the real shape of each tool through the material and
   refuses fast movements in material, cuts into the part, and a shaft or holder that touches anything, each with 0.05 mm of tolerance.
   Export is impossible otherwise. The report says how what remains differs from the parts (`Difference`), also what is below something
   that hangs over. The interface repeats the simulation with fewer lines while the user follows the path (`Removal` in `engine`), with
   the tool in its real size. This picture decides nothing.
8. **The simulation uses a height field and not yet the adaptive signed distance field of [0001](0001-exact-kernel-and-services.md).** The project
   owner accepted this on 2026-12-27 for machines with three axes. See below.
9. **Jobs with a laser or a cutter are planned by one worker.** The levels depend on each other through the material, and these plans take seconds.
10. **Programs go by USB with the protocol of the controller** ([decision 0018](0018-printing-by-usb.md)). The setting `controller` chooses GRBL or
    Printhor, and with it also the dialect of the G-code.

## Why a height field first

With three axes, a tool only comes from above, so what remains of the material is one height for each point of the plane: a field of heights
represents it completely, up to the distance of its lines. This is the usual method for this case (Van Hook 1986). It is small, simple and fast enough to run
at each export in the browser. The adaptive distance field is more general: it is needed for tools that lean while they cut ([0023](0023-continuous-five-axes.md)); for a part
that is turned between cuts, [0022](0022-indexed-milling.md) uses one field for each side. The
interface between `motion` and `kernel::morphology` (`Blank`, `Verified::remains`) does not say which one is used, so it can take its place.

The price: heights are exact on the lines of the field, and nothing is checked between them. The lines are at most a million
points, so a large block has them further apart. A cut thinner than that distance could be missed.

## Alternatives

- *A separate application or document for each machine*: twice the interface, and parts could not go from one machine to another.
- *A trait for processes*: there are three and they are known, so a closed enum keeps the settings typed and the errors clear.
- *Common settings for all machines* (one "speed", one "bed"): their meaning differs, and a wrong one is dangerous.
- *Constant-height roughing on the triangles only*: simpler, but arcs of the sections would be lost.

## Adaptive clearing

The setting `clearing` chooses how the inside of an area is removed. `rings` are lines at a constant distance, as before. `adaptive`
(`mill/src/adaptive.rs`) limits the angle of the cutter that is in the material to that of a straight line with the same step over:

- It goes down on a circle, and then in steps of an eighth of the radius over a grid of what is left. In each step it turns towards the
  material as far as the limit and the walls allow. This gives a spiral in open areas and arcs in corridors, without planning either.
- When there is no more material beside it, passes from several places are tried, and the one that removes most for its length is used.
  Taking the nearest place instead made thousands of tiny passes along the walls.
- The grid only chooses the way. The walls come from the contours, which are exact and follow afterwards, and `motion::verify`
  simulates the program as always.

In the test pockets the contact stays below 110° with a limit of 78.5°, and passes it only for moments; rings reach 180°. The way is
less than 1.3 times as long as the area divided by the step over. The spirals of Held and Spielberger (2009),
[doi:10.1016/j.cad.2009.04.002](https://doi.org/10.1016/j.cad.2009.04.002), are smoother, but need a decomposition of pockets with islands.
Slots about as wide as the cutter still load all of it; they would need trochoidal ways.

## Tools between projects

The library of tools belongs to the user, not to the document, so undo and jobs do not touch it. `Session` holds it and the host stores it:
the browser in its storage, and the MCP server in `slicerin-tools.json` in its folder (`--tools` chooses another file). A kept tool is never
replaced without removing it first, and an AI client must ask the user before it removes one.

## What is missing

- The adaptive distance field.
- Trying GRBL by USB on a real machine, above all how it stops.
- Real machines. The values at first are a start for soft material, not safe ones for any machine.
- With three axes, what is below something that hangs over stays full. `check_printability` reports such faces.

## References

- M. Held (1991), *On the Computational Geometry of Pocket Machining*, [doi:10.1007/3-540-54103-9](https://doi.org/10.1007/3-540-54103-9)
- T. Van Hook (1986), *Real-time shaded NC milling display*, [doi:10.1145/15886.15887](https://doi.org/10.1145/15886.15887)
- H. Wen, J. Gao, K. Xiang and X. Chen (2017), *Cutter location path generation through an improved algorithm for machining triangular
  mesh*, [doi:10.1016/j.cad.2017.03.001](https://doi.org/10.1016/j.cad.2017.03.001)
