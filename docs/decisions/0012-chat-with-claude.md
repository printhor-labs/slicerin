# 0012: Chat with Claude inside the app

Status: accepted and implemented. Tested with the real API of Claude; the automated tests use stand-ins.
Date: 2026-12-23.

## Decision

1. **The app has a chat that calls the Messages API itself**, from the page or from the window, without a server of ours. The user
   connects it with an API key of their own account in the Claude Console. In the native window, `ANTHROPIC_API_KEY` or the sign-in of
   `ant auth login` also work.
2. **The tools are those of decision [0009](0009-ai-clients.md)**: the operations of `engine`, called by name in the open document.
   The chat also gets `draw_objects` and `draw_layer`, because it can show pictures to the model. What a model should know about the
   operations is `GUIDE` in `engine`, shared with `mcp`; each host adds how it handles files.
3. **The conversation knows nothing about the network or the interface** (`chat.rs`). `claude.rs` is the only module that connects,
   with the official SDK, which uses `fetch` in wasm. So everything is tested with a server that is not real, on both targets.
4. **The key is remembered on this device**, unless the user unticks "Remember it on this device" (until 2026-12-27 it was the other way
   around; the owner did not want to write it in each visit). The same holds for the server of decision
   [0016](0016-own-ai-server.md). Both stay known when the user goes from one to the other or disconnects; without the tick they are
   deleted from the storage. The key is never in jobs, settings or logs, and only goes to Anthropic. The page says what leaves the device before the user connects, and nothing leaves it before that.
5. **The user stays in control.** Each tool appears in the conversation, every change can be undone, and "Stop" ends the answer and its
   calculation. Tools that throw work away are not offered, and only the user saves files. After 60 rounds of tools, Claude stops and
   the user decides.
6. **The history only grows**, as Claude demands for its thoughts, and the instructions and tools are always the same, so that they are
   read from the cache. Answers that were cut off, declined or stopped do not enter it. Long conversations are summarized by the service.
7. **The model is Claude Opus 5.6** with medium effort. If it declines a request, another model may answer
   (`fallbacks`). It needs an account that allows to keep data for 30 days.

This takes back one line of decision 0009, which rejected a key of the user in the page. The owner asked for the chat, and WebMCP
still needs a browser that few people have. A page usually must not have a key because all visitors could read it; here, each user
writes their own, and nobody else gets it.

## Alternatives

| Alternative | Why not |
|---|---|
| Sign in with the account of claude.ai | Anthropic [does not permit](https://code.claude.com/docs/en/legal-and-compliance) other applications to offer it or to use its plans |
| A server that keeps the key | The app has no server, and the models would pass through it |
| Managed Agents | The loop and the tools would run away from the open document, and sessions are kept |
| Our own code for the interface | The SDK exists, is tested, and reads the stream of events and repeats failed requests |
| Several AI services | Each has its own rules for tools and history. `chat.rs` can get a second connection when somebody needs it |

## Consequences

- The program for the browser grows from 12.6 to 16.1 MB (5.9 MB compressed), because the SDK describes the whole interface.
- The instructions and tools are about 28,000 tokens. They are paid in full once per conversation, and then at the price of the cache.
- An organization that does not keep data at all cannot use the chat from a browser, because the service refuses it.
- Other pages of the same site and people with the same browser profile can read a key that is remembered. It is not encrypted.
- Tools only run while the page is visible, as in decision 0009.
- `draw_layer` plans everything again for each picture.
- The app is tied to one company in `claude.rs` and in the types of `chat.rs`. All other parts work without it.
