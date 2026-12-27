// Builds the extension for Claude Desktop: one file with the server and the page of the view in 3D.
//
//   node extension/build.mjs                       builds everything for this computer
//   node extension/build.mjs page                  only the page, target/extension/viewer.html
//   node extension/build.mjs pack darwin=FILE win32=FILE    packs servers that are already built, with the page
//
// It needs `wasm-bindgen` of the version in Cargo.toml on the PATH, and the network for `npx`.
import { execFileSync, spawn } from "node:child_process";
import { chmodSync, copyFileSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";

const PACKER = "@anthropic-ai/mcpb@2.1.2";
const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const out = join(root, "target/extension");
const page = join(out, "viewer.html");
const run = (program, ...args) =>
  execFileSync(program, args, { cwd: root, stdio: "inherit", shell: process.platform === "win32" });
const size = (file) => `${(statSync(file).size / 1e6).toFixed(1)} MB`;

const buildPage = () => {
  const target = "wasm32-unknown-unknown";
  run("cargo", "build", "--locked", "--profile", "viewer", "-p", "slicerin-app", "--bin", "slicerin-viewer", "--target", target);
  const bound = join(out, "page");
  // Not a module, because the page has no address from which it could load one.
  run("wasm-bindgen", "--target", "no-modules", "--no-typescript", "--out-dir", bound,
    join(root, "target", target, "viewer/slicerin-viewer.wasm"));
  // The glue looks for its own address, and in the frame of a client there is none.
  const [before, after, more] = readFileSync(join(bound, "slicerin-viewer.js"), "utf8").split("document.currentScript !== null");
  if (after === undefined || more !== undefined) throw new Error("the glue of wasm-bindgen has changed");
  const glue = `${before}document.currentScript?.src${after}`;
  if (/<\/script/i.test(glue)) throw new Error("the glue would end its script");
  const program = gzipSync(readFileSync(join(bound, "slicerin-viewer_bg.wasm")), { level: 9 }).toString("base64");
  let html = readFileSync(join(root, "crates/app/web/viewer.html"), "utf8");
  for (const [place, content] of [
    [`<script id="glue"></script>`, `<script id="glue">${glue}</script>`],
    [`<script id="program" type="text/plain"></script>`, `<script id="program" type="text/plain">${program}</script>`],
  ]) {
    if (html.split(place).length !== 2) throw new Error(`viewer.html must have one ${place}`);
    html = html.replace(place, () => content);
  }
  writeFileSync(page, html);
  console.log(`${page}: ${size(page)}`);
};

/** The names and summaries of the tools, for the installer. The server of this computer tells them. */
const toolsOf = async (server) => {
  const capabilities = { extensions: { "io.modelcontextprotocol/ui": { mimeTypes: ["text/html;profile=mcp-app"] } } };
  const messages = [
    { id: 1, method: "initialize", params: { protocolVersion: "2025-11-25", capabilities, clientInfo: { name: "build", version: "1" } } },
    { id: 2, method: "tools/list", params: {} },
  ];
  const child = spawn(server, ["--folder", out, "--viewer", page], { stdio: ["pipe", "pipe", "inherit"] });
  const failed = new Promise((_, reject) => { child.on("error", reject); });
  const told = (async () => {
    // The input stays open, because the server does not answer a client that is gone.
    for (const message of messages) child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
    for await (const line of createInterface({ input: child.stdout })) {
      const { id, result } = JSON.parse(line);
      if (id === 2 && result) return result.tools;
    }
    throw new Error("the server does not tell its tools");
  })();
  const tools = await Promise.race([told, failed]);
  child.stdin.end();
  const visible = tools.filter((tool) => tool._meta?.ui?.visibility?.includes("model") ?? true);
  return visible.map(({ name, description }) => ({ name, description }));
};

const pack = async (servers) => {
  const folder = join(out, "content");
  rmSync(folder, { recursive: true, force: true });
  mkdirSync(join(folder, "server"), { recursive: true });
  for (const [platform, file] of servers) {
    // The client adds the end of the name in Windows.
    const target = join(folder, "server", platform === "win32" ? "slicerin-mcp.exe" : "slicerin-mcp");
    copyFileSync(file, target);
    chmodSync(target, 0o755);
  }
  copyFileSync(page, join(folder, "viewer.html"));
  copyFileSync(join(root, "crates/app/assets/icons/icon-512.png"), join(folder, "icon.png"));
  for (const name of ["LICENSE", "NOTICE"]) copyFileSync(join(root, name), join(folder, name));
  const manifest = JSON.parse(readFileSync(join(root, "extension/manifest.json"), "utf8"));
  manifest.version = /\[workspace\.package\]\s*version = "([^"]+)"/.exec(readFileSync(join(root, "Cargo.toml"), "utf8"))[1];
  manifest.compatibility.platforms = servers.map(([platform]) => platform);
  const own = servers.find(([platform]) => platform === process.platform);
  if (own) manifest.tools = await toolsOf(own[1]);
  writeFileSync(join(folder, "manifest.json"), JSON.stringify(manifest, null, 2));
  const file = join(out, "slicerin.mcpb");
  run("npx", "--yes", PACKER, "validate", join(folder, "manifest.json"));
  run("npx", "--yes", PACKER, "pack", folder, file);
  console.log(`${file}: ${size(file)}`);
};

mkdirSync(out, { recursive: true });
const [what = "all", ...servers] = process.argv.slice(2);
if (what === "page") buildPage();
else if (what === "pack") await pack(servers.map((one) => one.split("=")));
else if (what === "all") {
  buildPage();
  run("cargo", "build", "--locked", "--release", "-p", "slicerin-mcp");
  const end = process.platform === "win32" ? ".exe" : "";
  await pack([[process.platform, join(root, `target/release/slicerin-mcp${end}`)]]);
} else throw new Error(`there is nothing called ${what} to build`);
