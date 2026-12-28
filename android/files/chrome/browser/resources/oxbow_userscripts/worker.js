import { gm } from "./gm.js";
import { added, isNewer, parse, runsInPage, targets } from "./meta.js";
import * as store from "./store.js";

const INSTALL_RULE = 1;

function build(script, values) {
  const { meta } = script;
  const t = targets(meta);
  const info = {
    scriptHandler: "Oxbow",
    version: chrome.runtime.getManifest().version,
    script: { name: meta.name, namespace: meta.namespace ?? "", version: meta.version ?? "", description: meta.description ?? "", author: meta.author ?? "", matches: meta.match, includes: meta.include, excludes: meta.exclude, grant: meta.grant },
  };
  const inPage = runsInPage(meta);
  // The page could spy on a script that shares its world, so give it no more
  // than it needs.
  const args = [inPage ? "" : script.token, info, inPage ? {} : values, script.resources, t.narrow, t.excludeRegex].map((a) => JSON.stringify(a)).join(",");
  const names = ["GM", "GM_info", "unsafeWindow", ...Object.keys(EVERY_GRANT)];
  // The script gets its own function, so a top-level `return` works and names
  // don't leak. The line breaks end a trailing comment.
  const code = `(() => { const $api = (${gm})(${args}); if (!$api) return;
(function (${names}) {
${script.requires.join("\n;\n")}
;
${script.code}
}).call(window, ${names.map((n) => `$api.${n}`)}); })();`;
  const list = (l) => (l.length ? l : undefined);
  return {
    id: script.id,
    js: [{ code }],
    matches: list(t.matches),
    includeGlobs: list(t.includeGlobs),
    excludeMatches: list(t.excludeMatches),
    excludeGlobs: list(t.excludeGlobs),
    allFrames: !meta.noframes,
    runAt: { "document-start": "document_start", "document-body": "document_end", "document-end": "document_end" }[meta.runAt] ?? "document_idle",
    ...(inPage ? { world: "MAIN" } : { world: "USER_SCRIPT", worldId: script.id }),
  };
}

const EVERY_GRANT = Object.fromEntries(
  ("GM_getValue GM_setValue GM_deleteValue GM_listValues GM_getValues GM_setValues GM_deleteValues GM_addValueChangeListener " +
    "GM_removeValueChangeListener GM_addElement GM_addStyle GM_log GM_getResourceText GM_getResourceURL GM_openInTab GM_setClipboard " +
    "GM_notification GM_registerMenuCommand GM_unregisterMenuCommand GM_xmlhttpRequest")
    .split(" ")
    .map((n) => [n, true]),
);

const valuesOf = async (id) => (await chrome.storage.local.get(`values:${id}`))[`values:${id}`] ?? {};

// Changes come in quick succession, so they are applied one after another.
let queue = Promise.resolve();
const inOrder = (task) => (queue = queue.then(task, task));

async function register(id) {
  const script = await store.get(id);
  const [current] = await chrome.userScripts.getScripts({ ids: [id] });
  if (!script?.enabled) {
    if (current) await chrome.userScripts.unregister({ ids: [id] });
    return;
  }
  const entry = build(script, await valuesOf(id));
  if (entry.worldId) await chrome.userScripts.configureWorld({ worldId: id, messaging: true });
  // Not `update`: that keeps old exclusions when the new version has none.
  if (current) await chrome.userScripts.unregister({ ids: [id] });
  try {
    await chrome.userScripts.register([entry]);
    await setProblem(id);
  } catch (e) {
    await setProblem(id, e.message);
  }
}

async function setProblem(id, text) {
  const { problems = {} } = await chrome.storage.session.get("problems");
  if (problems[id] === text) return;
  if (text) problems[id] = text;
  else delete problems[id];
  await chrome.storage.session.set({ problems });
}

async function start() {
  await chrome.declarativeNetRequest.updateDynamicRules({
    removeRuleIds: [INSTALL_RULE],
    addRules: [{
      id: INSTALL_RULE,
      condition: { regexFilter: "^https?://[^?#]+\\.user\\.js(\\?.*)?$", resourceTypes: ["main_frame"], requestMethods: ["get"] },
      action: { type: "redirect", redirect: { regexSubstitution: `${chrome.runtime.getURL("install.html")}?url=\\0` } },
    }],
  });
  await chrome.alarms.create("update", { periodInMinutes: 24 * 60, delayInMinutes: 5 });
  if (!chrome.userScripts) return;
  for (const { id } of await store.all()) await inOrder(() => register(id));
}
chrome.runtime.onInstalled.addListener(start);
chrome.runtime.onStartup.addListener(start);

// A link opened from another app has no website behind it, so the browser
// refuses the redirect to the install page. Open that page directly then.
chrome.webNavigation.onErrorOccurred.addListener(
  ({ frameId, tabId, url, error }) => {
    const page = chrome.runtime.getURL("install.html?url=");
    if (frameId !== 0 || error !== "net::ERR_BLOCKED_BY_CLIENT") return;
    chrome.tabs.update(tabId, { url: url.startsWith(page) ? url : page + url });
  },
  { url: [{ urlPrefix: chrome.runtime.getURL("install.html?url=") }, { urlMatches: "^https?://[^?#]+\\.user\\.js(\\?.*)?$" }] },
);

chrome.storage.local.onChanged.addListener((changes) => {
  for (const [key, change] of Object.entries(changes)) {
    const id = key.slice(key.indexOf(":") + 1);
    if (key.startsWith("script:") || (key.startsWith("values:") && change.newValue)) inOrder(() => register(id));
  }
});

