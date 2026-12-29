importScripts('helper.js');
const T = (name, value) => console.log(`T ${name}=${typeof value === 'string' ? value : JSON.stringify(value)}`);
T('sw.import', helper());
T('sw.scope', self instanceof ServiceWorkerGlobalScope);
T('sw.origin', location.origin === `chrome-extension://${chrome.runtime.id}`);
chrome.runtime.onInstalled.addListener((d) => {
  T('sw.installed', d.reason);
  chrome.contextMenus.create({ id: 'm', title: 'Test item', contexts: ['all'] });
  chrome.declarativeNetRequest.updateDynamicRules({ addRules: [{ id: 9, action: { type: 'block' }, condition: { urlFilter: 'dynamic.txt' } }], removeRuleIds: [9] });
});
self.addEventListener('activate', () => T('sw.activate', true));
chrome.alarms.onAlarm.addListener((a) => T('sw.alarm', a.name));
chrome.alarms.create('soon', { when: Date.now() + 300 });
chrome.webNavigation.onCompleted.addListener((d) => d.frameId === 0 && T('sw.navigated', d.url));
chrome.runtime.onConnect.addListener((port) => {
  port.onMessage.addListener((m) => port.postMessage(`${port.name}:${m}`));
  port.onDisconnect.addListener(() => T('sw.portclosed', true));
});
chrome.runtime.onMessage.addListener((m, sender, reply) => {
  if (m.op === 'hello') reply({ hi: m.who, tab: typeof sender.tab?.id, top: sender.frameId === 0 });
  if (m.op === 'slow') { setTimeout(() => reply('late'), 200); return true; }
  if (m.op === 'rest') rest(sender.tab.id).catch((e) => T('sw.error', String(e)));
});
async function rest(id) {
  await chrome.storage.local.set({ fromSw: 5 });
  T('sw.ping', await chrome.tabs.sendMessage(id, { op: 'ping', n: 7 }));
  T('sw.exec', await chrome.scripting.executeScript({ target: { tabId: id }, func: (a) => document.title + a, args: ['!'] }).then((r) => r[0].result));
  await chrome.scripting.insertCSS({ target: { tabId: id }, css: 'p { color: rgb(9, 8, 7) }' });
  T('sw.css', await chrome.scripting.executeScript({ target: { tabId: id }, func: () => getComputedStyle(document.querySelector('p')).color }).then((r) => r[0].result));
  T('sw.main', await chrome.scripting.executeScript({ target: { tabId: id }, world: 'MAIN', func: () => window.pageSecret }).then((r) => r[0].result));
  T('sw.query', (await chrome.tabs.query({ active: true, currentWindow: true })).map((t) => t.title));
  T('sw.cors', await fetch('http://127.0.0.1:8123/echo').then((r) => r.text()));
  T('sw.nocors', await fetch('http://localhost:8123/echo').then(() => 'read', () => 'refused'));
  T('sw.missing', await chrome.tabs.sendMessage(999, {}).catch((e) => e.message));
  chrome.action.setBadgeText({ text: '42' });
  const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode('a'));
  T('sw.crypto', new Uint8Array(digest)[0]);
  T('done', true);
}
