// Installed scripts, shared by the worker and the pages.
// "script:<id>" holds {id, code, meta, enabled, source, requires, resources,
// review, token}, "values:<id>" what the script saved with GM_setValue.
import { parse, scriptId } from "./meta.js";

export async function all() {
  const items = await chrome.storage.local.get(null);
  return Object.entries(items)
    .filter(([key]) => key.startsWith("script:"))
    .map(([, script]) => script)
    .sort((a, b) => a.meta.name.localeCompare(b.meta.name));
}

export async function get(id) {
  return (await chrome.storage.local.get(`script:${id}`))[`script:${id}`];
}

export const byToken = async (token) => (await all()).find((s) => s.token === token);

export const put = (script) => chrome.storage.local.set({ [`script:${script.id}`]: script });
export const remove = (id) => chrome.storage.local.remove([`script:${id}`, `values:${id}`]);

async function download(url) {
  const r = await fetch(url, { cache: "no-cache" });
  if (!r.ok) throw new Error(`${url} answered ${r.status}`);
  return r;
}

export const fetchCode = async (url) => (await download(url)).text();

async function toResource(url) {
  const r = await download(url);
  const bytes = new Uint8Array(await r.arrayBuffer());
  let raw = "";
  for (let i = 0; i < bytes.length; i += 0x8000) raw += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return { base64: btoa(raw), type: r.headers.get("content-type") ?? "application/octet-stream" };
}

/** Installs or updates a script, with the libraries and files it names. */
export async function install(code, source, replaces) {
  const meta = parse(code);
  if (!meta) throw new Error("This has no ==UserScript== block with a name.");
  const base = source || undefined;
  const requires = await Promise.all(meta.require.map((u) => fetchCode(new URL(u, base).href)));
  const resources = Object.fromEntries(
    await Promise.all(Object.entries(meta.resource).map(async ([n, u]) => [n, await toResource(new URL(u, base).href)])),
  );
  const id = await scriptId(meta);
  const old = await get(id);
  // Proves to the worker which script a message comes from. The browser gives
  // no such information, and a script can only see its own token.
  const token = old?.token ?? crypto.randomUUID();
  const script = { id, token, code, meta, enabled: old?.enabled ?? true, source: source ?? old?.source, requires, resources };
  await put(script);
  // Editing the name gives a script a new identity.
  if (replaces && replaces !== id) await remove(replaces);
  return script;
}
