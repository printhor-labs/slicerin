// Opens the view in 3D of the extension in a headless Chrome, as Claude Desktop shows it: a frame inside
// another frame, without a network and with the same rules for what a page may do. This script takes the place of
// the client, and everything else is real: the page and the server.
//
// 1. shows a part, and turns it;
// 2. shows the layers of a print and the path of a milling program, on a narrow and on a wide frame;
// 3. shows a view that the server does not keep any more, which must say so;
// 4. uses the stricter rules of the specification, which allow no WebAssembly: the page must give the reason.
//
// Usage: node tests/browser/viewer.mjs <viewer.html> <slicerin-mcp> [folder for screenshots]
// It needs Node.js 22 or later and Chrome; CHROME is the path of the latter.
import { spawn } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";

const [page, program, pictures] = process.argv.slice(2).map((path) => resolve(path));
if (!page || !program) {
  console.error("usage: node tests/browser/viewer.mjs <viewer.html> <slicerin-mcp> [folder for screenshots]");
  process.exit(2);
}
const CHROME = process.env.CHROME ?? ["/usr/bin/google-chrome", "/usr/bin/chromium",
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"].find(existsSync);
const TIMEOUT = 20_000;
const KIND = "text/html;profile=mcp-app";
/// What Claude sent on 2026-12-27 with https://www.claudemcpcontent.com/mcp_apps, without the addresses of its own files.
const CLAUDE = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' blob: data:; style-src 'unsafe-inline'; " +
  "img-src data: blob:; connect-src blob: data:; font-src data:; media-src blob: data:; worker-src blob:; " +
  "frame-src blob: data:; base-uri 'self'; object-src 'none'; form-action 'none'";
/// The rules of MCP Apps for a page that declares nothing.
const STRICT = "default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; " +
  "img-src 'self' data:; media-src 'self' data:; connect-src 'none'";

const folder = mkdtempSync(join(tmpdir(), "slicerin-viewer-"));
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
function check(condition, text) {
  if (!condition) throw new Error(text);
  console.log(`ok: ${text}`);
}
async function until(question, text) {
  const start = Date.now();
  for (;;) {
    const answer = await question();
    if (answer) return answer;
    if (Date.now() - start > TIMEOUT) throw new Error(`too slow: ${text}`);
    await sleep(50);
  }
}

// The server of Slicerin, as a client starts it.
const models = join(folder, "models");
mkdirSync(models);
cpSync(resolve(import.meta.dirname, "../../fixtures/step.stl"), join(models, "step.stl"));
const child = spawn(program, ["--folder", models, "--viewer", page], { stdio: ["pipe", "pipe", "inherit"] });
const waiting = new Map();
let last = 0;
createInterface({ input: child.stdout }).on("line", (line) => {
  const { id, result, error } = JSON.parse(line);
  waiting.get(id)?.({ result, error });
  waiting.delete(id);
});
const ask = (method, params) => new Promise((done) => {
  waiting.set(++last, done);
  child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id: last, method, params })}\n`);
});
const use = async (name, input = {}) => {
  const { result, error } = await ask("tools/call", { name, arguments: input });
  if (error || result.isError) throw new Error(`${name}: ${JSON.stringify(error ?? result.content)}`);
  return result;
};

// The page of the client, and the frame around the one of the server. They have different origins.
const CLIENT = `<!DOCTYPE html><title>Client</title><style>body { margin: 0; background: #262624; } iframe { border: 0; display: block; }</style>
<script>
  let frame, setup, calls = 0, inside;
  window.open_ = (next) => new Promise((done) => {
    setup = { ...next, done };
    calls = 0; inside = { size: undefined };
    frame?.remove();
    frame = document.createElement("iframe");
    frame.style.width = next.width + "px";
    frame.style.height = "100px";
    frame.src = next.around;
    // A busy client gives the page its place only after it has started.
    if (next.isLate) frame.style.display = "none";
    document.body.append(frame);
  });
  window.state = () => ({ calls, ...inside });
  const context = (more) => ({ displayMode: "inline", availableDisplayModes: ["inline", "fullscreen"], locale: setup.locale, ...more });
  addEventListener("message", async ({ source, data }) => {
    if (source !== frame.contentWindow) return;
    const { id, method, params } = data;
    const reply = (message) => frame.contentWindow.postMessage({ jsonrpc: "2.0", ...message }, "*");
    if (method === "around/ready") reply({ method: "around/page", params: { html: setup.html } });
    else if (method === "ui/initialize") reply({ id, result: { protocolVersion: "2026-01-26", hostInfo: { name: "test", version: "1" }, hostCapabilities: { serverTools: {} }, hostContext: context() } });
    else if (method === "ui/notifications/initialized") {
      reply({ method: "ui/notifications/tool-input", params: { arguments: {} } });
      reply({ method: "ui/notifications/tool-result", params: setup.result });
      if (setup.isLate) setTimeout(() => { frame.style.display = ""; }, 300);
      setup.done();
    } else if (method === "ui/notifications/size-changed") {
      inside.size = params;
      frame.style.height = params.height + "px";
    } else if (method === "ui/request-display-mode") {
      frame.style.width = "100vw"; frame.style.height = "100vh";
      inside.mode = params.mode;
      reply({ id, result: { mode: params.mode } });
    } else if (method === "tools/call") {
      calls += 1;
      const answer = await fetch("/call", { method: "POST", body: JSON.stringify({ method, params }) });
      reply({ id, ...(await answer.json()) });
    } else if (id !== undefined && method) reply({ id, error: { code: -32601, message: method } });
  });
</script><body></body>`;
const AROUND = `<!DOCTYPE html><style>html, body { margin: 0; height: 100%; } iframe { border: 0; width: 100%; height: 100%; display: block; }</style><body><script>
  let inner;
  addEventListener("message", ({ source, data }) => {
    if (source === parent && data.method === "around/page") {
      inner = document.createElement("iframe");
      inner.setAttribute("sandbox", "allow-scripts");
      inner.srcdoc = data.params.html;
      document.body.append(inner);
    } else if (source === parent) inner.contentWindow.postMessage(data, "*");
    else if (source === inner?.contentWindow) parent.postMessage(data, "*");
  });
  parent.postMessage({ method: "around/ready" }, "*");
</script></body>`;
const site = createServer(async (request, response) => {
  const { pathname } = new URL(request.url, "http://localhost");
  if (pathname === "/call") {
    let text = "";
    for await (const piece of request) text += piece;
    const { method, params } = JSON.parse(text);
    return response.end(JSON.stringify(await ask(method, params)));
  }
  const rules = { "/claude": CLAUDE, "/strict": STRICT }[pathname];
  if (rules) response.setHeader("content-security-policy", rules);
  response.setHeader("content-type", "text/html; charset=utf-8");
  response.end(rules ? AROUND : CLIENT);
});
await new Promise((done) => site.listen(0, "127.0.0.1", done));
const { port } = site.address();

const profile = join(folder, "profile");
const chrome = spawn(CHROME, ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run",
  // Scrollbars that take room, as on a computer with a mouse.
  "--disable-features=OverlayScrollbar",
  "--enable-unsafe-swiftshader", "--window-size=1300,900", ...(process.env.CI ? ["--no-sandbox"] : []), "about:blank"], { stdio: "ignore" });
let isGood = false;
try {
  const file = join(profile, "DevToolsActivePort");
  await until(() => existsSync(file) && readFileSync(file, "utf8").includes("\n"), "Chrome starts");
  const devtools = readFileSync(file, "utf8").split("\n")[0];
  const pages = await (await fetch(`http://127.0.0.1:${devtools}/json`)).json();
  const socket = new WebSocket(pages.find((one) => one.type === "page").webSocketDebuggerUrl);
  await new Promise((done, failed) => { socket.onopen = done; socket.onerror = failed; });
  const asked = new Map();
  const errors = [];
  /// The frames, which may be in another process, and where their scripts run.
  const places = [];
  let count = 0;
  const send = (method, params = {}, sessionId = undefined) => new Promise((done, failed) => {
    asked.set(++count, { done, failed });
    socket.send(JSON.stringify({ id: count, method, params, sessionId }));
  });
  const listen = async (session) => {
    await send("Runtime.enable", {}, session);
    await send("Target.setAutoAttach", { autoAttach: true, waitForDebuggerOnStart: false, flatten: true }, session);
  };
  socket.onmessage = ({ data }) => {
    const { id, method, params, result, error, sessionId } = JSON.parse(data);
    if (id) {
      const { done, failed } = asked.get(id);
      error ? failed(new Error(error.message)) : done(result);
    } else if (method === "Target.attachedToTarget") listen(params.sessionId).catch(() => {});
    else if (method === "Runtime.executionContextCreated") places.push({ context: params.context.id, sessionId });
    else if (method === "Runtime.exceptionThrown") errors.push(params.exceptionDetails.exception?.description ?? params.exceptionDetails.text);
    else if (method === "Runtime.consoleAPICalled" && params.type === "error") errors.push(params.args.map((arg) => arg.value ?? arg.description).join(" "));
  };
  await listen();
  await send("Page.enable");
  await send("Page.navigate", { url: `http://127.0.0.1:${port}/` });
  const run = async (expression) => {
    const { result, exceptionDetails } = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  };
  /// Asks the innermost page.
  const inside = async (expression) => {
    for (const { context, sessionId } of places.toReversed()) {
      const question = `document.getElementById("larger") ? JSON.stringify(${expression}) : undefined`;
      const answer = await send("Runtime.evaluate", { expression: question, contextId: context, returnByValue: true }, sessionId).catch(() => {});
      if (answer?.result?.value !== undefined) return JSON.parse(answer.result.value);
    }
    return undefined;
  };
  const state = () => inside(`document.getElementById("state").textContent`);
  const picture = async (name) => {
    const { data } = await send("Page.captureScreenshot", { format: "png" });
    if (pictures) {
      mkdirSync(pictures, { recursive: true });
      writeFileSync(join(pictures, `${name}.png`), Buffer.from(data, "base64"));
    }
    return data;
  };
  const settled = async () => {
    let before;
    for (let i = 0; i < 40; i += 1) {
      const now = await picture("settling");
      if (now === before) return now;
      before = now;
      await sleep(250);
    }
    throw new Error("the picture never stands still");
  };
  await until(() => run("typeof open_ === 'function'"), "the client loads");

  // The client reads the page as Claude does.
  const hello = await ask("initialize", { protocolVersion: "2025-11-25", clientInfo: { name: "test", version: "1" },
    capabilities: { extensions: { "io.modelcontextprotocol/ui": { mimeTypes: [KIND] } } } });
  check(hello.result.instructions.includes("show_model"), "the server tells the model about the view");
  const { result: { tools } } = await ask("tools/list", {});
  const uri = tools.find((tool) => tool.name === "show_model")._meta.ui.resourceUri;
  const { result: { contents: [{ text: html, mimeType }] } } = await ask("resources/read", { uri });
  check(mimeType === KIND, "the page is a resource");

  const open = async (result, { width = 720, rules = "claude", locale = "en-US", isLate = false } = {}) => {
    const setup = { result, html, width, locale, isLate, around: `http://localhost:${port}/${rules}` };
    const start = Date.now();
    await run(`open_(${JSON.stringify(setup)})`);
    return start;
  };
  const visible = async (start, what) => {
    try {
      await until(async () => (await state()) === "", what);
    } catch (error) {
      await picture("failed");
      throw new Error(`${error.message}. The page says: ${await state()}. Errors: ${errors.join("\n")}. ${JSON.stringify(await run("state()"))}`);
    }
    check(true, `${what} (${Date.now() - start} ms)`);
  };
  const drag = async (x, y, to) => {
    const mouse = (type, at, buttons) => send("Input.dispatchMouseEvent", { type, x: at, y, button: "left", buttons, clickCount: 1 });
    await mouse("mousePressed", x, 1);
    for (let at = x; at < to; at += 12) await mouse("mouseMoved", at, 1);
    await mouse("mouseReleased", to, 0);
  };

  await use("import_file", { file: "step.stl" });
  await visible(await open(await use("show_model")), "a part is visible");
  const [still] = [await settled(), await picture("part")];
  const isFull = async () => { const { size } = await run("state()"); return size?.width === 720 && size.height === 480; };
  await until(isFull, "the page tells its size");
  check(true, "the page tells its size");
  await drag(360, 300, 460);
  check((await settled()) !== still, "the user turns it");
  await picture("part-turned");

  await open(await use("show_model"), { isLate: true });
  await until(isFull, "the page tells its size when it gets its place late");
  check(true, "the page tells its size when it gets its place late");

  await use("plan_objects");
  const print = await use("show_model", { plan: 1 });
  await visible(await open(print, { locale: "es-ES" }), "the layers of a print are visible");
  await settled();
  await picture("print");
  check((await inside(`document.getElementById("larger").textContent`)) === "Ampliar", "the page speaks the language of the client");
  const button = await inside(`document.getElementById("larger").getBoundingClientRect().toJSON()`);
  for (const type of ["mousePressed", "mouseReleased"]) {
    await send("Input.dispatchMouseEvent", { type, x: button.x + 10, y: button.y + 10, button: "left", clickCount: 1 });
  }
  await until(async () => (await run("state()")).mode === "fullscreen", "the client shows it larger");
  await settled();
  await picture("print-large");
  await visible(await open(print, { width: 340 }), "the layers fit on a phone");
  await settled();
  await picture("print-narrow");

  await use("adjust_settings", { changes: { profile: "mill" } });
  await use("plan_objects");
  await visible(await open(await use("show_model", { plan: 2 })), "the path of a cutter is visible");
  await settled();
  await picture("mill");
  check(errors.length === 0, `the page has no errors ${errors.join("\n")}`);

  await open({ content: [], structuredContent: { view: "0123456789abcdef", parts: 1, objects: ["old"] } });
  await until(async () => (await state())?.includes("not kept"), "an old view says that it is gone");
  await picture("gone");
  await open(print, { rules: "strict" });
  const reason = await until(async () => { const text = await state(); return text?.includes("The reason") && text; }, "strict rules are explained");
  check(/WebAssembly/i.test(reason), `a client without WebAssembly gives the reason: ${reason}`);
  await picture("strict");
  isGood = true;
  console.log("The view in 3D works.");
} catch (error) {
  console.error(`FAILED: ${error.message}`);
} finally {
  chrome.kill();
  child.kill();
  site.close();
  await sleep(500);
  rmSync(folder, { recursive: true, force: true, maxRetries: 5 });
}
process.exit(isGood ? 0 : 1);
