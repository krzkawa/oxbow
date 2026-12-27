// Uses storage, tabs and messaging, then answers the content script.
chrome.runtime.onMessage.addListener((_message, sender, reply) => {
  (async () => {
    await chrome.storage.local.set({ seen: sender.tab.id });
    const { seen } = await chrome.storage.local.get("seen");
    const tab = await chrome.tabs.get(seen);
    reply({ ok: tab.id === sender.tab.id });
  })();
  return true;
});
