#!/usr/bin/env node
/**
 * Aside browser harness for the Meetily Pro rebuild.
 *
 * Serves the app's real web UI over loopback and forwards every IPC message to
 * the real Rust backend over its --ipc-stdio channel, so the UI can be driven
 * and verified in the Aside browser (never Chrome) against the real engine.
 *
 *   node qa/aside_browser_harness.mjs
 *   -> READY http://127.0.0.1:<port>
 */
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { spawn } from "node:child_process";
import os from "node:os";

const REPO_DIR = path.dirname(path.dirname(new URL(import.meta.url).pathname));
const APP_DIR = process.env.APP_DIR ?? path.join(REPO_DIR, "app");
const HTML = path.join(APP_DIR, "web/index.html");
const DATA_DIR =
  process.env.DATA_DIR ?? fs.mkdtempSync(path.join(os.tmpdir(), "openmeeting-harness-"));
const PORT = Number(process.env.PORT ?? 0);

let BUNDLE = "";
for (const candidate of ["OpenMeeting.app", "Meetily Pro Rebuild.app"]) {
  const p = path.join(APP_DIR, "dist", candidate);
  if (fs.existsSync(p)) {
    BUNDLE = p;
    break;
  }
}
if (!BUNDLE) {
  console.error(`no packaged app found under ${path.join(APP_DIR, "dist")}`);
  process.exit(1);
}
const BIN = ["OpenMeeting", "MeetilyProRebuild"]
  .map((n) => path.join(BUNDLE, "Contents/MacOS", n))
  .find((p) => fs.existsSync(p));

if (!fs.existsSync(BIN)) {
  console.error(`missing packaged binary: ${BIN}`);
  process.exit(1);
}

const child = spawn(BIN, ["--ipc-stdio"], {
  env: { ...process.env, MEETNOTE_DATA_DIR: DATA_DIR },
  stdio: ["pipe", "pipe", "pipe"],
});
child.stderr.on("data", (d) => process.stderr.write(`[backend] ${d}`));

const pending = new Map();
let buffer = "";
child.stdout.on("data", (chunk) => {
  buffer += chunk.toString();
  let idx;
  while ((idx = buffer.indexOf("\n")) >= 0) {
    const line = buffer.slice(0, idx).trim();
    buffer = buffer.slice(idx + 1);
    if (!line.startsWith("{")) continue;
    try {
      const resp = JSON.parse(line);
      const resolver = pending.get(resp.id);
      if (resolver) {
        pending.delete(resp.id);
        resolver(resp);
      }
    } catch {
      /* ignore partial lines */
    }
  }
});

function sendCommand(msg) {
  return new Promise((resolve, reject) => {
    const id = msg.id ?? Math.floor(Math.random() * 1e9);
    pending.set(id, resolve);
    child.stdin.write(JSON.stringify({ ...msg, id }) + "\n");
    setTimeout(() => {
      if (pending.has(id)) {
        pending.delete(id);
        reject(new Error(`IPC timeout for ${msg.cmd}`));
      }
    }, 120000);
  });
}

const BRIDGE = `<script>
(function () {
  window.ipc = {
    postMessage: function (raw) {
      fetch("/ipc", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: raw,
      })
        .then(function (r) { return r.text(); })
        .then(function (t) {
          try { window.__meetnoteReceive(JSON.parse(t)); }
          catch (e) { console.error("bad ipc response", e, t); }
        })
        .catch(function (e) { console.error("ipc failed", e); });
    },
  };
})();
</script>`;

function injectedHtml() {
  const html = fs.readFileSync(HTML, "utf8");
  if (html.includes("<head>")) {
    return html.replace("<head>", "<head>\n" + BRIDGE);
  }
  return BRIDGE + html;
}

const server = http.createServer((req, res) => {
  if (req.method === "GET" && (req.url === "/" || req.url.startsWith("/index.html"))) {
    res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    res.end(injectedHtml());
    return;
  }
  if (req.method === "POST" && req.url === "/ipc") {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", async () => {
      try {
        const resp = await sendCommand(JSON.parse(body));
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify(resp));
      } catch (err) {
        res.writeHead(500, { "content-type": "application/json" });
        res.end(JSON.stringify({ id: 0, ok: false, error: String(err) }));
      }
    });
    return;
  }
  res.writeHead(404);
  res.end("not found");
});

server.listen(PORT, "127.0.0.1", () => {
  const { port } = server.address();
  console.log(`READY http://127.0.0.1:${port}`);
  console.log(`DATA_DIR ${DATA_DIR}`);
});
