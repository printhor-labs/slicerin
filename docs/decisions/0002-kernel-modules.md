# 0002: one kernel with a module per engine

Status: accepted. The existing code is organised this way.
Date: 2026-12-22.

## Decision

Four mathematical domains are kept apart: **topology**, **geometry**, **morphology and manufacturing**, and
**kinematics**. They live in one crate, `kernel`, with one module per engine. Section 6 of the
[architecture](../ARCHITECTURE.md) lists the modules and what each contains.

- A module only uses modules below it. The test `crates/kernel/tests/layers.rs` fails otherwise.
- Each engine adds its services to the common types: `region.offset(..)` is implemented in `morphology` and
  `region.union(..)` in `boolean`. These services work on shapes. The services of `engine`, which MCP exposes, work on
  documents ([0001](0001-exact-kernel-and-services.md)).
- Acceleration structures are in `spatial`. They find candidates and never decide.
- The manufacturing layer, `cam`, is another crate, because it depends on processes and changes for other reasons.

## Why

- **One crate instead of one per engine.** Rust only allows methods on a type in the crate that defines it. With
  separate crates, every service would be a free function or a trait to import. The price is that the compiler does not
  check the direction of the dependencies, so a test does. Since they have no cycles, a module can become a crate later.
- **The interface is on top, but its types are at the bottom.** All engines use points and tolerances, so these are
  defined in `primitives`, and the root of the crate exports them together with the services. Defining them in the top
  layer would make a cycle.
- **Topology has no coordinates.** It stores which edges and faces meet. Computing where they meet is the task of
  `boolean`, which builds an arrangement with exact predicates and stores the result in the structures of `topology`.
- **Transforms are values, kinematics is motion.** A rotation is needed to place any object, so it is in `primitives`.
  Whatever depends on time or on the joints of a machine is in `kinematics`.
- **The GPU never decides.** WebGPU calculates with 32-bit floats. It may discard candidates conservatively or draw
  previews, but exact predicates confirm every decision, so the result is the same without a GPU.

## Alternatives

| Option | Why not |
|---|---|
| One crate per engine | About nine small crates, no methods on common types, and slower changes while the design settles |
| Modules without a check | The separation would erode without anyone noticing |
| Keeping everything in `geometry` | It already mixed curves, booleans and offsets |
