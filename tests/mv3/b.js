(async () => {
  if (window !== window.top) { T('frame.reply', await chrome.runtime.sendMessage({ op: 'hello', who: 'frame' })); return; }
  T('cs.scope', shared);
  T('cs.hidden', typeof window.pageSecret);
  T('cs.css', getComputedStyle(document.querySelector('h1')).color);
  T('cs.i18n', chrome.i18n.getMessage('greet', ['Ann', 'bye']));
  T('cs.noTabs', typeof chrome.tabs);
  window.addEventListener('message', (e) => { if (e.data.probe) T('cs.source', e.source === window); });
  window.postMessage({ probe: 1 }, '*');
  T('cs.reply', await chrome.runtime.sendMessage({ op: 'hello', who: 'content' }));
  chrome.runtime.sendMessage({ op: 'slow' }, (r) => T('cs.callback', r));
  chrome.runtime.sendMessage({ op: 'none' }).then((r) => T('cs.none', r === null || r === undefined));
  chrome.storage.onChanged.addListener((c, area) => c.fromSw && T('cs.changed', [c.fromSw.newValue, area]));
  await chrome.storage.local.set({ x: { y: [1, 2] } });
  T('cs.storage', await chrome.storage.local.get({ x: 0, z: 'default' }));
  chrome.runtime.onMessage.addListener((m, s, reply) => { if (m.op === 'ping') reply({ pong: m.n, id: s.id === chrome.runtime.id }); });
  const port = chrome.runtime.connect({ name: 'p1' });
  port.onMessage.addListener((m) => { T('cs.port', m); port.disconnect(); });
  port.postMessage('one');
  T('cs.open', (await (await fetch(chrome.runtime.getURL('open.txt'))).text()).trim());
  T('cs.closed', await fetch(chrome.runtime.getURL('closed.txt')).then(() => 'read', () => 'refused'));
  chrome.runtime.sendMessage({ op: 'rest' });
})().catch((e) => T('cs.error', String(e)));
