# 0020: An extension for Claude Desktop with a view in 3D

Status: accepted and implemented. Tested in Chrome with the rules that Claude sends for such pages, and inside Claude Desktop on macOS; not yet on Windows.
Date: 2026-12-27.

## Decision

1. **One file installs everything**: `slicerin.mcpb` (MCP Bundle) has the native server `slicerin-mcp`, the page of the view and a
   manifest. The user only chooses the folder of the models, and the one offered (`Documents/Slicerin`) is made if it is missing.
   `extension/build.mjs` builds it for one computer, and the CI for macOS and Windows.
2. **The view is a page of MCP Apps** (`io.modelcontextprotocol/ui`). The tool `show_model` opens it. Clients that do not announce
   this extension of the protocol hear nothing of it, and all other tools stay as they were.
3. **The page is the scene of `app`, not another viewer.** `slicerin-viewer` is a second program of that crate, with `View` and the controls of the
   layers, and without the document, the planners and the readers. It cannot change anything.
4. **`engine` writes the data** as a `Scene`: machine, triangles, preview and report. The page asks for it through the client with the tool
   `read_view`, which the model does not see, compressed and in parts of 90,000 bytes. Claude puts answers above
   about 150,000 letters somewhere else.
5. **A view is named after its content** and does not change with the document, so what is further up in the conversation stays
   true. The server keeps the latest twelve; an older one asks for the model to be shown again.
6. **The page needs no network and says why it fails.** It is a single file, so it declares no addresses.

## Does wasm work there?

The rules of the page decide it. Those of Claude (`www.claudemcpcontent.com/mcp_apps`, read on 2026-12-27) have `'unsafe-eval'`, which allows
WebAssembly. The rules that the specification gives for a page that declares nothing do not, and there is no way yet to
[ask for it](https://github.com/modelcontextprotocol/ext-apps/issues/605). In such a client the page shows the reason, and `draw_objects` still gives pictures.
`tests/browser/viewer.mjs` tries both, with the frames inside each other, because the program must also start without an address of its own.

## Alternatives

| Alternative | Why not |
|---|---|
| The whole app in the frame | About twice the size, and two documents that could differ |
| A small viewer in JavaScript | It would work under stricter rules, but layers, paths and the simulation of the cutter would exist twice |
| The page inside the server program | `cargo build` would depend on a build for wasm |
| The data in the answer of `show_model` | The model would read it, and it is too long |
| The server in wasm with the Node.js of Claude Desktop | One file for all systems, but slower and without threads |

## What is missing

- A trial inside Claude Desktop on Windows.
- A signature of Apple and Microsoft for the server.
- The extension does not update itself: a newer file has to be installed.

## References

- [MCP Apps, revision 2026-01-26](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx)
- [MCP Bundles, manifest 0.3](https://github.com/modelcontextprotocol/mcpb/blob/main/MANIFEST.md)
