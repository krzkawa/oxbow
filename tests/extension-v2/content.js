fetch("/blocked-by-v2").then(
  () => (document.documentElement.dataset.extensionV2 = "loaded, not blocking"),
  () => (document.documentElement.dataset.extensionV2 = "ok"),
);
