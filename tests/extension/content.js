chrome.runtime.sendMessage("check").then((r) => {
  document.documentElement.dataset.extension = r.ok ? "ok" : "failed";
});
