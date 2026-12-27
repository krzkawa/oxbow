import * as store from "./store.js";
import { $, el, showMissingAccess, toggle } from "./ui.js";

const [tab] = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
const commands = tab ? await chrome.runtime.sendMessage({ type: "list-commands", tabId: tab.id }) : [];
$("commands").hidden = !commands.length;
$("commands").replaceChildren(...commands.map((c) => el("button", {
  textContent: c.title,
  onclick: async () => {
    await chrome.runtime.sendMessage({ type: "run-command", ...c });
    window.close();
  },
})));

const scripts = await store.all();
$("empty").hidden = scripts.length > 0;
$("scripts").replaceChildren(...scripts.map((s) =>
  el("li", { className: "script" }, el("div", {}, el("b", { textContent: s.meta.name })), toggle(s, store.put)),
));
$("manage").onclick = () => {
  chrome.runtime.openOptionsPage();
  window.close();
};
showMissingAccess();
