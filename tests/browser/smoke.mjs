// Uses the web app in a headless Chrome as a person would, without a network:
//
// 1. loads the page from a local server, waits until it is stored in the browser, and changes the
//    settings;
// 2. stops the server and loads the page again, which must keep the settings;
// 3. opens a model, slices it, downloads the G-code and compares it with that of the command line;
//    It does the same with the points of a scan and with photos of an object;
//    It chooses curved layers and continuous infill in the page, and compares their G-code too;
//    It sends the first one to a printer as a dry run, through a stand-in for the USB port;
// 4. cancels a larger job, starts it again, and checks that the page answers in the meantime;
// 5. lets an assistant use the page, through a stand-in for the interface that a browser with an
//    assistant has (WebMCP);
// 6. lets Claude make a part in the chat. The answers come from this script, not from Anthropic, and
//    no key is needed;
// 7. uses a screen like that of a phone, which offers its camera.
//
// It fails if the console has an error or the panel "Issues" of Chrome lists anything.
//
// It presses buttons in the accessible version of the page, which is made of HTML elements, and
// checks that version with axe-core if AXE is the path of its axe.min.js.
//
// Usage: node tests/browser/smoke.mjs <dist> <slicerin> [folder for screenshots]
// It needs Node.js 22 or later and Chrome; CHROME is the path of the latter.
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, normalize, resolve } from "node:path";

const [dist, cli, pictures] = process.argv.slice(2).map((path) => resolve(path));
if (!dist || !cli) {
  console.error("usage: node tests/browser/smoke.mjs <dist> <slicerin> [folder for screenshots]");
  process.exit(2);
}
const CHROME = process.env.CHROME ?? ["/usr/bin/google-chrome", "/usr/bin/chromium",
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"].find(existsSync);
const FIXTURES = resolve(import.meta.dirname, "../../fixtures");
const TIMEOUT = 90_000;
/// The longest time in which the page does nothing else while it slices, in ms. A blocked page takes
/// seconds. Drawing the result does not count: without a graphics card, Chrome needs seconds for it,
/// and the page waits.
const LONGEST_PAUSE = 700;

const folder = mkdtempSync(join(tmpdir(), "slicerin-smoke-"));
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/// Points on a ring, as text. The noise repeats, so the file is always the same.
function scan(count) {
  let state = 1;
  const random = () => (state = (Math.imul(state, 1664525) + 1013904223) >>> 0) / 2 ** 32;
  const lines = Array.from({ length: count }, () => {
    const [a, b] = [2 * Math.PI * random(), 2 * Math.PI * random()];
    const tube = 6 + 0.1 * random();
    const radius = 18 + tube * Math.cos(b);
    return [radius * Math.cos(a), radius * Math.sin(a), tube * Math.sin(b)].map((v) => v.toFixed(4)).join(" ");
  });
  return Buffer.from(lines.join("\n") + "\n");
}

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

// A static site in a folder, as in GitHub Pages.
function serve() {
  const types = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm",
    ".svg": "image/svg+xml", ".png": "image/png", ".webmanifest": "application/manifest+json" };
  const server = createServer((request, response) => {
    const url = new URL(request.url, "http://localhost");
    const path = url.pathname.replace(/^\/site\//, "/");
    const file = join(dist, normalize(path === "/" ? "/index.html" : path));
    if (!file.startsWith(dist) || !existsSync(file)) return response.writeHead(404).end();
    response.writeHead(200, { "content-type": types[extname(file)] ?? "text/plain" });
    // What the page finds when it asks for a newer version.
    const isNewer = server.isNewer && url.searchParams.has("version");
    const newer = () => readFileSync(file, "utf8").replaceAll(/(slicerin-app-)[0-9a-f]/g, "$1x").replaceAll("-x", "-0a");
    response.end(isNewer ? newer() : readFileSync(file));
  });
  return new Promise((done) => server.listen(0, "127.0.0.1", () => done(server)));
}

// The DevTools protocol: https://chromedevtools.github.io/devtools-protocol/
async function connect(profile) {
  const file = join(profile, "DevToolsActivePort");
  await until(() => existsSync(file) && readFileSync(file, "utf8").includes("\n"), "Chrome starts");
  const port = readFileSync(file, "utf8").split("\n")[0];
  const pages = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const socket = new WebSocket(pages.find((page) => page.type === "page").webSocketDebuggerUrl);
  await new Promise((done, failed) => { socket.onopen = done; socket.onerror = failed; });
  const waiting = new Map();
  const errors = [];
  /// What Chrome lists in the panel "Issues", such as a field without an id.
  const issues = new Set();
  const finished = { count: 0 };
  /// How many times the browser asked before it closed the page. The answer is to stay.
  const asked = { count: 0 };
  /// What answers in the place of Claude.
  const claude = { requests: [], answers: [] };
  let count = 0;
  socket.onmessage = ({ data }) => {
    const { id, method, params, result, error } = JSON.parse(data);
    if (id) {
      const { done, failed } = waiting.get(id);
      error ? failed(new Error(error.message)) : done(result);
    } else if (method === "Runtime.exceptionThrown") {
      const { text, exception } = params.exceptionDetails;
      errors.push(exception?.description ?? text);
    } else if (method === "Audits.issueAdded") {
      issues.add(JSON.stringify(params.issue));
    } else if (method === "Fetch.requestPaused") {
      answerForClaude(params, claude, send).catch((error) => errors.push(error.message));
    } else if (method === "Page.javascriptDialogOpening") {
      asked.count += params.type === "beforeunload";
      send("Page.handleJavaScriptDialog", { accept: false }).catch((error) => errors.push(error.message));
    } else if (method === "Browser.downloadProgress" && params.state === "completed") {
      finished.count += 1;
    } else if (method === "Runtime.consoleAPICalled" && params.type === "error") {
      errors.push(params.args.map((arg) => arg.value ?? arg.description).join(" "));
    }
  };
  const send = (method, params = {}) => new Promise((done, failed) => {
    waiting.set(++count, { done, failed });
    // A promise of the page may never end, for example when the disk is too full to store the app.
    setTimeout(() => failed(new Error(`no answer: ${method} ${params.expression ?? ""}`)), TIMEOUT);
    socket.send(JSON.stringify({ id: count, method, params }));
  });
  const run = async (expression) => {
    const options = { expression, awaitPromise: true, returnByValue: true };
    const { result, exceptionDetails } = await send("Runtime.evaluate", options);
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description);
    return result.value;
  };
  return { send, run, errors, issues, finished, claude, asked };
}