// ---- Requests from scripts

/** Scripts reach their own page's site and the sites they list. */
function mayConnect(meta, target, page) {
  const { hostname } = new URL(target);
  const own = new URL(page).hostname;
  return hostname === own || meta.connect.some((c) =>
    c === "*" || (c === "self" ? hostname === own : hostname === c || hostname.endsWith(`.${c}`)));
}

async function request(m, meta, page) {
  if (!/^https?:/.test(m.url)) throw new Error("Only web addresses can be fetched.");
  if (!mayConnect(meta, m.url, page)) throw new Error(`The script doesn't list ${new URL(m.url).hostname} under @connect.`);
  const body = m.body?.base64 !== undefined ? Uint8Array.from(atob(m.body.base64), (c) => c.charCodeAt(0)) : (m.body ?? undefined);
  let r;
  try {
    r = await fetch(m.url, {
      method: m.method, headers: m.headers, body,
      credentials: m.anonymous ? "omit" : "include",
      signal: m.timeout ? AbortSignal.timeout(m.timeout) : undefined,
    });
  } catch (e) {
    throw new Error(e.name === "TimeoutError" ? "timeout" : e.message);
  }
  // A listed site must not lead the script to one that isn't.
  if (!mayConnect(meta, r.url, page)) throw new Error(`Redirected to ${new URL(r.url).hostname}, which isn't under @connect.`);
  const bytes = new Uint8Array(await r.arrayBuffer());
  let raw = "";
  for (let i = 0; i < bytes.length; i += 0x8000) raw += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return {
    status: r.status, statusText: r.statusText, url: r.url, type: r.headers.get("content-type") ?? "",
    headers: [...r.headers].map(([k, v]) => `${k}: ${v}`).join("\r\n"), base64: btoa(raw),
  };
}

const NEEDS = { set: ["GM_setValue", "GM.setValue", "GM_deleteValue", "GM.deleteValue", "GM_setValues", "GM_deleteValues"], fetch: ["GM_xmlhttpRequest", "GM.xmlHttpRequest"], open: ["GM_openInTab", "GM.openInTab"], notify: ["GM_notification", "GM.notification"] };

async function answer(m, sender) {
  const script = await store.byToken(m.token);
  if (!script) throw new Error("Unknown script.");
  const { id } = script;
  if (!NEEDS[m.type]?.some((g) => script.meta.grant.includes(g))) throw new Error(`The script has no @grant for this.`);
  if (m.type === "set") {
    await inOrder(async () => {
      const values = await valuesOf(id);
      if (m.value === undefined) delete values[m.key];
      else values[m.key] = m.value;
      await chrome.storage.local.set({ [`values:${id}`]: values });
    });
    for (const [port, p] of ports) if (p.id === id && p.documentId !== sender.documentId) port.postMessage({ type: "value", key: m.key, value: m.value });
  } else if (m.type === "fetch") return request(m, script.meta, sender.url);
  else if (m.type === "open") {
    if (!/^https?:/.test(m.url)) throw new Error("Only web addresses can be opened.");
    await chrome.tabs.create({ url: m.url, active: !m.background, openerTabId: sender.tab?.id });
  } else if (m.type === "notify") {
    await chrome.notifications.create({ type: "basic", iconUrl: "icon.png", title: String(m.title || script.meta.name), message: String(m.text ?? "") });
  }
}

chrome.runtime.onUserScriptMessage?.addListener((m, sender, reply) => {
  answer(m, sender).then((value) => reply({ value }), (e) => reply({ error: e.message }));
  return true;
});

// ---- Menu commands

const ports = new Map();
chrome.runtime.onUserScriptConnect?.addListener((port) => {
  const { tab, documentId } = port.sender;
  const entry = { documentId, tabId: tab?.id, commands: [] };
  ports.set(port, entry);
  store.byToken(port.name).then((script) => (script ? (entry.id = script.id) : port.disconnect()));
  port.onMessage.addListener((m) => m.type === "commands" && (entry.commands = m.list));
  port.onDisconnect.addListener(() => ports.delete(port));
});

chrome.runtime.onMessage.addListener((m, sender, reply) => {
  if (sender.id !== chrome.runtime.id) return;
  if (m.type === "list-commands") {
    reply([...ports.values()].filter((p) => p.tabId === m.tabId).flatMap((p) => p.commands.map((c) => ({ ...c, script: p.id, documentId: p.documentId }))));
  } else if (m.type === "run-command") {
    for (const [port, p] of ports) if (p.id === m.script && p.documentId === m.documentId) port.postMessage({ type: "command", id: m.id });
  } else if (m.type === "update") {
    update().then(reply);
    return true;
  }
});

// ---- Updates

async function update() {
  let count = 0;
  for (const script of await store.all()) {
    const from = script.meta.downloadURL ?? script.source;
    const check = script.meta.updateURL ?? from;
    if (!/^https:/.test(check ?? "") || !/^https:/.test(from ?? "")) continue;
    try {
      const seen = parse(await store.fetchCode(check));
      if (!seen || !isNewer(seen.version, script.meta.version)) continue;
      const code = await store.fetchCode(from);
      const next = parse(code);
      if (!next || next.name !== script.meta.name || next.namespace !== script.meta.namespace) continue;
      // More access than was agreed to at install needs a new yes.
      if (added(script.meta, next).length) await store.put({ ...script, review: from });
      else await store.install(code, script.source);
      count++;
    } catch {
      // Offline or gone. The installed version keeps working.
    }
  }
  return count;
}
chrome.alarms.onAlarm.addListener(update);
