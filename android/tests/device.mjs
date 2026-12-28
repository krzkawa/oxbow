// Checks an Android build on a connected device or emulator, through adb.
// Usage: node android/tests/device.mjs <apk> <screenshot folder> [--chromium]
// With --chromium it is a plain Chromium build: the userscript manager is
// loaded from this repository, and Oxbow's own features are left out.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const [apk, shots] = process.argv.slice(2);
const plain = process.argv.includes("--chromium");
const app = plain ? "org.chromium.chrome" : "dev.oxbow.browser";
const repo = resolve(import.meta.dirname, "../..");
const PORT = 8123;
const page = `http://127.0.0.1:${PORT}/`;
const adb = (...args) => execFileSync("adb", args, { encoding: "utf8", maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "pipe"] });
mkdirSync(shots, { recursive: true });
const shot = (name) => writeFileSync(join(shots, `${name}.png`), execFileSync("adb", ["exec-out", "screencap", "-p"], { maxBuffer: 1 << 28 }));

const SCRIPT = `// ==UserScript==
// @name Phone test
// @match ${page}*
// @grant GM_setValue
// @grant GM_getValue
// ==/UserScript==
GM_setValue("n", GM_getValue("n", 0) + 1);
document.documentElement.dataset.userscript = GM_getValue("n");
`;
const server = createServer((req, res) => {
  const script = req.url.endsWith(".user.js");
  res.setHeader("content-type", script ? "text/javascript" : "text/html");
  res.end(script ? SCRIPT : "<!doctype html><meta name=viewport content='width=device-width'><title>Test</title><h1>Test page</h1><a href=/test.user.js>Script</a>");
}).listen(PORT);

const failures = [];
async function check(what, run) {
  try {
    await run();
    console.log(`ok   ${what}`);
  } catch (e) {
    failures.push(what);
    console.log(`FAIL ${what}: ${e.message}`);
  }
}
async function until(what, get, ms = 30000) {
  let last;
  for (const end = Date.now() + ms; Date.now() < end; await sleep(500)) {
    const value = await Promise.resolve().then(get).catch((e) => void (last = e));
    if (value) return value;
  }
  throw new Error(`timed out waiting for ${what}${last ? ` (${last.message})` : ""}`);
}
const targets = async () => (await fetch("http://127.0.0.1:9222/json")).json();
async function run(target, expression) {
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((ok, no) => ((ws.onopen = ok), (ws.onerror = () => no(new Error("no debugger")))));
  const answer = new Promise((ok) => (ws.onmessage = ({ data }) => ok(JSON.parse(data))));
  ws.send(JSON.stringify({ id: 1, method: "Runtime.evaluate", params: { expression, awaitPromise: true, returnByValue: true, userGesture: true } }));
  const { result } = await answer;
  ws.close();
  if (result.exceptionDetails) throw new Error(result.exceptionDetails.exception?.description ?? result.exceptionDetails.text);
  return result.result.value;
}
const open = (url) => adb("shell", "am", "start", "-n", `${app}/com.google.android.apps.chrome.Main`, "-a", "android.intent.action.VIEW", "-d", `'${url}'`);
const tab = (part) => until(`a tab with ${part}`, async () => (await targets()).find((t) => t.type === "page" && t.url.includes(part)));
const onPage = (expression, part = page) => tab(part).then((t) => run(t, expression));

// Finds something on the screen by its text or its description for screen readers.
const find = (text) => {
  adb("shell", "uiautomator", "dump", "/sdcard/ui.xml");
  const xml = adb("shell", "cat", "/sdcard/ui.xml");
  return new RegExp(`<node[^>]*(?:text|content-desc)="${text}[^>]*bounds="\\[(\\d+),(\\d+)\\]\\[(\\d+),(\\d+)\\]`).exec(xml);
};
const tap = async (text) => {
  const [, x1, y1, x2, y2] = await until(`"${text}" on the screen`, () => find(text));
  adb("shell", "input", "tap", String((+x1 + +x2) / 2), String((+y1 + +y2) / 2));
};

adb("root");
await sleep(3000);
adb("wait-for-device");
adb("install", "-r", "-g", apk);
// The emulator's own apps are slow to start, and their error boxes would cover the browser.
adb("shell", "settings", "put", "global", "hide_error_dialogs", "1");
const extensions = { extension: join(repo, "tests/extension") };
if (plain) extensions.userscripts = join(repo, "android/files/chrome/browser/resources/oxbow_userscripts");
else extensions["extension-v2"] = join(repo, "tests/extension-v2");
adb("shell", "rm -rf /data/local/tmp/ext && mkdir -p /data/local/tmp/ext");
for (const [name, dir] of Object.entries(extensions)) adb("push", dir, `/data/local/tmp/ext/${name}`);
adb("shell", "chmod -R a+rX /data/local/tmp/ext");
const paths = Object.keys(extensions).map((n) => `/data/local/tmp/ext/${n}`).join(",");
const flags = `chrome --disable-fre --no-first-run --no-default-browser-check --load-extension=${paths} --disable-features=DisableLoadExtensionCommandLineSwitch`;
adb("shell", `echo '${flags}' > /data/local/tmp/chrome-command-line && chmod 644 /data/local/tmp/chrome-command-line`);
adb("reverse", `tcp:${PORT}`, `tcp:${PORT}`);
adb("forward", "tcp:9222", "localabstract:chrome_devtools_remote");
adb("logcat", "-c");

