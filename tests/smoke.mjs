// Starts the built browser and checks extensions and Shields in a real page.
// Usage: node tests/smoke.mjs <path to oxbow> [screenshot folder]
import { spawn } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const exe = resolve(process.argv[2]);
const shots = process.argv[3];
const here = import.meta.dirname;
const seen = [];

const server = createServer((req, res) => {
  seen.push({ url: req.url, gpc: req.headers["sec-gpc"] });
  res.setHeader("content-type", "text/html");
  res.end("<!doctype html><title>Smoke</title><h1>Smoke test</h1>");
});
await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
const page = `http://127.0.0.1:${server.address().port}/`;

const profile = mkdtempSync(join(tmpdir(), "oxbow-"));
// A refused extension opens an error box that halts the browser on Windows and
// macOS, so the V2 one is only for Oxbow's own engine.
const ownEngine = Boolean(process.env.OXBOW_TEST_ENGINE);
const extensions = ["extension", ...(ownEngine ? ["extension-v2"] : [])].map((d) => join(here, d));
const browser = spawn(
  exe,
  [
    ...(process.getuid?.() === 0 ? ["--no-sandbox"] : []),
    "--no-proxy-server",
    // Keeps macOS from asking for the keychain password.
    "--use-mock-keychain",
    "--enable-logging",
    `--log-file=${join(profile, "browser.log")}`,
    "--remote-debugging-port=9333",
    "--host-resolver-rules=MAP cdn.taboola.com 127.0.0.1",
    `--load-extension=${extensions}`,
    `--url=${page}?id=7&fbclid=abc`,
  ],
  {
    cwd: dirname(exe),
    env: { ...process.env, OXBOW_PROFILE: profile },
    stdio: ["ignore", "ignore", "pipe"],
  },
);

let output = "";
browser.stderr.on("data", (chunk) => (output += chunk));
let ended = "still running";
browser.on("exit", (code, signal) => (ended = `exited: ${code ?? signal}`));
browser.on("error", (e) => (ended = e.message));

async function until(what, get, ms = 20000) {
  for (const end = Date.now() + ms; Date.now() < end; await sleep(200)) {
    const value = await Promise.resolve().then(get).catch(() => {});
    if (value) return value;
  }
  throw new Error(`timed out waiting for ${what}`);
}

const targets = async () => (await fetch("http://127.0.0.1:9333/json")).json();

async function attach(target) {
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((ok, no) => ((ws.onopen = ok), (ws.onerror = no)));
  let id = 0;
  const send = (method, params = {}) =>
    new Promise((ok) => {
      const mine = ++id;
      const on = ({ data }) => {
        const msg = JSON.parse(data);
        if (msg.id !== mine) return;
        ws.removeEventListener("message", on);
        ok(msg.result);
      };
      ws.addEventListener("message", on);
      ws.send(JSON.stringify({ id: mine, method, params }));
    });
  const evaluate = async (expression) =>
    (await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true }))
      .result.value;
  const shot = async (name) => {
    if (!shots) return;
    const { data } = await send("Page.captureScreenshot");
    writeFileSync(join(shots, `${name}.png`), Buffer.from(data, "base64"));
  };
  return { send, evaluate, shot };
}

const results = [];
const check = (name, ok, detail = "") => results.push({ name, ok: Boolean(ok), detail });

