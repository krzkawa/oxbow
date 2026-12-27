// Blocking webRequest is the ability that Manifest V3 took away.
chrome.webRequest.onBeforeRequest.addListener(
  () => ({ cancel: true }),
  { urls: ["http://127.0.0.1/*blocked-by-v2*"] },
  ["blocking"],
);