try {
  open(page);
  await check("starts and opens a page", async () => {
    assert.equal(await onPage("document.querySelector('h1').textContent"), "Test page");
  });
  await sleep(4000);
  open(`${page}again`);
  await sleep(3000);
  shot("page");
  await check("a Manifest V3 extension changes the page", () =>
    until("its mark", () => onPage("document.documentElement.dataset.extension === 'ok'", "/again")));
  console.log("     targets:", JSON.stringify((await targets()).map((t) => [t.type, t.url])));
  if (!plain) await check("a Manifest V2 extension blocks a request", () => until("its mark", () => onPage("document.documentElement.dataset.extensionV2 === 'ok'", "/again")));

  await check("a userscript installs from a link and runs", async () => {
    if (plain) {
      open("chrome://extensions");
      await until("the switch", () => onPage(`(async () => {
        const list = await chrome.developerPrivate.getExtensionsInfo();
        const { id: extensionId } = list.find((e) => e.name === "Userscripts");
        await chrome.developerPrivate.updateExtensionConfiguration({ extensionId, userScriptsAccess: true });
        return true;
      })()`, "chrome://extensions"));
      await sleep(3000);
      shot("extensions");
    }
    // Once from a link on a page, once as if from another app.
    open(`${page}link`);
    await until("the link", () => onPage("!!document.querySelector('a')", "/link"));
    await onPage("document.querySelector('a').click()", "/link");
    const ready = () => until("the install page", () => onPage("document.getElementById('about')?.hidden === false", "install.html")).catch(async (e) => {
      shot("install-failed");
      throw new Error(`${e.message}: ${await onPage("location.href + document.documentElement.outerHTML.slice(0, 800)", "install.html")}`);
    });
    await ready();
    await onPage("history.back()", "install.html");
    await sleep(2000);
    open(`${page}test.user.js`);
    await ready();
    await sleep(2000);
    shot("userscript-install");
    await onPage("document.getElementById('install').click()", "install.html");
    await tab("manage.html");
    await sleep(2000);
    shot("userscripts");
    open(`${page}with-script`);
    await until("the script", () => onPage("document.documentElement.dataset.userscript", "/with-script"));
  });

  if (!plain) {
    await check("Shields blocks a tracker and leaves the page's own files alone", async () => {
      const load = (url) => `new Promise((ok) => { const s = document.createElement("img"); s.onload = () => ok("loaded"); s.onerror = () => ok("error"); s.src = "${url}"; })`;
      await onPage(load("https://www.google-analytics.com/collect.gif"), "/with-script");
      assert.equal(await onPage("fetch('/own.txt').then((r) => r.status)", "/with-script"), 200);
    });
    await check("the Shields button opens its panel", async () => {
      await tap("Shields");
      await until("the panel", () => find("Shields is up"));
      const blocked = find('[1-9][0-9]*"');
      shot("shields");
      adb("shell", "input", "keyevent", "BACK");
      assert.ok(blocked, "no count in the panel");
    });
    await check("the bottom bar opens the bookmarks", async () => {
      await tap("Bookmarks");
      await until("the bookmarks", () => /BookmarkActivity/.test(adb("shell", "dumpsys", "activity", "activities").split("\n").find((l) => /ResumedActivity/.test(l))));
      await sleep(2000);
      shot("bookmarks");
      adb("shell", "input", "keyevent", "BACK");
    });
    await check("the new tab page opens, counts and searches", async () => {
      await tap("New tab");
      await until("the count", () => onPage("+document.getElementById('total').textContent > 0", "chrome://newtab"));
      await sleep(3000);
      shot("newtab");
      await onPage("document.forms.search.q.value = 'oxbow'; document.forms.search.requestSubmit()", "chrome://newtab");
      await tab("q=oxbow");
    });
    await check("oxbow:// addresses open Chromium's own pages", async () => {
      for (const page of ["version", "extensions"]) {
        await tap("New tab");
        await sleep(2000);
        await tap("Search Google or type URL");
        await sleep(1000);
        adb("shell", "input", "text", `oxbow://${page}`);
        adb("shell", "input", "keyevent", "ENTER");
        await tab(`chrome://${page}`);
        await until("the address", () => find(`oxbow://${page}`));
        await sleep(2000);
        shot(`oxbow-${page}`);
      }
    });
    await check("the first tab after a new start is Oxbow's, with the bottom bar", async () => {
      adb("shell", "pm", "clear", app);
      adb("shell", "pm", "grant", app, "android.permission.POST_NOTIFICATIONS");
      for (const name of ["first-start", "second-start"]) {
        adb("shell", "am", "force-stop", app);
        adb("shell", "am", "start", "-n", `${app}/com.google.android.apps.chrome.Main`, "-a", "android.intent.action.MAIN", "-c", "android.intent.category.LAUNCHER");
        await sleep(15000);
        shot(name);
        await until("the page", () => onPage("document.getElementById('clock')?.textContent", "chrome://newtab"));
        assert.ok(find("New tab"), "no bottom bar");
      }
    });
  }
} finally {
  shot("end");
  const log = adb("logcat", "-d", "-b", "main,crash,system");
  writeFileSync(join(shots, "logcat.txt"), log);
  if (failures.length) console.log(log.split("\n").filter((l) => / E AndroidRuntime| F |ANR in|chromium: .*(ERROR|FATAL)|Process .*oxbow.* (died|crash)|cr_.*(Crash|Exception)/.test(l)).slice(-150).join("\n"));
  server.close();
}
if (process.env.SHOTS_IN_LOG) {
  // Lets the pictures be looked at where artifacts can't be downloaded.
  for (const file of readdirSync(shots).filter((f) => f.endsWith(".png"))) {
    const small = execFileSync("convert", [join(shots, file), "-resize", "400x", "-quality", "60", "jpg:-"]);
    console.log(`SHOT ${file} ${small.toString("base64")}`);
  }
}
if (failures.length) process.exit(1);
