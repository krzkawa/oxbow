// Reads the ==UserScript== block and turns it into a registration.

const BLOCK = /^\s*\/\/\s*==UserScript==\s*$([\s\S]*?)^\s*\/\/\s*==\/UserScript==\s*$/m;
const LISTS = ["match", "include", "exclude", "exclude-match", "require", "grant", "connect"];

export function parse(code) {
  const block = BLOCK.exec(code);
  if (!block) return null;
  const meta = { resource: {}, runAt: "document-idle", noframes: false };
  for (const key of LISTS) meta[key] = [];
  for (const line of block[1].split("\n")) {
    const [, key, value = ""] = /^\s*\/\/\s*@(\S+)(?:\s+(.*?))?\s*$/.exec(line) ?? [];
    if (!key) continue;
    if (LISTS.includes(key)) meta[key].push(value);
    else if (key === "resource") {
      const [, name, url] = /^(\S+)\s+(\S+)/.exec(value) ?? [];
      if (name) meta.resource[name] = url;
    } else if (key === "run-at") meta.runAt = value;
    else if (key === "noframes") meta.noframes = true;
    else if (["name", "namespace", "version", "description", "author"].includes(key)) meta[key] ??= value;
    else if (key === "updateURL" || key === "downloadURL") meta[key] ??= value;
  }
  return meta.name ? meta : null;
}

/** A script keeps its identity across updates, whatever its address. */
export async function scriptId({ name, namespace = "" }) {
  const bytes = new TextEncoder().encode(`${namespace}\n${name}`);
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return [...hash.slice(0, 10)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

const isRegex = (rule) => rule.length > 2 && rule.startsWith("/") && rule.endsWith("/");
const MATCH = /^(?:<all_urls>|(?:\*|https?|file|ftp):\/\/(?:\*|(?:\*\.)?[^/*]+)?\/.*)$/;

/** Where a script runs, in the terms of chrome.userScripts. */
export function targets(meta) {
  const matches = [];
  const includeGlobs = [];
  const excludeMatches = [];
  const excludeGlobs = [];
  // The browser has no regular expressions here, so the script checks them.
  const includeRegex = [];
  const excludeRegex = [];
  for (const rule of [...meta.match, ...meta.include]) {
    if (isRegex(rule)) includeRegex.push(rule.slice(1, -1));
    else if (MATCH.test(rule)) matches.push(rule);
    else if (rule === "*") matches.push("<all_urls>");
    else includeGlobs.push(rule);
  }
  for (const rule of [...meta.exclude, ...meta["exclude-match"]]) {
    if (isRegex(rule)) excludeRegex.push(rule.slice(1, -1));
    else if (MATCH.test(rule)) excludeMatches.push(rule);
    else excludeGlobs.push(rule);
  }
  // A script that names no sites runs everywhere, as in other managers.
  const everywhere = !matches.length && !includeGlobs.length && !includeRegex.length;
  if (includeRegex.length || everywhere) matches.push("*://*/*");
  // With a wide match added for the regular expressions, the script has to
  // check the other rules as well.
  const narrow = includeRegex.length
    ? { regex: includeRegex, matches: matches.slice(0, -1), globs: includeGlobs }
    : null;
  return { matches, includeGlobs, excludeMatches, excludeGlobs, narrow, excludeRegex };
}

export const sites = (meta) => [...meta.match, ...meta.include];

/** Pages can only be reached directly by scripts that need nothing else. */
export const runsInPage = (meta) =>
  meta.grant.every((g) => g === "none" || g === "unsafeWindow" || g === "GM_info");

export function isNewer(a = "0", b = "0") {
  const [x, y] = [a, b].map((v) => v.split(/[.\-+]/).map((p) => parseInt(p, 10) || 0));
  for (let i = 0; i < Math.max(x.length, y.length); i++) {
    if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) > (y[i] ?? 0);
  }
  return false;
}

/** What a new version asks for that the installed one didn't. */
export function added(before, after) {
  const extra = (list) => (a, b) => list(b).filter((v) => !list(a).includes(v));
  return [
    ...extra(sites)(before, after),
    ...extra((m) => m.grant.filter((g) => g !== "none"))(before, after),
    ...extra((m) => m.connect)(before, after),
  ];
}