// Answers a request to the Messages API with the next message, as a stream of events:
// https://platform.claude.com/docs/en/build-with-claude/streaming
async function answerForClaude({ requestId, request }, claude, send) {
  const base64 = (text) => Buffer.from(text).toString("base64");
  const answer = (responseCode, type, body) => send("Fetch.fulfillRequest", { requestId, responseCode,
    responseHeaders: Object.entries({ "content-type": type, "access-control-allow-origin": "*",
      "access-control-allow-headers": Object.keys(request.headers).join(",") + ",authorization,content-type,"
        + (request.headers["Access-Control-Request-Headers"] ?? ""),
    }).map(([name, value]) => ({ name, value })), body: base64(body) });
  if (request.method === "OPTIONS") return answer(204, "text/plain", "");
  const parts = request.postDataEntries.map(({ bytes }) => Buffer.from(bytes, "base64"));
  const body = JSON.parse(Buffer.concat(parts).toString());
  claude.requests.push({ url: request.url, headers: request.headers, body });
  const block = claude.answers.shift();
  const isTool = block.type === "tool_use";
  const usage = { input_tokens: 10, output_tokens: 20 };
  const message = { id: "msg", type: "message", role: "assistant", model: body.model, content: [],
    stop_reason: null, stop_sequence: null, usage };
  const start = isTool ? { ...block, input: {} } : { ...block, text: "" };
  const delta = isTool ? { type: "input_json_delta", partial_json: JSON.stringify(block.input) }
    : { type: "text_delta", text: block.text };
  const events = [
    { type: "message_start", message },
    { type: "content_block_start", index: 0, content_block: start },
    { type: "content_block_delta", index: 0, delta },
    { type: "content_block_stop", index: 0 },
    { type: "message_delta", delta: { stop_reason: isTool ? "tool_use" : "end_turn", stop_sequence: null }, usage },
    { type: "message_stop" },
  ];
  const text = events.map((event) => `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`);
  return answer(200, "text/event-stream", text.join(""));
}

// A ring of many triangles, which takes some seconds.
function torus(around, across) {
  const bytes = Buffer.alloc(84 + 50 * 2 * around * across);
  bytes.writeUInt32LE(2 * around * across, 80);
  const point = (i, j) => {
    const [a, b] = [(2 * Math.PI * i) / around, (2 * Math.PI * j) / across];
    const radius = 30 + 12 * Math.cos(b);
    return [radius * Math.cos(a), radius * Math.sin(a), 12 * Math.sin(b)];
  };
  let at = 84;
  for (let i = 0; i < around; i++) {
    for (let j = 0; j < across; j++) {
      const [a, b, c, d] = [point(i, j), point(i + 1, j), point(i + 1, j + 1), point(i, j + 1)];
      for (const corners of [[a, b, c], [a, c, d]]) {
        corners.flat().forEach((value, k) => bytes.writeFloatLE(value, at + 12 + 4 * k));
        at += 50;
      }
    }
  }
  return bytes;
}

// What a browser with an assistant offers to a page: https://webmachinelearning.github.io/webmcp/
const ASSISTANT = `window.toolManager = {
  tools: new Map(),
  registerTool(tool, { signal }) {
    this.tools.set(tool.name, tool);
    signal.addEventListener("abort", () => this.tools.delete(tool.name));
    return Promise.resolve();
  },
  use(name, input) {
    const options = { signal: new AbortController().signal };
    return this.tools.get(name).execute(input, options);
  },
};`;

// A printer at a USB port, in the place of https://wicg.github.io/serial/. It checks the numbers and
// checksums, and asks for one line again as if it had been damaged.
const PRINTER = `Object.defineProperty(navigator, "serial", { value: {
  lines: [], errors: [], held: [], isHeld: false, last: 0, isOpen: false, damaged: 5, holdAt: -1,
  async requestPort() {
    const printer = this;
    let [answers, text] = [null, ""];
    const say = (line) => answers.enqueue(new TextEncoder().encode(line + "\\n"));
    this.release = () => { this.isHeld = false; this.held.splice(0).forEach(say); };
    const obey = (line) => {
      if (line === "M112") {
        printer.held = [];
        printer.isHeld = false;
        printer.holdAt = -1;
        printer.isHalted = true;
        return say("Error:Printer halted. kill() called!\\nok");
      }
      if (line === "M999 S1") {
        printer.isHalted = false;
        return say("echo: Resumed. Homing (G28) is required\\nok");
      }
      if (printer.isHalted) return printer.errors.push(line);
      const [, number, code, sum] = line.match(/^N(\\d+) (.*)\\*(\\d+)$/) ?? [];
      const right = [...line.split("*")[0]].reduce((all, letter) => all ^ letter.charCodeAt(), 0);
      if (code === "M110 N0") printer.last = 0;
      else if (Number(number) !== printer.last + 1 || Number(sum) !== right) return printer.errors.push(line);
      else if (printer.damaged === Number(number)) {
        printer.damaged = 0;
        return say("Error:checksum mismatch, Last Line: " + printer.last + "\\nResend: " + number + "\\nok");
      } else {
        printer.last += 1;
        printer.lines.push(code);
      }
      if (printer.lines.length === printer.holdAt) printer.isHeld = true;
      printer.isHeld ? printer.held.push("ok") : say("ok");
    };
    return {
      async open({ baudRate }) {
        printer.isOpen = true;
        printer.baudRate = baudRate;
        this.readable = new ReadableStream({ start: (controller) => { answers = controller; } });
        this.writable = new WritableStream({ write(bytes) {
          const lines = (text + new TextDecoder().decode(bytes)).split("\\n");
          text = lines.pop();
          lines.forEach(obey);
        } });
        say("start");
      },
      async close() {
        if (this.readable.locked || this.writable.locked) throw new Error("the port is in use");
        printer.isOpen = false;
      },
    };
  },
} });`;

// Tells when a worker says something, before the page does anything with it.
const WORKERS = `window.Worker = class extends Worker {
  constructor(...args) {
    super(...args);
    this.addEventListener("message", () => window.worker_spoke?.());
  }
};`;

/** A lens of 48 × 40 mm whose top is almost level, as an STL file. */
function lensAsStl() {
  const [columns, rows] = [24, 20];
  const at = (x, y, isTop) => [2 * x, 2 * y, isTop ? 6 - ((2 * x - 24) ** 2 + (2 * y - 20) ** 2) / 400 : 0];
  const quads = [];
  for (let x = 0; x < columns; x++) {
    for (let y = 0; y < rows; y++) {
      const corners = [[x, y], [x + 1, y], [x + 1, y + 1], [x, y + 1]];
      quads.push(corners.map(([x, y]) => at(x, y, true)), corners.toReversed().map(([x, y]) => at(x, y, false)));
    }
  }
  const wall = (a, b) => quads.push([at(...a, false), at(...b, false), at(...b, true), at(...a, true)]);
  for (let x = 0; x < columns; x++) {
    wall([x, 0], [x + 1, 0]);
    wall([x + 1, rows], [x, rows]);
  }
  for (let y = 0; y < rows; y++) {
    wall([columns, y], [columns, y + 1]);
    wall([0, y + 1], [0, y]);
  }
  const triangles = quads.flatMap(([a, b, c, d]) => [[a, b, c], [a, c, d]]);
  const file = Buffer.alloc(84 + 50 * triangles.length);
  file.writeUInt32LE(triangles.length, 80);
  triangles.forEach((triangle, index) => triangle.flat().forEach((number, place) =>
    file.writeFloatLE(number, 84 + 50 * index + 12 + 4 * place)));
  return file;
}

