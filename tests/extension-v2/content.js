// The page can load before the background page has started, so ask it first.
const report = (text) => (document.documentElement.dataset.extensionV2 = text);
const ask = () =>
  chrome.runtime.sendMessage("ready?", (answer) => {
    if (chrome.runtime.lastError) return setTimeout(ask, 100);
    if (answer !== "ready") return report(answer);
    fetch("/blocked-by-v2").then(
      () => report("loaded, not blocking"),
      () => report("ok"),
    );
  });
ask();