try {
  const target = await until("the page", async () =>
    (await targets()).find((t) => t.type === "page" && t.url.startsWith(page)),
  );
  const tab = await attach(target);
  const data = (key) => tab.evaluate(`document.documentElement.dataset.${key}`);

  await until("the page request", () => seen.some((r) => r.url.startsWith("/?id=7")));
  check("tracking parameter removed", seen.some((r) => r.url === "/?id=7"));
  check("tracking parameter never sent", !seen.some((r) => r.url.includes("fbclid")));
  check("Global Privacy Control sent", seen.find((r) => r.url === "/?id=7")?.gpc === "1");

  const v3 = await until("V3 extension", () => data("extension")).catch((e) => e.message);
  check("Manifest V3 extension works", v3 === "ok", v3);
  const v2 =
    ownEngine &&
    (await until("V2 extension", () => data("extensionV2"), 5000).catch((e) => e.message));
  if (v2) check("Manifest V2 extension works", v2 === "ok", v2);

  // Not a name on Chromium's HTTPS-only list, which would never reach this server.
  // The tracker's name points at this server, so only Shields can stop the request.
  const blocked = await tab.evaluate(
    `new Promise((r) => {
      const s = document.createElement("script");
      s.src = "http://cdn.taboola.com:${server.address().port}/tracker.js";
      s.onload = () => r("loaded");
      s.onerror = () => r("error");
      document.head.append(s);
    })`,
  );
  check("tracker blocked", blocked === "error" && !seen.some((r) => r.url === "/tracker.js"), blocked);
  await tab.shot("page");

  const reach = await tab.evaluate(
    `fetch("https://shields.oxbow.internal/disable?url=x",{method:"POST",mode:"no-cors"}).then(()=>"reached",()=>"refused")`,
  );
  check("websites can't control Shields", reach === "refused", reach);

  const ui = "chrome-extension://odecjekdllhfpeciklnjefnjfolbifem";
  const visit = async (url, name) => {
    const made = await (await fetch(`http://127.0.0.1:9333/json/new?${url}`, { method: "PUT" })).json();
    const view = await attach(made);
    const read = () => view.evaluate(`document.getElementById("total")?.textContent`);
    // The page shows 0 until Shields has answered.
    const total = await until(name, async () => Number(await read()) >= 1 && read(), 5000).catch(read);
    await view.shot(name);
    return { view, total };
  };
  if (ownEngine) {
    // The engine draws the button and its panel, which this test can't press.
    // It asks and changes Shields the way the new tab page can.
    const all = await targets();
    check("Shields isn't an extension", !all.some((t) => t.url === `${ui}/badge.js`));
    const { view } = await visit(`${ui}/newtab.html`, "newtab-own");
    const ask = (call) =>
      view.evaluate(`import("./shields.js").then((m) => m.${call}).then((s) => s.blocked)`);
    const site = JSON.stringify(await tab.evaluate("location.href"));
    const count = await ask(`state(${site})`);
    check("Shields counts this page", count === 1, count);
    await ask(`setEnabled(${site}, false)`);
  } else {
    const worker = await attach((await targets()).find((t) => t.url === `${ui}/badge.js`));
    await worker.evaluate("chrome.action.openPopup()");
    const popup = await attach(
      await until("the Shields popup", async () =>
        (await targets()).find((t) => t.url === `${ui}/panel.html`),
      ),
    );
    const blockedHere = () => popup.evaluate(`document.getElementById("blocked").textContent`);
    await until("the popup's count", async () => (await blockedHere()) === "1", 5000).catch(() => {});
    check("Shields popup counts this page", (await blockedHere()) === "1");
    await popup.shot("popup");
    await sleep(1500);
    await popup.evaluate(`document.getElementById("on").click()`);
  }
  await until("the tracker with Shields off", async () => {
    await tab.evaluate(
      `document.head.append(Object.assign(document.createElement("script"),{src:"http://cdn.taboola.com:${server.address().port}/off.js"}))`,
    );
    return seen.some((r) => r.url === "/off.js");
  }, 8000).catch(() => {});
  check("switching Shields off lets the page load it", seen.some((r) => r.url === "/off.js"));

  // Chromium's own texts, as rewritten by crates/rename.
  const made = await (
    await fetch("http://127.0.0.1:9333/json/new?chrome://settings/help", { method: "PUT" })
  ).json();
  const about = await attach(made);
  const title = () => about.evaluate("document.title");
  await until("the about page", async () => (await title()).includes("Oxbow"), 8000).catch(() => {});
  check("Chromium's pages say Oxbow", (await title()).includes("Oxbow"), await title());

  const newtab = await visit("chrome://newtab/", "newtab");
  check("new tab page shows the blocked total", Number(newtab.total) >= 1, newtab.total);
  if (!ownEngine) {
    const panel = await visit(`${ui}/panel.html`, "panel");
    check("Shields panel shows the blocked total", Number(panel.total) >= 1, panel.total);
  }
} catch (e) {
  check("run finished", false, e.message);
  console.log(`browser ${ended}`);
  console.log(await targets().catch((err) => `no answer from the browser: ${err.cause ?? err}`));
  const log = await readFile(join(profile, "browser.log"), "utf8").catch(() => "");
  console.log((output + log).split("\n").slice(-60).join("\n"));
} finally {
  browser.kill();
  server.close();
}

if (process.env.DEBUG) console.log(seen);
for (const r of results) console.log(`${r.ok ? "ok  " : "FAIL"} ${r.name}${r.ok ? "" : `: ${r.detail}`}`);
process.exit(results.every((r) => r.ok) ? 0 : 1);
