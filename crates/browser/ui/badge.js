import { isSite, state } from "./shields.js";

chrome.action.setBadgeBackgroundColor({ color: "#144a54" });
chrome.action.setBadgeTextColor({ color: "#ffffff" });

async function update(tabId, url) {
  if (!isSite(url)) return;
  const { enabled, blocked } = await state(url);
  const text = !enabled ? "off" : blocked > 99 ? "99+" : blocked ? String(blocked) : "";
  // The tab may have closed in the meantime.
  await chrome.action.setBadgeText({ tabId, text }).catch(() => {});
}

chrome.tabs.onUpdated.addListener((id, change, tab) => {
  if (change.status) update(id, tab.url);
});
chrome.tabs.onActivated.addListener(async ({ tabId }) => {
  update(tabId, (await chrome.tabs.get(tabId)).url);
});
