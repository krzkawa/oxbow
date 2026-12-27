import { added, parse, scriptId, sites } from "./meta.js";
import * as store from "./store.js";
import { $, el, showMissingAccess } from "./ui.js";

// The address is passed on as it is, so it can hold any character.
const url = location.search.slice("?url=".length) + location.hash;

function fail(text) {
  $("name").textContent = "Can't install this script";
  $("problem").textContent = text;
  $("problem").hidden = false;
}

async function show() {
  if (!/^https?:\/\//.test(url)) return fail("The address has to start with https:// or http://.");
  const code = await store.fetchCode(url);
  const meta = parse(code);
  if (!meta) return fail("The file has no ==UserScript== block with a name.");
  const old = await store.get(await scriptId(meta));

  $("name").textContent = `${meta.name} ${meta.version ?? ""}`;
  $("description").textContent = meta.description ?? "";
  $("origin").textContent = url;
  $("sites").replaceChildren(...(sites(meta).length ? sites(meta) : ["Every site"]).map((s) => el("div", { textContent: s })));
  const can = [];
  if (meta.grant.some((g) => /^GM[_.]xmlhttprequest$/i.test(g)))
    can.push(`Exchange data with ${meta.connect.includes("*") ? "any site" : ["the site it runs on", ...meta.connect].join(", ")}`);
  if (meta.require.length) can.push(`Run code from ${meta.require.join(", ")}`);
  if (meta.grant.some((g) => /openInTab/.test(g))) can.push("Open tabs");
  if (meta.grant.some((g) => /notification/.test(g))) can.push("Show notifications");
  $("abilities").replaceChildren(...can.map((c) => el("li", { textContent: c, style: "overflow-wrap:anywhere" })));
  $("can").hidden = !can.length;
  const more = old ? added(old.meta, meta) : [];
  $("added").replaceChildren(...more.map((s) => el("div", { textContent: s })));
  $("more").hidden = !more.length;
  $("code").value = code;
  $("install").textContent = old ? `Update from ${old.meta.version ?? "the installed version"}` : "Install";
  $("about").hidden = false;

  $("source").onclick = () => ($("code").hidden = !$("code").hidden);
  $("cancel").onclick = () => (history.length > 1 ? history.back() : window.close());
  $("install").onclick = async () => {
    $("install").disabled = true;
    try {
      await store.install(code, url);
      location.replace("manage.html");
    } catch (e) {
      $("problem").textContent = e.message;
      $("problem").hidden = false;
      $("install").disabled = false;
    }
  };
}

showMissingAccess();
// Sites may link here but not put this page in a frame to steal a tap.
if (window.top !== window) fail("This page can't be shown inside another one.");
else show().catch((e) => fail(e.message));