async function main(browser, server) {
  const { send, run, errors, issues, finished, claude, asked: leaving } = browser;
  const address = `http://127.0.0.1:${server.address().port}/site/`;
  await Promise.all(["Page", "Runtime", "Audits"].map((domain) => send(`${domain}.enable`)));
  await send("Page.addScriptToEvaluateOnNewDocument", { source: ASSISTANT });
  await send("Page.addScriptToEvaluateOnNewDocument", { source: WORKERS });
  await send("Page.addScriptToEvaluateOnNewDocument", { source: PRINTER });
  await send("Page.addScriptToEvaluateOnNewDocument", {
    source: `localStorage.getItem("slicerin.language") ?? localStorage.setItem("slicerin.language", "en")` });
  const downloads = join(folder, "downloads");
  mkdirSync(downloads);
  await send("Browser.setDownloadBehavior", { eventsEnabled: true, behavior: "allow", downloadPath: downloads });

  const status = () => run("document.getElementById('status')?.textContent ?? ''");
  const says = (text) => until(async () => (await status()).includes(text), `"${text}"`);
  const load = async () => {
    await send("Page.navigate", { url: address });
    await says("Open or drop a model or a scan");
  };
  const picture = async (name) => {
    if (!pictures) return;
    mkdirSync(pictures, { recursive: true });
    await sleep(400);
    const { data } = await send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(pictures, `${name}.png`), Buffer.from(data, "base64"));
  };
  const drop = (name, bytes) => run(`(async () => {
    const response = await fetch("data:application/octet-stream;base64,${bytes.toString("base64")}");
    const data = new DataTransfer();
    data.items.add(new File([await response.arrayBuffer()], ${JSON.stringify(name)}));
    const event = new DragEvent("drop", { dataTransfer: data, bubbles: true, cancelable: true });
    document.getElementById("app").dispatchEvent(event);
  })()`);
  // Waits until frames are quick again, so that what was drawn before is not measured. Without a
  // graphics card that may take seconds.
  const settled = () => run(`new Promise((done) => {
    let [last, quick] = [performance.now(), 0];
    const next = () => {
      const now = performance.now();
      quick = now - last < 200 ? quick + 1 : 0;
      last = now;
      quick < 10 ? requestAnimationFrame(next) : done(true);
    };
    requestAnimationFrame(next);
  })`);
  // 2 is Ctrl, and 4 is the command key of macOS.
  const command = process.platform === "darwin" ? 4 : 2;
  const press = async (key, code, number, modifiers = command) => {
    const event = { key, code, modifiers, windowsVirtualKeyCode: number };
    await send("Input.dispatchKeyEvent", { type: "rawKeyDown", ...event });
    await send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
  };
  // The other version of the page, made of elements.
  const showText = (isText) => run(`slicerinTextView.show(${isText})`);
  const named = (name) => `[...document.querySelectorAll("#interface button, #interface a, #interface input, #interface textarea")]
    .find((one) => (one.labels?.[0] ?? one).textContent === ${JSON.stringify(name)})`;
  const useNamed = async (name) => {
    await until(() => run(`Boolean(${named(name)}?.disabled === false)`), `"${name}" can be used`);
    await run(`${named(name)}.focus()`);
    await run(`${named(name)}.click()`);
    await sleep(200);
  };
  const writeNamed = async (name, text) => {
    await until(() => run(`Boolean(${named(name)})`), `there is "${name}"`);
    await run(`${named(name)}.focus()`);
    await send("Input.insertText", { text });
    await run(`${named(name)}.dispatchEvent(new Event("change"))`);
    await sleep(200);
  };
  const writeLayer = (layer) => writeField("Layer", layer);
  const writeField = async (name, value) => {
    await run(`(() => {
      const field = ${named(name)};
      field.focus();
      field.value = "${value}";
      field.dispatchEvent(new Event("change"));
    })()`);
    await sleep(200);
  };
  const pressNamed = async (name) => {
    await showText(true);
    await useNamed(name);
    await showText(false);
  };
  const problems = [];
  let examined = 0;
  const examine = async (what) => {
    if (!process.env.AXE) return;
    if (!(await run("Boolean(window.axe)"))) await run(readFileSync(process.env.AXE, "utf8") + ";true");
    const found = await run(`axe.run(document, { runOnly: ["wcag2a", "wcag2aa", "wcag2aaa", "wcag21a", "wcag21aa",
      "wcag22aa", "best-practice"], rules: { "target-size": { enabled: true } } }).then(({ violations }) =>
        violations.map(({ id, nodes }) => id + ": " + nodes.map(({ html }) => html).slice(0, 5).join(" | ")))`);
    problems.push(...found.map((text) => `${what}: ${text}`));
    examined += 1;
  };
  let used = 0;
  const downloaded = async (name) => {
    const file = join(downloads, name);
    // The file may exist before Chrome has written all of it.
    await until(() => finished.count > used && existsSync(file), `the download of ${name}`);
    used += 1;
    return readFileSync(file);
  };

  // Reads and uses the accessible version of all pages.
  const readable = async () => {
    await showText(true);
    await until(() => run(`document.querySelectorAll("#interface main h3").length > 0`), "the page has elements");
    check((await run(`document.getElementById("text").innerText`)).includes("plate.stl is 40.0 mm wide"),
      "the accessible version says what the scene shows");
    for (const page of ["Machine", "Filament", "Process", "Model"]) {
      await useNamed(page);
      await until(() => run(`document.title === "${page} – Slicerin"`), `the page ${page}`);
      check(await run(`document.activeElement.textContent === "${page}"`), `the focus stays on "${page}"`);
      await examine(`the page "${page}"`);
      await picture(`text-${page}`);
    }
    await useNamed("Settings");
    await until(() => run(`Boolean(document.activeElement.closest("[aria-modal]"))`), "the window has the focus");
    await examine("a window");
    await picture("text-window");
    await useNamed("Close");
    check(await run(`document.activeElement.textContent === "Settings"`), "the focus returns from a window");
    await showText(false);
  };

  // Selects details of the plate and cuts it, and leaves it as it was.
  const selected = async () => {
    const mouse = async (type, [x, y], buttons) => {
      await send("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons, clickCount: 1 });
      await sleep(60);
    };
    const drag = async (from, to) => {
      await mouse("mouseMoved", from, 0);
      await mouse("mousePressed", from, 1);
      for (const share of [0.3, 0.6, 1]) await mouse("mouseMoved", from.map((v, i) => v + share * (to[i] - v)), 1);
      await mouse("mouseReleased", to, 0);
    };
    const value = (name) => run(`Number(${named(name)}.value)`);
    const hasNamed = (name) => until(() => run(`Boolean(${named(name)})`), `there is "${name}"`);
    // The middle of the scene, where the middle of the part is, and its front below.
    const [center, front] = [[910, 394], [910, 480]];
    await pressNamed("Fit");
    await pressNamed("Surface");
    await drag(front, front);
    await showText(true);
    await hasNamed("Push or pull");
    await examine("a selected surface");
    await picture("text-surface");
    await showText(false);
    await picture("surface");
    await pressNamed("Hole");
    await pressNamed("List the holes");
    await showText(true);
    await until(() => run(`document.getElementById("text").innerText.includes("1. Through the part")`), "the holes are listed");
    await run(`[...document.querySelectorAll("#interface button")].find((one) => one.textContent.startsWith("1. ")).click()`);
    await hasNamed("Fill the hole");
    await showText(false);
    await picture("hole");
    await pressNamed("Whole part");
    await pressNamed("Supports");
  await picture("supports");
  await pressNamed("Cut");
    await pressNamed("With a box");
    await pressNamed("Only X");
    await showText(true);
    await hasNamed("X (mm)");
    const before = [await value("X (mm)"), await value("Y (mm)"), await value("Z (mm)")];
    await examine("a cut");
    await showText(false);
    await picture("cut-box");
    await drag(center, [center[0] + 80, center[1] + 30]);
    await picture("cut-moved");
    await showText(true);
    await until(async () => await value("X (mm)") !== before[0], "the numbers follow the cut");
    const after = [await value("X (mm)"), await value("Y (mm)"), await value("Z (mm)")];
    check(after[0] !== before[0] && after[1] === before[1] && after[2] === before[2],
      `the pointer moves a cut along one axis (${before} to ${after})`);
    await showText(false);
    await pressNamed("With a plane");
    await picture("cut-plane");
    await pressNamed("Cut here");
    await says("The part is cut");
    await picture("cut-parts");
    await pressNamed("Undo");
    await showText(true);
    await until(() => run(`Boolean(${named("Cut")}) && !document.getElementById("text").innerText.includes("2 parts on the bed")`),
      "the part is whole again");
    await showText(false);
  };

  // Sends G-code to a printer: a dry run, at first step by step and then alone.
  const printed = async (gcode) => {
    const commands = () => run("navigator.serial.lines");
    await pressNamed("Dry run");
    await pressNamed("Step by step");
    await pressNamed("Connect to the printer");
    await says("The printer is ready");
    await pressNamed("Home the axes");
    await says("The machine has found its origin");
    check((await commands()).join() === "G28", "the axes are homed when the user wants it");
    await run("navigator.serial.lines.length = 0");
    await pressNamed("Start the dry run");
    await pressNamed("Show path in realtime");
    for (const count of [2, 4, 6]) {
      await pressNamed("Send the next command");
      await until(async () => (await commands()).length === count, `the printer has ${count} commands`);
    }
    await sleep(300);
    check((await commands()).join() === "M104 S0,M400,M140 S0,M400,G21,M400", "each step waits for the user");
    await showText(true);
    await examine("a print by USB");
    await picture("text-printer");
    await showText(false);
    await picture("printer");
    await run("navigator.serial.isHeld = true");
    await pressNamed("Step by step");
    await run("navigator.serial.holdAt = 700; navigator.serial.release()");
    await until(() => run("navigator.serial.lines.length === 700"), "the printer is in the middle of a layer");
    await sleep(500);
    await picture("printer-layers");
    await pressNamed("Path");
    await sleep(300);
    await picture("printer-path");
    // A hidden page draws nothing, and the printer must not wait for it.
    await run(`(() => {
      const draw = window.requestAnimationFrame;
      const later = [];
      window.requestAnimationFrame = (call) => later.push(call);
      window.drawAgain = () => {
        window.requestAnimationFrame = draw;
        later.forEach((call) => draw.call(window, call));
      };
      navigator.serial.release();
    })()`);
    await until(() => run("navigator.serial.lines.at(-1) === 'M400' && navigator.serial.lines.length > 100"), "the whole print is sent");
    await run("window.drawAgain()");
    await says("The dry run is complete");
    const got = (await commands()).slice(6, -1);
    check(await run("navigator.serial.isOpen"), "the connection stays open after the print");
    // Again, with a pause and an emergency stop in the middle.
    const holdAfter = (count) => run(`navigator.serial.holdAt = navigator.serial.lines.length + ${count}`);
    const held = () => until(() => run("navigator.serial.isHeld"), "the printer is busy");
    await holdAfter(200);
    await pressNamed("Start the dry run");
    await held();
    await pressNamed("Pause print");
    await run("navigator.serial.release()");
    await says("The print is paused");
    const paused = (await commands()).length;
    await sleep(300);
    check((await commands()).length === paused && (await commands()).at(-1) === "M400", "nothing is sent during a pause");
    await holdAfter(50);
    await pressNamed("Resume");
    await held();
    await pressNamed("Emergency stop");
    await says("Emergency stop.");
    await picture("printer-alarm");
    const halted = (await commands()).length;
    await pressNamed("Clear the alarm (M999)");
    await says("The alarm is cleared");
    await pressNamed("Home the axes");
    await says("The machine has found its origin");
    check((await commands()).slice(halted).join() === "G28", "after an alarm, the printer works again");
    await pressNamed("Disconnect");
    await until(() => run("!navigator.serial.isOpen"), "the port is closed when the user disconnects");
    const heats = /^M(104|109|140|190) /;
    const places = (lines) => lines.filter((line) => /^G[0-35] .*[XYZ]/.test(line))
      .map((line) => line.split(" ").filter((word) => /^[GXYZIJPQ]/.test(word)).join(" ")).join("\n");
    check(places(got) === places(gcode.split("\n")), `a dry run follows the whole path, also while the page is hidden (${got.length} commands)`);
    check(!got.some((line) => heats.test(line) || / E/.test(line)), "a dry run neither heats nor extrudes");
    check(await run("navigator.serial.errors.length === 0 && navigator.serial.damaged === 0 && navigator.serial.baudRate === 115200"),
      "a damaged line is sent again, and all numbers and checksums are right");
  };

  await load();
  await run("navigator.serviceWorker.ready.then(() => true)");
  await until(() => run(`caches.keys().then(async (names) => {
    for (const name of names) if (await (await caches.open(name)).match("./")) return true;
    return false;
  })`), "the page is stored");
  const settings = join(folder, "settings.json");
  writeFileSync(settings, JSON.stringify({ process: { layer_height_mm: 0.25, walls: 3 } }));
  await drop("settings.json", readFileSync(settings));
  await says("The settings are those of settings.json");
  server.isNewer = true;
  await run(`dispatchEvent(new Event("online"))`);
  await says("A new version of Slicerin is ready");
  await picture("update");
  server.isNewer = false;
  const { installabilityErrors } = await send("Page.getInstallabilityErrors");
  check(installabilityErrors.length === 0, `Chrome can install the page ${JSON.stringify(installabilityErrors)}`);
  server.closeAllConnections();
  await new Promise((done) => server.close(done));
  await load();
  check(true, "the page starts without a network");
  await picture("start");

  const plate = readFileSync(join(FIXTURES, "plate.stl"));
  await drop("plate.stl", plate);
  await says("plate.stl is on the bed");
  await run("document.getElementById('app').focus()");
  await picture("model");
  await press("F6", "F6", 117, 0);
  await until(() => run(`document.activeElement.id === "to-text"`), "F6 leads out of the canvas");
  await picture("link");
  await readable();
  // The browser asks before the work is lost.
  send("Page.reload").catch(() => {});
  await until(() => leaving.count === 1, "the browser asks before it loads the page again");
  check((await status()).includes("plate.stl is on the bed"), "the work stays on the page");
  await selected();
  await run("document.getElementById('app').focus()");
  await press("Enter", "Enter", 13);
  await says("The G-code is ready");
  await picture("layers");
  // What the graphics card draws besides the layers. Its errors appear in the console.
  await showText(true);
  await until(() => run(`Boolean(${named("Layer")})`), "there is a field for the layer");
  // The field has a number already, so it is replaced.
  await writeLayer("12");
  await showText(false);
  await pressNamed("Only this one");
  await pressNamed("Real model below");
  await pressNamed("Path");
  await picture("model-below");
  await pressNamed("Next warning");
  await picture("warning");
  await pressNamed("Real model below");
  await pressNamed("Only this one");
  await pressNamed("Previous warning");
  await pressNamed("Discard result");
  await says("The result is discarded");
  await run("document.getElementById('app').focus()");
  await press("Enter", "Enter", 13);
  await says("The G-code is ready");
  check(true, "a result can be discarded and made again");
  await press("s", "KeyS", 83);
  const found = await downloaded("plate.gcode");
  const expected = join(folder, "expected.gcode");
  execFileSync(cli, ["slice", join(FIXTURES, "plate.stl"), "--settings", settings, "-o", expected]);
  check(found.equals(readFileSync(expected)), "the G-code is that of the command line, with the settings kept");
  await printed(found.toString());

  await press("z", "KeyZ", 90);
  await drop("trio.3mf", readFileSync(join(FIXTURES, "trio.3mf")));
  await says("The 3 parts of trio.3mf are on the bed");
  await picture("parts");
  await press("Enter", "Enter", 13);
  await says("The G-code is ready");
  await picture("parts-layers");
  await press("s", "KeyS", 83);
  const together = await downloaded("trio.gcode");
  execFileSync(cli, ["slice", join(FIXTURES, "trio.3mf"), "--settings", settings, "-o", expected]);
  check(together.equals(readFileSync(expected)), "several parts of a 3MF file give the same G-code too");

  // Layers that follow the top of a lens, chosen in the page.
  await press("z", "KeyZ", 90);
  const lens = lensAsStl();
  await drop("lens.stl", lens);
  await says("lens.stl is on the bed");
  await showText(true);
  await useNamed("Process");
  await useNamed("Layer shape: Flat");
  await useNamed("Conformal");
  await examine("the choice of curved layers");
  await showText(false);
  await picture("curved-settings");
  await run("document.getElementById('app').focus()");
  await press("Enter", "Enter", 13);
  await says("The G-code is ready");
  await picture("curved-layers");
  await press("s", "KeyS", 83);
  const curved = await downloaded("lens.gcode");
  const model = join(folder, "lens.stl");
  writeFileSync(model, lens);
  const conformal = JSON.parse(readFileSync(settings));
  conformal.process.layer_shape = "conformal";
  const bent = join(folder, "conformal.json");
  writeFileSync(bent, JSON.stringify(conformal));
  execFileSync(cli, ["slice", model, "--settings", bent, "-o", expected]);
  check(curved.equals(readFileSync(expected)), "curved layers give the G-code of the command line");
  const rising = curved.toString().split("\n").filter((line) => /^G1 X\S+ .*Z\S+ E/.test(line));
  check(rising.length > 100, "the nozzle goes up and down while it prints curved layers");
  await showText(true);
  await useNamed("Process");
  // The shape of the layers, and then the lens.
  await useNamed("Undo");
  await until(() => run(`Boolean(${named("Layer shape: Flat")})`), "the layers are flat again");
  await useNamed("Undo");
  await showText(false);

  // Infill without gaps in one stroke, chosen in the page. The name is new, because plate.gcode exists already.
  await drop("stroke.stl", plate);
  await says("stroke.stl is on the bed");
  await showText(true);
  await useNamed("Process");
  await useNamed("Solid infill pattern: Lines");
  await useNamed("Continuous");
  await examine("the choice of continuous infill");
  await showText(false);
  await run("document.getElementById('app').focus()");
  await press("Enter", "Enter", 13);
  await says("The G-code is ready");
  await picture("continuous-infill");
  await press("s", "KeyS", 83);
  const stroke = await downloaded("stroke.gcode");
  const joined = JSON.parse(readFileSync(settings));
  joined.process.solid_infill_pattern = "continuous";
  const continuous = join(folder, "continuous.json");
  writeFileSync(continuous, JSON.stringify(joined));
  execFileSync(cli, ["slice", join(FIXTURES, "plate.stl"), "--settings", continuous, "-o", expected]);
  check(stroke.equals(readFileSync(expected)), "continuous infill gives the G-code of the command line");
  check(!stroke.equals(found), "continuous infill is not the same as lines");
  await showText(true);
  await useNamed("Process");
  // The pattern, and then the plate.
  await useNamed("Undo");
  await until(() => run(`Boolean(${named("Solid infill pattern: Lines")})`), "the infill has lines again");
  await useNamed("Undo");
  await showText(false);
  await drop("trio.3mf", readFileSync(join(FIXTURES, "trio.3mf")));
  await says("The 3 parts of trio.3mf are on the bed");

  // The other machines, with the same parts. Each one has its own pages.
  for (const [profile, choice, before, page, fact] of [
    ["laser", "Laser cutting", "Machine", "Sheet", "Length of the cuts"],
    ["mill", "Milling", "Machine", "Tools", "Removed material"],
  ]) {
    await pressNamed(before);
    await pressNamed(choice);
    await showText(true);
    await useNamed(page);
    await examine(`the page "${page}"`);
    await showText(false);
    await picture(`${profile}-settings`);
    await run("document.getElementById('app').focus()");
    await press("Enter", "Enter", 13);
    // It may be too quick to see that it calculates.
    await showText(true);
    await until(() => run(`document.getElementById("text").innerText.includes("${fact}")`), `the result for "${profile}"`);
    await examine(`the result for "${profile}"`);
    await showText(false);
    await picture(`${profile}-path`);
    await press("s", "KeyS", 83);
    const made = await downloaded("trio.gcode");
    const own = join(folder, `${profile}.json`);
    writeFileSync(own, JSON.stringify({ ...JSON.parse(readFileSync(settings)), profile }));
    execFileSync(cli, ["slice", join(FIXTURES, "trio.3mf"), "--settings", own, "-o", expected]);
    check(made.equals(readFileSync(expected)), `the G-code for the profile "${profile}" is that of the command line`);
  }
  // Undoing both choices leads back to the printer.
  await showText(true);
  await useNamed("Undo");
  await until(() => run(`Boolean(${named("Sheet")})`), "the laser is back");
  await useNamed("Undo");
  await until(() => run(`Boolean(${named("Filament")})`), "the printer is back");
  await showText(false);
  await run("document.getElementById('app').focus()");

  await press("z", "KeyZ", 90);
  await drop("ring.xyz", scan(20000));
  await says("Calculating the surface of the scan");
  await says("ring.xyz is on the bed");
  await picture("scan");
  await press("Enter", "Enter", 13);
  await says("Slicing…");
  await says("The G-code is ready");
  await press("s", "KeyS", 83);
  const scanned = await downloaded("ring.gcode");
  const points = join(folder, "ring.xyz");
  writeFileSync(points, scan(20000));
  execFileSync(cli, ["slice", points, "--settings", settings, "-o", expected]);
  check(scanned.equals(readFileSync(expected)), "a scan becomes the same G-code as with the command line");

  await press("z", "KeyZ", 90);
  const photos = Array.from({ length: 20 }, (_, i) => `${String(i).padStart(2, "0")}.jpg`);
  // The part depends on the order of the photos, and files that are dropped one after another may be
  // read in another order.
  for (const [i, name] of photos.entries()) {
    await drop(name, readFileSync(join(FIXTURES, "photos", name)));
    await says(`${i + 1} photos are ready`);
  }
  await picture("photos");
  await pressNamed("Make the part");
  await says("Calculating the surface");
  await says("is on the bed");
  await picture("photographed");
  await press("Enter", "Enter", 13);
  await says("Slicing…");
  await says("The G-code is ready");
  await press("s", "KeyS", 83);
  const photographed = await downloaded("Photographed object.gcode");
  execFileSync(cli, ["slice", ...photos.map((name) => join(FIXTURES, "photos", name)), "--settings", settings, "-o", expected]);
  check(photographed.equals(readFileSync(expected)), "photos become the same G-code as with the command line");

  await press("z", "KeyZ", 90);
  await drop("torus.stl", torus(300, 60));
  await says("torus.stl is on the bed");
  await press("Enter", "Enter", 13);
  await says("Slicing");
  await sleep(500);
  await press("Escape", "Escape", 27, 0);
  await says("Slicing was cancelled");
  check(true, "a job can be cancelled");
  // The first run has drawn the previous result again, which is not part of slicing.
  await settled();
  await run(`(() => {
    const pauses = window.pauses_seen = { last: performance.now(), longest: 0, counted: 0, frames: 0 };
    const look = () => {
      const now = performance.now();
      pauses.longest = Math.max(pauses.longest, now - pauses.last);
      pauses.last = now;
    };
    setInterval(look, 10);
    // The last message is the result, so what the page does with it is not counted.
    window.worker_spoke = () => {
      look();
      pauses.counted = pauses.longest;
    };
    const next = () => {
      pauses.frames += 1;
      requestAnimationFrame(next);
    };
    requestAnimationFrame(next);
  })()`);
  await press("Enter", "Enter", 13);
  await says("Slicing…");
  const start = Date.now();
  await says("The G-code is ready");
  const seconds = ((Date.now() - start) / 1000).toFixed(1);
  const { longest, counted, frames } = await run("window.pauses_seen");
  console.log(`   a ring of 36,000 triangles: ${seconds} s, ${frames} frames, the longest pause ${counted.toFixed(0)} ms, or ${longest.toFixed(0)} ms with the drawing of the result`);
  check(counted > 0 && counted < LONGEST_PAUSE, "the page answers while it slices");
  await picture("ring");

  await press("z", "KeyZ", 90);
  await drop("step.stl", readFileSync(join(FIXTURES, "step.stl")));
  await says("step.stl is on the bed");
  check(await run("toolManager.tools.size") === 0, "an assistant can do nothing without permission");
  await pressNamed("Assistant");
  await says("The assistant of your browser can use this page now");
  const use = (name, input = {}) => run(`toolManager.use("${name}", ${JSON.stringify(input)})`);
  const listed = await use("list_objects");
  const { object } = listed.result.objects.at(-1);
  const wrong = await use("remove_object", { object: 99 });
  check(wrong.problem.includes("there is no object 99"), "an assistant hears what is wrong");
  await use("adjust_settings", { changes: { process: { walls: 4 } } });
  await says("The assistant changed the document");
  const thick = { process: { layer_height_mm: 0.4 } };
  const alternatives = [{ name: "now" }, { name: "thick", settings: thick }];
  const compared = await use("compare_alternatives", { alternatives });
  const times = compared.result.alternatives.map(({ needs }) => needs.duration_s);
  check(object > 0 && times[1] < times[0], "an assistant compares alternatives in a worker");
  const steps = [
    { name: "plate", do: { add: { shape: { box: { size_mm: ["length", 20, 4] } } } } },
    { name: "hole", do: { remove: { shape: { cylinder: { radius_mm: 3, height_mm: 6 } }, at_mm: [0, 0, -1] } } },
  ];
  const made = await use("create_object", { name: "plate", recipe: { parameters: { length: 40 }, steps } });
  const part = made.result.object;
  // Round corners, a threaded hole and letters, all made in the browser.
  const finishes = [
    { name: "corners", do: { round: { radius_mm: 2, edges: { along: [0, 0, 1], kind: "outer" } } } },
    { name: "thread", do: { remove: {
      shape: { thread: { diameter_mm: 6, length_mm: 30 } }, at_mm: [12, 0, -5] } } },
    { name: "letters", do: { add: { shape: { extrusion: {
      outline: { text: { text: "Ñ8", height_mm: 5 } }, height_mm: 2 } }, at_mm: [-10, 0, 3] } } },
  ];
  const better = await use("edit_object", { object: part, steps: finishes.map((step) => ({ put: { step } })) });
  const [corners, thread, letters] = better.result.steps.slice(-3).map((step) => step.volume_change_mm3);
  const { defects } = better.result.measurements;
  check(corners < 0 && thread < 0 && letters > 0 && defects.length === 0, "it gets round corners, a thread and letters");
  await use("undo_change", {});
  const edited = await use("edit_object", { object: part, parameters: { length: 50 } });
  const { size_mm: size, volume_mm3: volume } = edited.result.measurements;
  check(size[0] === 50 && Math.abs(volume - 4000 + 36 * Math.PI) < 1, "an assistant makes a part and changes it");
  await sleep(300);
  await picture("made");
  await use("remove_object", { object: part });
  const sliced = await use("slice_objects");
  check(sliced.result.report.duration_s === times[0], "an assistant slices, and gets the same time");
  await picture("assistant");

  // A mill that turns the part: the angles also go from the workers to the page.
  const rotary = { profile: "mill", mill: {
    machine: { max_height_mm: 200 }, rotary: { axes: "ac" },
    cutter: { diameter_mm: 6, length_mm: 60, cutting_length_mm: 40 } } };
  const crossed = { steps: [
    { name: "block", do: { add: { shape: { box: { size_mm: [40, 30, 24] } } } } },
    { name: "hole", do: { remove: { shape: { cylinder: { radius_mm: 5, height_mm: 80 } },
      turn: [{ axis: [1, 0, 0], angle_rad: "pi / 2" }], at_mm: [0, 40, 12] } } } ] };
  await use("remove_object", { object });
  await use("adjust_settings", { changes: rotary });
  await use("create_object", { name: "crossed", recipe: crossed });
  await run("document.getElementById('app').focus()");
  await press("Enter", "Enter", 13);
  await says("The G-code is ready");
  await press("s", "KeyS", 83);
  const turned = (await downloaded("crossed.gcode")).toString();
  check(turned.includes("\nG0 A0 C0\n") && turned.includes("\nG0 A90 C180\n"), "a part is turned to mill its side");
  await showText(true);
  const advice = () => run(`document.getElementById("text").innerText`);
  await until(async () => (await advice()).includes("where the rotary axes meet, and not on the material"), "the advice for rotary axes");
  check(!(await advice()).includes("Z = 0 on top"), "the page says where the origin is if the part is turned");
  // The page has the same name as the button, which comes later. The path starts at the first side.
  await run(`[...document.querySelectorAll("#interface button")].filter((one) => one.textContent === "Path").at(-1).click()`);
  await sleep(200);
  await writeLayer("2");
  const angles = () => run(`document.getElementById("text").innerText.match(/A (-?[\\d.]+)° C (-?[\\d.]+)°/)?.slice(1).map(Number)`);
  // The side begins with the turn, which takes its time.
  await until(async () => (await angles())?.join() === "0,0", "the path shows the angles");
  // In the middle of the turn. Playing could miss it, because a frame takes long without a graphics card.
  await writeField("Time", "1.7");
  await until(async () => {
    const [a, c] = (await angles()) ?? [0, 0];
    return a > 0 && a < 90 && c > 0 && c < 180;
  }, "the axes are on their way");
  await run(`[...document.querySelectorAll("#interface button")].find((one) => one.textContent === "Play").click()`);
  await until(async () => (await angles())?.join() === "90,180", "the axes turn to the side");
  check(true, "the axes turn little by little");
  await examine("the path of a part that is turned");
  await showText(false);
  await picture("turned");
  // What the scene shows of three axes works here too.
  await showText(true);
  await run(`[...document.querySelectorAll("#interface button")].filter((one) => one.textContent === "Whole layers").at(-1).click()`);
  await run(`[...document.querySelectorAll("#interface input[type=checkbox]")]
    .find((one) => [...one.labels].some((label) => label.textContent.includes("Difference from the part"))).click()`);
  await until(async () => (await advice()).includes("Left over, out of reach from every side"), "colours compare a part that is turned");
  await showText(false);
  await sleep(4000);
  await picture("turned-difference");

  // The same machine goes around a part with an overhang while the table turns.
  await showText(false);
  const leaning = { profile: "mill", mill: {
    machine: { max_height_mm: 200 }, rotary: { axes: "ac" },
    cutter: { diameter_mm: 6, length_mm: 60, cutting_length_mm: 30 },
    finisher: { diameter_mm: 3, corner_radius_mm: 1.5, length_mm: 60, cutting_length_mm: 30 },
    process: { finish: "leaning", scallop_mm: 0.1 } } };
  const spool = { steps: [{ name: "body", do: { add: { shape: { revolution: { outline: { polygon: {
    points_mm: [[0, 0], [10, 0], [10, 4], [7, 7], [10, 10], [10, 12], [0, 12]] } } } } } } }] };
  const [old] = (await use("list_objects", {})).result.objects;
  await use("remove_object", { object: old.object ?? old.id });
  await use("adjust_settings", { changes: leaning });
  await use("create_object", { name: "spool", recipe: spool });
  await run("document.getElementById('app').focus()");
  const began = Date.now();
  await press("Enter", "Enter", 13);
  // This takes long, so the page shows how far it is all the time.
  await showText(true);
  const shown = [[0, began]];
  await until(async () => {
    // The report of the result also has a percentage, but nothing to cancel.
    const text = await run(`document.getElementById("text").innerText`);
    const percent = text.includes("Cancel") ? text.match(/(\d+) %/)?.[1] : undefined;
    if (percent !== undefined && Number(percent) !== shown.at(-1)[0]) shown.push([Number(percent), Date.now()]);
    return (await status()).includes("The G-code is ready");
  }, "the part for five axes is planned");
  const waits = [...shown.slice(1).map(([, time]) => time), Date.now()].map((time, index) => time - shown[index][1]);
  console.log(`   progress: ${shown.map(([share, time]) => `${share} % ${((time - began) / 1000).toFixed(1)} s`).join(", ")}`);
  check(shown.length > 10 && shown.every(([share], index) => index === 0 || share > shown[index - 1][0])
    && Math.max(...waits) < (Date.now() - began) / 3, "the progress of milling goes on");
  await showText(false);
  const followed = Date.now();
  // Only the work of the page counts: without a graphics card, Chrome needs seconds to draw the result.
  await run(`(() => {
    const draw = window.requestAnimationFrame;
    window.longest_work = 0;
    window.requestAnimationFrame = (call) => draw.call(window, (time) => {
      const start = performance.now();
      call(time);
      window.longest_work = Math.max(window.longest_work, performance.now() - start);
    });
  })()`);
  console.log(`   five axes: ${((Date.now() - began) / 1000).toFixed(1)} s`);
  await press("s", "KeyS", 83);
  const leaned = (await downloaded("spool.gcode")).toString();
  check(/\nG93 [^]*\nG1 X\S+ Y\S+ (Z\S+ )?(A\S+ )?C\S+ F[^]*\nG94 /.test(leaned), "all five axes move together");
  await run(`[...document.querySelectorAll("#interface button")].filter((one) => one.textContent === "Path").at(-1)?.click()`);
  await sleep(300);
  await showText(true);
  await examine("the path of a tool that leans");
  // The last side is what is cut while the axes turn. The scene follows the material without holding up the page.
  const [leaningSide] = (await run(`document.getElementById("text").innerText`)).match(/(?<=of )\d+(?!\S)/) ?? ["4"];
  await writeLayer(leaningSide);
  await writeField("Time", "120");
  await showText(false);
  await settled();
  const work = await run("window.longest_work");
  console.log(`   the material of five axes: there after ${((Date.now() - followed) / 1000).toFixed(1)} s, the longest work for a frame ${work.toFixed(0)} ms`);
  check(work < 250, "the page answers while the scene follows the material");
  await picture("leaning");
  for (let i = 0; i < 3; i += 1) await use("undo_change", {});
  for (let i = 0; i < 3; i += 1) await use("undo_change", {});

  await send("Fetch.enable", { patterns: [{ urlPattern: "https://api.anthropic.com/*" }] });
  const recipe = { parameters: { width: 30 }, steps: [
    { name: "block", do: { add: { shape: { box: { size_mm: ["width", 20, 10] } } } } }] };
  claude.answers.push(
    { type: "tool_use", id: "toolu_1", name: "create_object", input: { name: "Block", recipe } },
    { type: "tool_use", id: "toolu_2", name: "draw_objects", input: {} },
    { type: "text", text: "The block is 30 mm wide." });
  await pressNamed("Chat");
  await picture("chat-key");
  await showText(true);
  await examine("the access to the chat");
  await writeNamed("API key", "sk-test");
  await useNamed("Connect");
  await writeNamed("Message to Claude", "Make a block");
  await examine("the chat");
  await useNamed("Send");
  await showText(false);
  await until(() => claude.requests.length === 3, "Claude is asked three times");
  await sleep(500);
  await picture("chat");
  const [asked, , last] = claude.requests;
  const header = (name) => Object.entries(asked.headers).find(([key]) => key.toLowerCase() === name)?.[1];
  check(JSON.stringify(asked.body.messages).includes("Make a block"), "the chat sends the message to Claude");
  check(header("authorization") === "Bearer sk-test" && !JSON.stringify(asked.body).includes("sk-test"),
    "the key is only in the header");
  const [created, drawn] = [2, 4].map((index) => last.body.messages[index].content[0]);
  check(!created.is_error && JSON.parse(created.content[0].text).measurements.size_mm[0] === 30,
    "Claude makes a part in the chat");
  check(drawn.content[0].source.media_type === "image/png", "Claude sees a picture of it");
  check((await run(`localStorage.getItem("slicerin.claude.key")`)) === "sk-test", "the key is kept in this browser");

  await showText(true);
  await useNamed("Language: English");
  await useNamed("Español");
  await until(() => run(`document.documentElement.lang === "es"`), "the page speaks Spanish");
  await examine("the page in Spanish");
  await picture("text-spanish");
  await showText(false);
  await picture("spanish");

  // A phone has other controls, and a camera.
  await send("Emulation.setDeviceMetricsOverride", { width: 390, height: 660, deviceScaleFactor: 1, mobile: true });
  await send("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  await showText(true);
  await useNamed("Modelo");
  await until(() => run(`Boolean(${named("Menú")})`), "a phone has a menu");
  await examine("the page on a phone");
  await showText(false);
  // The first swipe already scrolls the page, also from a number, which it does not change.
  await pressNamed("Proceso");
  await settled();
  const shot = async () => (await send("Page.captureScreenshot", { format: "png" })).data;
  const swipe = async (x) => {
    const touch = (type, touchPoints) => send("Input.dispatchTouchEvent", { type, touchPoints });
    await touch("touchStart", [{ x, y: 450 }]);
    for (let y = 430; y >= 250; y -= 20) {
      await touch("touchMove", [{ x, y }]);
      await sleep(30);
    }
    await touch("touchEnd", []);
    await settled();
  };
  const values = () => run(`JSON.stringify([...document.querySelectorAll("#interface input")].map((one) => one.value))`);
  const [top, before] = [await shot(), await values()];
  await swipe(100);
  const middle = await shot();
  check(middle !== top, "the first swipe scrolls the page of a phone");
  await swipe(320);
  check(await shot() !== middle && await values() === before, "a swipe over a number scrolls and changes nothing");
  // The keyboard of a phone is open as long as the hidden field has the focus. It makes the page smaller.
  await run(`window.keyboard = []; for (const type of ["focus", "blur"])
    document.getElementById("typed").addEventListener(type, () => window.keyboard.push(type))`);
  const isTyping = () => run(`document.activeElement.id === "typed"`);
  for (let y = 200; y <= 560 && !await isTyping(); y += 24) {
    await send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: 330, y }] });
    await sleep(60);
    await send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    await sleep(300);
  }
  check(await isTyping(), "a finger on a number opens the keyboard of a phone");
  await run(`window.keyboard.length = 0`);
  for (const height of [560, 470, 400, 360]) {
    await send("Emulation.setDeviceMetricsOverride", { width: 390, height, deviceScaleFactor: 1, mobile: true });
    await sleep(120);
  }
  await settled();
  check(await isTyping() && await run(`window.keyboard.length === 0`), "the keyboard stays open while the page gets smaller");
  await picture("keyboard");
  await send("Emulation.setDeviceMetricsOverride", { width: 390, height: 660, deviceScaleFactor: 1, mobile: true });
  await settled();
  await drop("00.jpg", readFileSync(join(FIXTURES, "photos", "00.jpg")));
  await says("1 fotos listas");
  await showText(true);
  await until(() => run(`Boolean(${named("Usar la cámara")} && ${named("Elegir fotos de la galería")})`),
    "a phone takes photos and chooses them");
  await until(() => run(`document.body.innerText.includes("Encaja con las demás")`), "a photo is judged at once");
  await examine("the photos on a phone");
  await picture("phone");
  // The dialog of the system cannot be seen from here, so the page gets another one.
  await run(`navigator.canShare = () => true;
    navigator.share = async ({ files }) => { window.shared = files.map((file) => [file.name, file.type, file.size].join()); }`);
  await run(`${named("Guardar o compartir las fotos")}.click()`);
  const bytes = readFileSync(join(FIXTURES, "photos", "00.jpg")).length;
  await until(() => run(`window.shared?.join() === "00.jpg,image/jpeg,${bytes}"`), "a phone shares its photos");
  // The camera goes around the object, and the page takes the photos by itself.
  await run(`${named("Usar la cámara")}.click()`);
  await until(async () => parseInt(await status()) >= 5, "the camera takes photos by itself");
  await examine("the camera on a phone");
  await picture("camera");
  await run(`${named("Cerrar la cámara")}.click()`);
  await until(() => run(`!document.querySelector("video")`), "the camera is off again");
  await showText(false);
  check(problems.length === 0, `axe finds no problem of accessibility in ${examined} pages\n${problems.join("\n")}`);
  check(issues.size === 0, `Chrome finds no issues in the page ${[...issues].join("\n")}`);
  check(errors.length === 0, `there are no errors in the console ${errors.join("\n")}`);
}

