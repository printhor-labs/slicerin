# 0030: solid infill as one bead for each connected area

Status: accepted and implemented; not yet validated by printing.

## Decision

1. **It is an option**, `process.solid_infill_pattern = continuous`. The default stays `lines`, whose G-code does not change.
2. **A strip as wide as a bead stays free along the edge** of each area, and the usual lines fill what is inside it. The nozzle prints along the strip to get
   from one group of lines to the next (`fdm/src/continuous.rs`).
3. **The way is a route through a graph** whose edges are the strip and the lines. An Eulerian path needs an even number of passes at all joints but two, so
   some edges get a second pass: the Chinese postman problem ([Edmonds and Johnson 1973](https://doi.org/10.1007/BF01580113)). A spanning tree gives a valid
   choice in linear time. In each loop, the opposite choice is taken if it is shorter. Both together are not always the shortest solution.
4. **Two passes share the material.** Each gets half of the spacing, so the volume is that of the layer. A bead is never narrower than high, so with thick
   layers these places get a little too much.
5. **Two sides of the strip without room for lines between them** share the material of what is there in the same way.
6. **Only connected areas become one bead.** Between areas that are apart, or joined by less than a bead, there is a travel as before. Printing over the
   infill with gaps or over walls would leave material where it does not belong. Bridges keep their lines, because a line along their edge would hang in the air.

## Alternatives

| Alternative | Why not |
|---|---|
| Following the edge over lines that are already there | Too much material at the edge, which the nozzle scratches in the next pass |
| Connected Fermat spirals ([Zhao et al. 2016](https://doi.org/10.1145/2897824.2925958)) | Also a single bead, but its lines follow the outline: they do not cross those of the next layer, and the surface looks different from the one with lines |
| The exact solution of the postman problem, with a matching | Slower, and most loops already have the shorter of their two choices |

## Consequences

- The bead has more corners at the edge, and thin beads where it passes twice. Prints must show how this looks on a top surface.
- Beads with a changing width do not become Bézier curves (decision 0021).
