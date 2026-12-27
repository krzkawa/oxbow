import { isSite, setEnabled, state } from "./shields.js";

const $ = (id) => document.getElementById(id);
const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
const site = isSite(tab?.url);

function show({ enabled, blocked, total }) {
  $("on").checked = enabled;
  $("status").textContent = enabled ? "Shields are on" : "Shields are off";
  $("hint").textContent = enabled ? "Ads and trackers are blocked here" : "Nothing is blocked on this site";
  $("blocked").textContent = blocked.toLocaleString();
  $("total").textContent = total.toLocaleString();
}

if (site) {
  $("site").textContent = new URL(tab.url).hostname.replace(/^www\./, "");
  $("on").addEventListener("change", async () => {
    show(await setEnabled(tab.url, $("on").checked));
    chrome.tabs.reload(tab.id);
  });
} else {
  $("row").hidden = true;
}
show(await state(tab?.url));