// What the camera of Chrome shows: some photos around an object, each one for a while.
const film = join(folder, "film.mjpeg");
writeFileSync(film, Buffer.concat([0, 1, 2, 3, 4, 5].flatMap((i) =>
  Array(75).fill(readFileSync(join(FIXTURES, "photos", `0${i}.jpg`))))));

const profile = join(folder, "profile");
const chrome = spawn(CHROME, ["--headless=new", "--remote-debugging-port=0", "--no-first-run",
  `--user-data-dir=${profile}`, "--window-size=1440,900", "--enable-unsafe-swiftshader",
  "--use-fake-ui-for-media-stream", "--use-fake-device-for-media-stream", `--use-file-for-fake-video-capture=${film}`,
  ...(process.env.CI ? ["--no-sandbox"] : []), "about:blank"], { stdio: "ignore" });
const ended = new Promise((done) => chrome.once("exit", done));
let server;
try {
  server = await serve();
  await main(await connect(profile), server);
  console.log("The web app works.");
} catch (error) {
  console.error(`FAILED: ${error.message}`);
  process.exitCode = 1;
} finally {
  chrome.kill();
  await ended;
  server?.close();
  // Only what this script wrote.
  rmSync(folder, { recursive: true, force: true, maxRetries: 5 });
}
process.exit();
