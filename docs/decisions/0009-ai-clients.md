# 0009: AI clients

Status: accepted and implemented.
Date: 2026-12-23.

## Decision

1. **`slicerin-mcp` speaks the Model Context Protocol through standard input and output.** A client starts it with the folder
   of the models. It does not use the network, so nothing leaves the device unless the client sends it, and the user chose the
   client.
2. **The protocol is our own code, without a library** (`protocol.rs`, `server.rs`). Since the revision of 2026-07-28 it has no
   sessions, so a server is a function from a message to an answer. It works in wasm and needs no asynchronous runtime.
   The handshake of 2025-11-25 and 2025-06-18 is answered too. The official SDK is the client in the tests, so that both sides
   do not share the same mistake.
3. **A tool is an operation of `engine`**, called by its name (`Session::call`) with the schemas of the `catalogue`. What it
   declares about its effects becomes its annotations. New functionality for AI goes into `engine`, where all hosts can use it:
   `adjust_settings`, `turn_object`, `suggest_orientations`, `compare_alternatives`, `draw_objects` and `draw_layer`.
4. **Files have names, not contents.** A model in Base64 does not fit in a conversation. `import_file`, `open_job_file`,
   `save_job_file` and `save_gcode` take a name inside one folder. They follow no links and never replace a file.
5. **Decisions use real plans.** `suggest_orientations` ranks sides with estimates from the surface, and `compare_alternatives`
   plans up to eight ideas and verifies them, without changing the document.
6. **Undo protects most work, and the user the rest.** Changes can be undone. Replacing the whole document cannot, so the server
   asks the user through the client (`elicitation/create`). If the client cannot ask, it refuses.
7. **No tool goes around verification.** G-code only comes from `WriteGcode`, which needs a `Verified` program. The job file
   repeats the result without AI.
8. **In the browser, the page registers its tools with WebMCP**, if the browser has it and only after the user ticks
   "Assistant", in every visit. The assistant can neither throw the document away nor save files. Slow tools run in the workers as a
   job that the user sees and can cancel.

## Alternatives

| Alternative | Why not |
|---|---|
| The SDK `rmcp` as the server | It needs `tokio`, does not build for wasm as it is, and hides little now that there are no sessions |
| The page connects to a local program through a WebSocket | Another program to install, and Chrome asks for permission to reach the local network |
| The page calls the interface of an AI company | It needs a key of the user in the page, and ties the app to one company. Added later: see [0012](0012-chat-with-claude.md) |
| A remote server | The models would leave the device |
| Pictures as SVG | Models look at PNG pictures, and most cannot at SVG |

## Consequences

- WebMCP is a draft of a W3C community group that has changed its name twice, and only some browsers try it. All that depends on it
  is in `page_tools.rs`. The browser test uses a stand-in, so it has not been tried with a real assistant.
- In the browser, a tool is only answered while the page is visible, because a hidden page is not drawn.
- The server has one document. Two conversations with the same process share it.
