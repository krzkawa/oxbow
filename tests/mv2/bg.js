chrome.webRequest.onBeforeRequest.addListener((d) => {
  if (d.url.includes('tracker')) return { cancel: true };
  if (d.url.includes('mv2old')) return { redirectUrl: d.url.replace('mv2old', 'mv2new') };
}, { urls: ['http://127.0.0.1/*'] }, ['blocking']);
console.log('T mv2.started=true');
