# 0016: A server of the user in the place of Claude

Status: accepted and implemented. Tried with MiniCPM5 2.6B on a server of the local network, natively and in Chrome through the proxy of `trunk`.
Date: 2026-12-26.

## Decision

1. **The chat can use another server that has the Messages API of Anthropic** (`Access::Server`), with the address and the key that the
   user writes. The SDK, the stream of events and the conversation of [0012](0012-chat-with-claude.md) stay the same.
2. **The server says which model it has** (`/v1/models`); the first one that writes text is used.
3. **A small model gets its own tools** (`simple.rs`): fourteen instead of all, with short descriptions. A part is a list of flat steps. The
   model says on which piece another one stands (`on`) and at which side (`place`: a side, the corners…), and `simple::Workbench`
   calculates the coordinates and makes the recipe of `create_object` and `edit_object`. It remembers the steps of each part, so that the
   legs follow when the seat gets wider, and only uses them if the recipe in the document is still the same. It is only another way to
   write a request, so no function exists only in the interface.
4. **The request has nothing that only Claude knows**: no thinking, summaries, cache control or other models, and no pictures.
5. **The limits are lower**: 2,000 tokens for each answer, 8,000 bytes for the result of a tool, and 12 rounds. If the server announces a
   tool that it could not read, the model is asked to write it again, which counts as a round. A request that failed is not tried again: the model hears
   that it is the same one, and after some mistakes in a row the chat stops and says so.
6. **Nothing goes to Anthropic, and no key of the environment goes to the server.** Its key is kept only if the user wants it.

This takes back the line "Several AI services" of decision 0012.

## Why other tools

Measured with MiniCPM5 2.6B (Q4), which read about 100 new tokens per second. What it has read before comes from its cache.

| Tools | Tokens | Result |
|---|---|---|
| All of the MCP server, with their full schemas | 34,000 | No answer in 500 s |
| Few, with recipes as they are | 2,100 | The model loses count of the brackets; no part |
| Few, with flat steps and coordinates | 2,500 | About 35 s for the first answer and 5 to 15 s for the next ones; a plate with a hole, and a change of its width |

Then "Modela una silla" (model a chair) showed what else such a model cannot do:

| Problem | Answer |
|---|---|
| It sent the same request with the same mistake until the rounds ended | Repeated requests are refused, and mistakes in a row end the turn |
| With coordinates, the seat was on the ground and the legs above it, or everything was in the middle | `on` and `place` instead of coordinates |
| It forgot the legs or the back | A field `pieces` before the steps, in which it lists them; asked for as text, it often wrote only the text |
| It did not see mistakes in the measurements | The answer names the steps that changed nothing, and says if pieces do not touch |

A chair then took one request instead of an endless loop. It is still a small model: in some attempts a piece is missing or in a wrong place.

With a model of a file it failed in other ways: asked for a cube on each side face, it undid the import of the user, and there was no way to
make a surface smooth or to cut an object into pieces. So the engine got `list_faces`, `split_object`, the step `smooth` and shapes `on` a
face, for all clients, and the small model got `extrude` and `smooth_object`, which only write such steps. What helped it to choose:

- The tools that change an object come first, and the guide starts with a list of tasks and their tools.
- One tool with few fields for each task. More values in the field `place` of a step only confused it.
- Fields that the user usually says are required, because it leaves out the others. Schemas have no references.
- It can only undo what a model changed, never a change of the user.
- `suggest_orientations` is left out: it used it for everything, and cannot use the quaternions of the answer.

Seven requests in Spanish about an imported model (extrude, cut, drill, divide, smooth) then all led to the right tool. One of them, a hole
through the object, still lacked its diameter, and the error asks for it.

## Consequences

- Only boxes, cylinders, cones, balls and round holes can be made. Round edges, threads, letters, turned pieces and named dimensions need Claude or an MCP client.
- A page can only call a server that allows its origin (CORS), and a page with `https` cannot call one with `http`. README.md shows how to
  use the proxy of `trunk serve` meanwhile. The native window has no such limits.
- With `http`, the key and the conversation cross the network without encryption.
