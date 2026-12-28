const clock = document.getElementById("clock");
const tick = () =>
  (clock.textContent = new Date().toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }));
tick();
setInterval(tick, 1000);

document.getElementById("search").addEventListener("submit", (event) => {
  event.preventDefault();
  const text = new FormData(event.target).get("q").trim();
  // Uses whichever search engine is chosen in settings.
  if (text) chrome.search.query({ text, disposition: "CURRENT_TAB" });
});

const icon = (url) =>
  chrome.runtime.getURL(`/_favicon/?size=64&pageUrl=${encodeURIComponent(url)}`);

for (const button of document.querySelectorAll("[data-page]")) {
  // Links to Chromium's own pages only open through the tabs API.
  button.addEventListener("click", () => chrome.tabs.update({ url: button.dataset.page }));
}

const sites = document.getElementById("sites");
for (const { url, title } of (await chrome.topSites.get()).slice(0, 8)) {
  const link = document.createElement("a");
  const img = document.createElement("img");
  const name = document.createElement("span");
  link.href = url;
  img.src = icon(url);
  img.alt = "";
  name.textContent = title || new URL(url).hostname;
  link.append(img, name);
  sites.append(link);
  sites.hidden = false;
}

// Answered inside the browser, by chrome/browser/oxbow/shields.cc.
async function count() {
  const { total, session } = await (await fetch("https://shields.oxbow.internal/state")).json();
  document.getElementById("total").textContent = total.toLocaleString();
  document.getElementById("session").textContent = session.toLocaleString();
}
count();
// Right after a start, Shields may still be opening.
setTimeout(count, 2000);
document.addEventListener("visibilitychange", () => document.hidden || count());
