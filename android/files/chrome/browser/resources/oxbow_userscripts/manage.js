import * as store from "./store.js";
import { $, el, showMissingAccess, toggle } from "./ui.js";

const BLANK = `// ==UserScript==
// @name        New script
// @namespace   mine
// @version     1.0
// @match       https://example.com/*
// @grant       none
// ==/UserScript==

`;
let editing = null;

async function draw() {
  const scripts = await store.all();
  const { problems = {} } = await chrome.storage.session.get("problems");
  $("empty").hidden = scripts.length > 0;
  $("scripts").replaceChildren(...scripts.map((script) => {
    const { meta } = script;
    const about = el("div", {}, el("b", { textContent: meta.name }), el("small", { textContent: [meta.version, meta.description].filter(Boolean).join(" · ") }));
    if (problems[script.id]) about.append(el("small", { className: "warn", textContent: `Can't run: ${problems[script.id]}` }));
    const row = el("li", { className: "script" }, about);
    if (script.review) row.append(el("button", { textContent: "Review update", onclick: () => (location.href = `install.html?url=${script.review}`) }));
    row.append(
      el("button", { textContent: "Edit", onclick: () => edit(script) }),
      el("button", { textContent: "Delete", onclick: (e) => {
        // A second tap confirms, so a stray one can't lose a script.
        if (e.target.dataset.sure) return store.remove(script.id);
        e.target.dataset.sure = 1;
        e.target.textContent = "Really delete?";
      } }),
      toggle(script, store.put),
    );
    return row;
  }));
}

function edit(script) {
  editing = script;
  $("code").value = script?.code ?? BLANK;
  $("problem").hidden = true;
  $("list").hidden = true;
  $("editor").hidden = false;
  $("code").focus();
}
function close() {
  $("list").hidden = false;
  $("editor").hidden = true;
}
function note(text) {
  $("note").textContent = text;
  $("note").hidden = false;
}

$("new").onclick = () => edit(null);
$("cancel").onclick = close;
$("save").onclick = async () => {
  $("save").disabled = true;
  try {
    await store.install($("code").value, editing?.source, editing?.id);
    close();
  } catch (e) {
    $("problem").textContent = e.message;
    $("problem").hidden = false;
  }
  $("save").disabled = false;
};
$("add").onsubmit = (e) => {
  e.preventDefault();
  location.href = `install.html?url=${$("address").value}`;
};
$("open").onclick = () => $("file").click();
$("file").onchange = async () => {
  const [file] = $("file").files;
  $("file").value = "";
  if (!file) return;
  edit(null);
  $("code").value = await file.text();
};
$("update").onclick = async () => {
  $("update").disabled = true;
  const count = await chrome.runtime.sendMessage({ type: "update" });
  note(count ? `Updates found: ${count}.` : "All scripts are up to date.");
  $("update").disabled = false;
};

chrome.storage.onChanged.addListener(draw);
showMissingAccess();
draw();
