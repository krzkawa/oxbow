// Blocking webRequest is the ability that Manifest V3 took away.
let problem;
try {
  chrome.webRequest.onBeforeRequest.addListener(
    () => ({ cancel: true }),
    { urls: ["http://127.0.0.1/*blocked-by-v2*"] },
    ["blocking"],
  );
} catch (e) {
  problem = e.message;
}
chrome.runtime.onMessage.addListener((_, __, answer) => answer(problem ?? "ready"));
