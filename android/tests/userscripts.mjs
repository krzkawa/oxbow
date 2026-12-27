// Runs the userscript manager in desktop Chromium.
// Usage: node android/tests/userscripts.mjs   (needs the playwright package)
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const { chromium } = createRequire(process.env.PLAYWRIGHT_FROM ?? import.meta.url)("playwright");
const ext = resolve(import.meta.dirname, "../files/chrome/browser/resources/oxbow_userscripts");

let version = "1.0";
let extraMatch = "";
const files = {
  "/page.html": ["text/html", "<!doctype html><title>Page</title><p id=ad>ad</p><script>window.secret='from page'</script>"],
  "/other/page.html": ["text/html", "<!doctype html><title>Other</title>"],
  "/lib.js": ["text/javascript", "const lib = { double: (n) => n * 2 };"],
  "/note.txt": ["text/plain", "a resource"],
  "/api": ["application/json", '{"ok":true}'],
};
const server = createServer((req, res) => {
  const { port } = server.address();
  const head = (name, more) => `// ==UserScript==\n// @name ${name}\n// @namespace test\n// @version ${version}\n${more}\n// ==/UserScript==\n`;
  files["/full.user.js"] = ["text/javascript", head("Full", `// @match http://127.0.0.1:${port}/page.html*
${extraMatch}// @require lib.js
// @resource note note.txt
// @grant GM_getValue
// @grant GM_setValue
// @grant GM_addStyle
// @grant GM_getResourceText
// @grant GM_xmlhttpRequest
// @grant GM_registerMenuCommand
// @connect localhost`) + `
    const n = GM_getValue("visits", 0) + 1;
    GM_setValue("visits", n);
    GM_addStyle("#ad { display: none }");
    GM_registerMenuCommand("Say hello", () => (document.title = "hello"));
    const out = { n, lib: lib.double(21), note: GM_getResourceText("note"), hidden: typeof window.secret, v: GM_info.script.version };
    const ask = (url) => new Promise((ok) => GM_xmlhttpRequest({ url, responseType: "json", onload: (r) => ok(r.response), onerror: (r) => ok(r.error) }));
    Promise.all([ask("http://localhost:${port}/api"), ask("http://example.com/")]).then(([good, bad]) => {
      document.documentElement.dataset.out = JSON.stringify({ ...out, good, bad });
    });
    return; // allowed in userscripts`];
  files["/plain.user.js"] = ["text/javascript", head("Plain", "// @include /other\\/page\\.html$/\n// @grant none\n// @run-at document-start") + "window.fromScript = 1;"];
  const [type, body] = files[new URL(req.url, "http://x").pathname] ?? ["text/plain", "missing"];
  res.setHeader("content-type", type);
  res.end(body);
});
await new Promise((ok) => server.listen(0, ok));
const root = `http://127.0.0.1:${server.address().port}`;

const context = await chromium.launchPersistentContext(mkdtempSync(join(tmpdir(), "us-")), {
  channel: "chromium",
  args: [`--disable-extensions-except=${ext}`, `--load-extension=${ext}`, "--no-proxy-server"],
});
try {
  const worker = context.serviceWorkers()[0] ?? (await context.waitForEvent("serviceworker"));
  const id = new URL(worker.url()).host;
  const page = await context.newPage();
  // On Android the browser allows its own manager; here the switch does.
  await page.goto("chrome://extensions");
  await page.evaluate((extensionId) => chrome.developerPrivate.updateExtensionConfiguration({ extensionId, userScriptsAccess: true }), id);
  await page.waitForTimeout(1000);

  const install = async (file) => {
    await page.goto(`${root}/${file}`).catch(() => {});
    await page.waitForURL(/install\.html/);
    await page.locator("#install").click();
    await page.waitForURL(/manage\.html/);
    await page.waitForTimeout(700);
  };
  const result = async () => {
    await page.goto(`${root}/page.html`);
    await page.waitForFunction(() => document.documentElement.dataset.out, null, { timeout: 8000 });
    return JSON.parse(await page.evaluate(() => document.documentElement.dataset.out));
  };

  await install("full.user.js");
  let out = await result();
  assert.deepEqual({ ...out, bad: undefined }, { n: 1, lib: 42, note: "a resource", hidden: "undefined", v: "1.0", good: { ok: true }, bad: undefined });
  assert.match(out.bad, /@connect/);
  assert.equal(await page.locator("#ad").isVisible(), false);
  console.log("ok   installs from a link, runs apart from the page, GM functions");

  await page.waitForTimeout(500);
  assert.equal((await result()).n, 2);
  console.log("ok   saved values last across pages");

  const popup = await context.newPage();
  await popup.goto(`chrome-extension://${id}/manage.html`);
  const tabs = await popup.evaluate((url) => chrome.tabs.query({ url }), `${root}/page.html`.replace(/:\d+/, "") );
  const [command] = await popup.evaluate((tabId) => chrome.runtime.sendMessage({ type: "list-commands", tabId }), tabs[0].id);
  assert.equal(command.title, "Say hello");
  await popup.evaluate((c) => chrome.runtime.sendMessage({ type: "run-command", ...c }), command);
  await page.waitForFunction(() => document.title === "hello");
  console.log("ok   menu commands");

  await install("plain.user.js");
  await page.goto(`${root}/other/page.html`);
  assert.equal(await page.evaluate(() => window.fromScript), 1);
  await page.goto(`${root}/page.html`);
  assert.equal(await page.evaluate(() => window.fromScript), undefined);
  console.log("ok   regular expression rules, scripts without grants run in the page");

  // A new version that wants nothing more is installed by itself. One that
  // wants another site waits. Plain http sources are never updated.
  version = "2.0";
  await popup.evaluate(() => chrome.runtime.sendMessage({ type: "update" }));
  assert.equal((await result()).v, "1.0");
  await install("full.user.js");
  assert.equal((await result()).v, "2.0");
  extraMatch = "// @match https://bank.example/*\n";
  await page.goto(`${root}/full.user.js`).catch(() => {});
  await page.locator("#added").waitFor();
  assert.equal(await page.locator("#added").innerText(), "https://bank.example/*");
  console.log("ok   updates, and new sites are pointed out");

  await popup.reload();
  await popup.locator("li.script", { hasText: "Full" }).locator("input").click();
  await popup.waitForTimeout(700);
  await page.goto(`${root}/page.html`);
  await page.waitForTimeout(700);
  assert.equal(await page.evaluate(() => document.documentElement.dataset.out), undefined);
  console.log("ok   switching a script off");

  await page.goto(`${root}/other/page.html`);
  await page.evaluate((src) => { const f = document.createElement("iframe"); f.src = src; document.body.append(f); }, `chrome-extension://${id}/install.html?url=${root}/full.user.js`);
  await page.waitForTimeout(700);
  assert.match(await page.frames()[1].locator("body").innerText(), /inside another/);
  console.log("ok   the install page can't be framed");

  if (process.argv[2]) {
    await popup.setViewportSize({ width: 412, height: 800 });
    await popup.screenshot({ path: join(process.argv[2], "userscripts.png") });
    await page.setViewportSize({ width: 412, height: 800 });
    await page.goto(`${root}/full.user.js`).catch(() => {});
    await page.locator("#added").waitFor();
    await page.screenshot({ path: join(process.argv[2], "userscript-install.png") });
  }
} finally {
  await context.close();
  server.close();
}
