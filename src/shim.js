// Runs at the start of every document, before any page script.
//
// Servo has no isolated worlds, so extension code shares the page's JS realm. Each extension gets
// a private `chrome` object and a sandboxed view of `window` (see `makeSandbox`); nothing is put on
// the page's own `window` except one unenumerable, secret-guarded entry point for the browser.
(() => {
  'use strict';
  const TOKEN = __TOKEN__, HOOK = __HOOK__, EXTS = __EXTS__, MISSING_MSG = 'not supported by Oxbow on Servo yet';
  const W = window;
  let D = document;
  // An iframe's window can live on when its first about:blank document is replaced.
  if (Object.getOwnPropertyDescriptor(W, HOOK)) return W[HOOK](TOKEN, 'renew');

  // Keep originals: the page may replace any of these later.
  const { stringify, parse } = JSON;
  const nativePrompt = W.prompt.bind(W);
  const later = W.setTimeout.bind(W);
  const PromiseC = W.Promise, ErrorC = W.Error, ProxyC = W.Proxy;
  const defineProperty = Object.defineProperty, getDescriptor = Object.getOwnPropertyDescriptor;
  const log = W.console.warn.bind(W.console);
  let isTop = false;
  try { isTop = W === W.top; } catch { /* cross-origin parent */ }

  // ---- gaps in Servo ----------------------------------------------------------------------
  // Servo's documents are plain Documents, never HTMLDocuments, so `document instanceof HTMLDocument` fails.
  if (W.HTMLDocument && !(D instanceof W.HTMLDocument)) {
    const { Document } = W, type = getDescriptor(Document.prototype, 'contentType').get;
    defineProperty(W.HTMLDocument, Symbol.hasInstance, {
      value(node) { return this === W.HTMLDocument && node instanceof Document && type.call(node) === 'text/html'; },
    });
  }
  if (!W.requestIdleCallback) {
    const cancel = W.clearTimeout.bind(W), { performance } = W;
    const idle = {
      requestIdleCallback(callback) {
        return later(() => {
          const end = performance.now() + 10;
          callback({ didTimeout: false, timeRemaining: () => Math.max(0, end - performance.now()) });
        }, 1);
      },
      cancelIdleCallback(id) { cancel(id); },
    };
    for (const k in idle) defineProperty(W, k, { value: idle[k], writable: true, configurable: true, enumerable: true });
  }

  // ---- channel to the browser -------------------------------------------------------------
  // A synchronous call. The reply is {r: value}, {e: message} or {p: id} (answer comes later).
  const raw = (ctx, op, args) => {
    const answer = nativePrompt(TOKEN + stringify({ ctx, op, args }));
    return answer ? parse(answer) : { e: 'The browser did not answer.' };
  };
  const pending = new Map();
  const contexts = new Map(); // extension id -> context in this document

  const rpc = (C, op, args) => {
    const answer = raw(C.id, op, args);
    if ('e' in answer) throw new ErrorC(answer.e);
    if (!('p' in answer)) return answer.r;
    return new PromiseC((resolve, reject) => { pending.set(answer.p, { resolve, reject }); pollSoon(); });
  };

  // The browser can only call into the top document, so subframes ask for their messages.
  let polling = false;
  const wantsPoll = () => pending.size > 0 || [...contexts.values()].some((C) => C.listening);
  const pollSoon = () => {
    if (isTop || polling || !wantsPoll()) return;
    polling = true;
    later(() => {
      polling = false;
      for (const C of [...contexts.values()]) for (const m of raw(C.id, 'poll', []).r || []) deliver(m);
      pollSoon();
    }, pending.size ? 25 : 400);
  };

  const settle = (C, promise, callback) => {
    if (!callback) return promise;
    promise.then(
      (value) => callback(value),
      (error) => {
        C.lastError = { message: String((error && error.message) || error) };
        try { callback(); } finally { C.lastError = undefined; }
      },
    );
  };
  const splitCallback = (args) => (typeof args[args.length - 1] === 'function' ? args.pop() : undefined);

  // ---- events -----------------------------------------------------------------------------
  class ExtEvent {
    #C; #name; #listeners = new Map();
    constructor(C, name) { this.#C = C; this.#name = name; C.events.set(name, this); }
    addListener(listener, filter, extra) {
      if (typeof listener !== 'function') throw new TypeError('Listener must be a function');
      const known = this.#listeners.size > 0;
      this.#listeners.set(listener, { filter, extra });
      if (!known || filter || extra) raw(this.#C.id, 'listen', [this.#name, filter ?? null, extra ?? null]);
      this.#C.listening = true;
      pollSoon();
    }
    removeListener(listener) {
      this.#listeners.delete(listener);
      if (!this.#listeners.size) raw(this.#C.id, 'unlisten', [this.#name]);
    }
    hasListener(listener) { return this.#listeners.has(listener); }
    hasListeners() { return this.#listeners.size > 0; }
    fire(...args) {
      const results = [];
      for (const listener of [...this.#listeners.keys()]) {
        try { results.push(listener(...args)); } catch (error) { W.console.error(error); }
      }
      return results;
    }
  }

  // ---- ports ------------------------------------------------------------------------------
  const makePort = (C, id, name, sender) => {
    const local = () => {
      const set = new Set();
      return {
        addListener: (f) => { set.add(f); C.listening = true; pollSoon(); },
        removeListener: (f) => set.delete(f),
        hasListener: (f) => set.has(f), hasListeners: () => set.size > 0,
        fire: (...a) => { for (const f of [...set]) { try { f(...a); } catch (e) { W.console.error(e); } } },
      };
    };
    let open = true;
    const port = {
      name, sender, onMessage: local(), onDisconnect: local(),
      postMessage(message) {
        if (!open) throw new ErrorC('Attempting to use a disconnected port object');
        raw(C.id, 'port.post', [id, message ?? null]);
      },
      disconnect() { if (open) { open = false; C.ports.delete(id); raw(C.id, 'port.close', [id]); } },
    };
    C.ports.set(id, {
      message: (m) => port.onMessage.fire(m, port),
      closed: () => { open = false; C.ports.delete(id); port.onDisconnect.fire(port); },
    });
    return port;
  };

  // ---- messages from the browser ----------------------------------------------------------
  const answerMessage = (C, event, args, reply) => {
    let done = false;
    const respond = (value) => { if (!done) { done = true; raw(C.id, 'reply', [reply, true, value ?? null]); } };
    let waiting = false;
    for (const result of event.fire(...args, respond)) {
      if (result === true) waiting = true;
      else if (result && typeof result.then === 'function') {
        waiting = true;
        result.then(respond, () => respond(null));
      }
    }
    if (!waiting && !done) { done = true; raw(C.id, 'reply', [reply, false, null]); }
  };

  const deliver = (m) => {
    if (m.t === 'result') {
      const waiter = pending.get(m.p);
      pending.delete(m.p);
      if (waiter) 'e' in m ? waiter.reject(new ErrorC(m.e)) : waiter.resolve(m.r);
      return;
    }
    const C = [...contexts.values()].find((c) => c.id === m.ctx);
    if (!C) return;
    if (m.t === 'port') { C.ports.get(m.port)?.message(m.message); return; }
    if (m.t === 'portclosed') { C.ports.get(m.port)?.closed(); return; }
    if (m.t !== 'event') return;
    const event = C.events.get(m.name);
    if (!event) { if (m.reply != null) raw(C.id, 'reply', [m.reply, false, null]); return; }
    if (m.name === 'runtime.onConnect' || m.name === 'runtime.onConnectExternal') {
      event.fire(makePort(C, m.args[0], m.args[1], m.args[2]));
    } else if (m.name === 'runtime.onMessage') {
      answerMessage(C, event, m.args, m.reply);
    } else if (m.reply != null) { // blocking webRequest
      PromiseC.all(event.fire(...m.args)).then(
        (all) => raw(C.id, 'reply', [m.reply, true, all.find((x) => x && Object.keys(x).length) ?? null]),
        () => raw(C.id, 'reply', [m.reply, false, null]),
      );
    } else event.fire(...m.args);
  };

  // ---- chrome.* ---------------------------------------------------------------------------
  const translate = (ext, name, substitutions) => {
    if (name === '@@extension_id') return ext.id;
    if (name === '@@ui_locale') return ext.locale;
    if (name.startsWith('@@bidi_')) return { dir: 'ltr', reversed_dir: 'rtl', start_edge: 'left', end_edge: 'right' }[name.slice(7)] ?? '';
    const entry = ext.messages[name.toLowerCase()];
    if (!entry) return '';
    const subs = substitutions == null ? [] : [].concat(substitutions);
    const fill = (text) => text.replace(/\$(\$|[1-9])/g, (_, d) => (d === '$' ? '$' : String(subs[d - 1] ?? '')));
    return fill(entry.message.replace(/\$([a-z0-9_@]+)\$/gi, (all, key) => entry.placeholders[key.toLowerCase()] ?? all));
  };

  const makeChrome = (C) => {
    const { ext, kind } = C;
    const event = (name) => new ExtEvent(C, name);
    const method = (op) => (...args) => {
      const callback = splitCallback(args);
      let promise;
      try { promise = PromiseC.resolve(rpc(C, op, args)); } catch (error) { promise = PromiseC.reject(error); }
      return settle(C, promise, callback);
    };
    const group = (prefix, methods, events = []) => {
      const object = {};
      for (const name of methods) object[name] = method(`${prefix}.${name}`);
      for (const name of events) object[name] = event(`${prefix}.${name}`);
      return object;
    };
    const getURL = (path = '') => `chrome-extension://${ext.id}/${String(path).replace(/^\//, '')}`;

    const connect = (op, args) => {
      const { r: id, e } = raw(C.id, op, args);
      if (e) throw new ErrorC(e);
      const info = args[args.length - 1];
      return makePort(C, id, (info && info.name) || '', undefined);
    };
    const runtime = {
      id: ext.id,
      get lastError() { return C.lastError; },
      getURL,
      getManifest: () => structuredClone(ext.manifest),
      sendMessage(...args) {
        const callback = splitCallback(args);
        // (message), (message, options), (extensionId, message[, options])
        if (args.length > 1 && typeof args[0] === 'string' && /^[a-p]{32}$/.test(args[0])) args = [args[1], args[0]];
        else args = [args[0], null];
        return settle(C, call(C, 'runtime.sendMessage', args), callback);
      },
      connect(...args) {
        if (typeof args[0] === 'string') args.shift();
        return connect('runtime.connect', [args[0] ?? null]);
      },
      onMessage: event('runtime.onMessage'), onConnect: event('runtime.onConnect'),
    };
    const area = (name, extra = {}) => ({
      ...group(`storage.${name}`, ['get', 'set', 'remove', 'clear', 'getBytesInUse', 'getKeys', 'setAccessLevel']),
      onChanged: event(`storage.${name}.onChanged`), ...extra,
    });
    const storage = {
      local: area('local', { QUOTA_BYTES: 10485760 }),
      sync: area('sync', { QUOTA_BYTES: 102400, QUOTA_BYTES_PER_ITEM: 8192, MAX_ITEMS: 512, MAX_WRITE_OPERATIONS_PER_HOUR: 1800, MAX_WRITE_OPERATIONS_PER_MINUTE: 120 }),
      session: area('session', { QUOTA_BYTES: 10485760 }), managed: area('managed'),
      onChanged: event('storage.onChanged'),
    };
    const i18n = {
      getMessage: (name, subs) => translate(ext, String(name), subs),
      getUILanguage: () => ext.locale.replace('_', '-'),
      getAcceptLanguages: (cb) => settle(C, PromiseC.resolve([...W.navigator.languages]), cb),
      detectLanguage: (_text, cb) => settle(C, PromiseC.resolve({ isReliable: false, languages: [] }), cb),
    };
    const chrome = { runtime, i18n, extension: { getURL, inIncognitoContext: false } };
    const required = ext.manifest.permissions || [];
    const granted = new Set([...required, ...(ext.manifest.optional_permissions || [])]);
    if (granted.has('storage') || granted.has('unlimitedStorage')) chrome.storage = storage;
    if (kind === 'content') return chrome;

    // Everything below is only for the extension's own pages and background script.
    Object.assign(runtime, group('runtime', ['reload', 'openOptionsPage', 'getPlatformInfo', 'setUninstallURL', 'requestUpdateCheck', 'getContexts'],
      ['onInstalled', 'onStartup', 'onSuspend', 'onSuspendCanceled', 'onUpdateAvailable', 'onMessageExternal', 'onConnectExternal', 'onUserScriptMessage']));
    runtime.OnInstalledReason = { INSTALL: 'install', UPDATE: 'update', CHROME_UPDATE: 'chrome_update', SHARED_MODULE_UPDATE: 'shared_module_update' };
    runtime.PlatformOs = { MAC: 'mac', WIN: 'win', ANDROID: 'android', CROS: 'cros', LINUX: 'linux', OPENBSD: 'openbsd' };
    runtime.ContextType = { TAB: 'TAB', POPUP: 'POPUP', BACKGROUND: 'BACKGROUND', OFFSCREEN_DOCUMENT: 'OFFSCREEN_DOCUMENT', SIDE_PANEL: 'SIDE_PANEL' };
    if (kind === 'background') runtime.getBackgroundPage = (cb) => settle(C, PromiseC.resolve(W), cb);
    chrome.extension.getBackgroundPage = () => (kind === 'background' ? W : null);
    chrome.extension.getViews = () => [W];
    chrome.extension.isAllowedIncognitoAccess = (cb) => settle(C, PromiseC.resolve(false), cb);
    chrome.extension.isAllowedFileSchemeAccess = (cb) => settle(C, PromiseC.resolve(false), cb);

    const functionToCode = (injection) => (typeof injection.func === 'function' || typeof injection.function === 'function'
      ? { ...injection, func: String(injection.func ?? injection.function), function: undefined } : injection);
    chrome.tabs = {
      ...group('tabs', ['query', 'get', 'getCurrent', 'create', 'update', 'remove', 'reload', 'goBack', 'goForward', 'duplicate', 'getZoom', 'setZoom', 'captureVisibleTab'],
        ['onUpdated', 'onActivated', 'onCreated', 'onRemoved', 'onReplaced', 'onMoved', 'onAttached', 'onDetached', 'onHighlighted', 'onZoomChange']),
      TAB_ID_NONE: -1, TAB_INDEX_NONE: -1,
      sendMessage(...args) {
        const callback = splitCallback(args);
        return settle(C, call(C, 'tabs.sendMessage', args), callback);
      },
      connect: (tabId, info) => connect('tabs.connect', [tabId, info ?? null]),
      detectLanguage: (...args) => settle(C, PromiseC.resolve('und'), splitCallback(args)),
    };
    if (ext.manifest.manifest_version === 2) {
      Object.assign(chrome.tabs, group('tabs', ['executeScript', 'insertCSS', 'removeCSS']));
    }
    chrome.windows = {
      ...group('windows', ['getCurrent', 'getLastFocused', 'getAll', 'get', 'create', 'update'], ['onFocusChanged', 'onCreated', 'onRemoved', 'onBoundsChanged']),
      WINDOW_ID_NONE: -1, WINDOW_ID_CURRENT: -2,
    };
    const action = () => group('action',
      ['setBadgeText', 'getBadgeText', 'setBadgeBackgroundColor', 'getBadgeBackgroundColor', 'setBadgeTextColor', 'setTitle', 'getTitle', 'setIcon', 'setPopup', 'getPopup', 'enable', 'disable', 'isEnabled', 'openPopup', 'getUserSettings'], ['onClicked']);
    if (ext.manifest.action) chrome.action = action();
    if (ext.manifest.browser_action) chrome.browserAction = action();
    if (ext.manifest.page_action) chrome.pageAction = Object.assign(action(), { show: () => {}, hide: () => {} });
    chrome.permissions = group('permissions', ['getAll', 'contains', 'request', 'remove'], ['onAdded', 'onRemoved']);
    chrome.management = group('management', ['getSelf'], ['onEnabled', 'onDisabled', 'onInstalled', 'onUninstalled']);
    chrome.commands = group('commands', ['getAll'], ['onCommand']);

    const optional = {
      alarms: () => group('alarms', ['create', 'get', 'getAll', 'clear', 'clearAll'], ['onAlarm']),
      scripting: () => {
        const api = group('scripting', ['insertCSS', 'removeCSS', 'registerContentScripts', 'unregisterContentScripts', 'getRegisteredContentScripts', 'updateContentScripts']);
        const execute = method('scripting.executeScript');
        api.executeScript = (injection, callback) => execute(functionToCode(injection), ...(callback ? [callback] : []));
        api.ExecutionWorld = { ISOLATED: 'ISOLATED', MAIN: 'MAIN' };
        return api;
      },
      webNavigation: () => group('webNavigation', ['getFrame', 'getAllFrames'],
        ['onBeforeNavigate', 'onCommitted', 'onDOMContentLoaded', 'onCompleted', 'onErrorOccurred', 'onHistoryStateUpdated', 'onReferenceFragmentUpdated', 'onCreatedNavigationTarget', 'onTabReplaced']),
      webRequest: () => ({
        ...group('webRequest', ['handlerBehaviorChanged'],
          ['onBeforeRequest', 'onBeforeSendHeaders', 'onSendHeaders', 'onHeadersReceived', 'onAuthRequired', 'onResponseStarted', 'onBeforeRedirect', 'onCompleted', 'onErrorOccurred', 'onActionIgnored']),
        ResourceType: { MAIN_FRAME: 'main_frame', SUB_FRAME: 'sub_frame', STYLESHEET: 'stylesheet', SCRIPT: 'script', IMAGE: 'image', FONT: 'font', OBJECT: 'object', XMLHTTPREQUEST: 'xmlhttprequest', PING: 'ping', CSP_REPORT: 'csp_report', MEDIA: 'media', WEBSOCKET: 'websocket', OTHER: 'other' },
        OnBeforeRequestOptions: { BLOCKING: 'blocking', REQUEST_BODY: 'requestBody', EXTRA_HEADERS: 'extraHeaders' },
        OnBeforeSendHeadersOptions: { REQUEST_HEADERS: 'requestHeaders', BLOCKING: 'blocking', EXTRA_HEADERS: 'extraHeaders' },
        OnHeadersReceivedOptions: { BLOCKING: 'blocking', RESPONSE_HEADERS: 'responseHeaders', EXTRA_HEADERS: 'extraHeaders' },
        MAX_HANDLER_BEHAVIOR_CHANGED_CALLS_PER_10_MINUTES: 20,
      }),
      declarativeNetRequest: () => ({
        ...group('declarativeNetRequest', ['getDynamicRules', 'updateDynamicRules', 'getSessionRules', 'updateSessionRules', 'getEnabledRulesets', 'updateEnabledRulesets', 'getAvailableStaticRuleCount', 'isRegexSupported', 'getMatchedRules', 'setExtensionActionOptions', 'updateStaticRules', 'getDisabledRuleIds'], ['onRuleMatchedDebug']),
        RuleActionType: { BLOCK: 'block', REDIRECT: 'redirect', ALLOW: 'allow', UPGRADE_SCHEME: 'upgradeScheme', MODIFY_HEADERS: 'modifyHeaders', ALLOW_ALL_REQUESTS: 'allowAllRequests' },
        ResourceType: { MAIN_FRAME: 'main_frame', SUB_FRAME: 'sub_frame', STYLESHEET: 'stylesheet', SCRIPT: 'script', IMAGE: 'image', FONT: 'font', OBJECT: 'object', XMLHTTPREQUEST: 'xmlhttprequest', PING: 'ping', CSP_REPORT: 'csp_report', MEDIA: 'media', WEBSOCKET: 'websocket', OTHER: 'other' },
        DomainType: { FIRST_PARTY: 'firstParty', THIRD_PARTY: 'thirdParty' }, HeaderOperation: { APPEND: 'append', SET: 'set', REMOVE: 'remove' },
        MAX_NUMBER_OF_DYNAMIC_RULES: 30000, MAX_NUMBER_OF_SESSION_RULES: 5000, MAX_NUMBER_OF_REGEX_RULES: 1000, GUARANTEED_MINIMUM_STATIC_RULES: 30000,
        MAX_NUMBER_OF_ENABLED_STATIC_RULESETS: 50, MAX_NUMBER_OF_STATIC_RULESETS: 100, DYNAMIC_RULESET_ID: '_dynamic', SESSION_RULESET_ID: '_session',
      }),
      fontSettings: () => ({
        ...group('fontSettings', [], ['onFontChanged', 'onDefaultFontSizeChanged']),
        getFontList: (cb) => settle(C, PromiseC.resolve(['serif', 'sans-serif', 'monospace'].map((f) => ({ fontId: f, displayName: f }))), cb),
      }),
      // Settings an extension can read but not change, which is what `not_controllable` tells it.
      privacy: () => {
        const setting = (value) => ({
          get: (details, callback) => settle(C, PromiseC.resolve({ value, levelOfControl: 'not_controllable' }), callback),
          set: (details, callback) => settle(C, PromiseC.resolve(), callback),
          clear: (details, callback) => settle(C, PromiseC.resolve(), callback),
          onChange: new ExtEvent(C, 'privacy.onChange'),
        });
        const settings = (values) => Object.fromEntries(Object.entries(values).map(([k, v]) => [k, setting(v)]));
        return {
          network: settings({ networkPredictionEnabled: false, webRTCIPHandlingPolicy: 'default' }),
          websites: settings({ hyperlinkAuditingEnabled: false, thirdPartyCookiesAllowed: true, referrersEnabled: true, doNotTrackEnabled: false }),
          services: settings({ passwordSavingEnabled: false, autofillAddressEnabled: false, autofillCreditCardEnabled: false }),
        };
      },
      offscreen: () => ({ ...group('offscreen', ['createDocument', 'closeDocument', 'hasDocument']), Reason: new ProxyC({}, { get: (_, k) => k }) }),
      contextMenus: () => {
        let next = 1;
        const api = group('contextMenus', ['update', 'remove', 'removeAll'], ['onClicked']);
        const create = method('contextMenus.create');
        api.create = (options, callback) => {
          const id = options.id ?? next++;
          create({ ...options, onclick: undefined, id }, callback || (() => {}));
          return id;
        };
        return api;
      },
    };
    for (const name of granted) {
      if (name === 'declarativeNetRequestWithHostAccess') chrome.declarativeNetRequest ??= optional.declarativeNetRequest();
      else if (name === 'activeTab' || chrome[name] || !/^[a-zA-Z]+$/.test(name)) continue;
      else if (optional[name]) chrome[name] = optional[name]();
      else if (required.includes(name) && !['userScripts', 'background', 'webRequestBlocking', 'unlimitedStorage', 'clipboardRead', 'clipboardWrite', 'geolocation', 'nativeMessaging', 'declarativeNetRequestFeedback'].includes(name)) chrome[name] = missing(C, name);
    }
    return chrome;
  };
  const call = (C, op, args) => { try { return PromiseC.resolve(rpc(C, op, args)); } catch (error) { return PromiseC.reject(error); } };

  // An API the extension asked for that we do not have: events never fire, methods fail loudly.
  const missing = (C, namespace) => {
    raw(C.id, 'missing', [namespace]);
    const cache = {};
    return new ProxyC(cache, {
      get(_, key) {
        if (typeof key !== 'string' || key in cache) return cache[key];
        if (/^on[A-Z]/.test(key)) return (cache[key] = new ExtEvent(C, `${namespace}.${key}`));
        if (/^[A-Z]/.test(key)) return undefined;
        return (cache[key] = (...args) => {
          raw(C.id, 'missing', [`${namespace}.${key}`]);
          return settle(C, PromiseC.reject(new ErrorC(`chrome.${namespace}.${key} is ${MISSING_MSG}`)), splitCallback(args));
        });
      },
    });
  };

  const context = (ext, kind) => {
    let C = contexts.get(ext.id);
    if (!C) {
      C = { ext, kind, events: new Map(), ports: new Map(), lastError: undefined, listening: false };
      C.id = raw(0, 'hello', [ext.id, kind, String(W.location.href), isTop, D.title]).r;
      contexts.set(ext.id, C);
      C.chrome = makeChrome(C);
    }
    return C;
  };

  // ---- sandboxed window for content scripts -----------------------------------------------
  // Names the page adds later stay invisible to the extension, and the other way round.
  const builtin = new Set();
  for (let o = W; o; o = Object.getPrototypeOf(o)) for (const k of Reflect.ownKeys(o)) builtin.add(k);
  builtin.delete(HOOK);
  const makeSandbox = (C) => {
    if (C.sandbox) return C.sandbox;
    const bound = new Map(), wrapped = new WeakMap();
    // window.postMessage listeners compare event.source with window, which here is the sandbox.
    const wrap = (listener) => {
      if (!listener || (typeof listener !== 'function' && typeof listener !== 'object')) return listener;
      let w = wrapped.get(listener);
      if (!w) {
        w = function (event) {
          const own = event.source === W;
          if (own) defineProperty(event, 'source', { value: sandbox, configurable: true });
          try { return typeof listener === 'function' ? listener.call(sandbox, event) : listener.handleEvent(event); }
          finally { if (own) delete event.source; }
        };
        wrapped.set(listener, w);
      }
      return w;
    };
    const locals = Object.assign(Object.create(null), {
      chrome: C.chrome,
      addEventListener: (type, f, o) => W.addEventListener(type, type === 'message' ? wrap(f) : f, o),
      removeEventListener: (type, f, o) => W.removeEventListener(type, type === 'message' ? wrap(f) : f, o),
    });
    const sandbox = new ProxyC(locals, {
      has: (_, k) => k in locals || builtin.has(k),
      get(_, k) {
        if (k === Symbol.unscopables) return undefined;
        if (k in locals) return locals[k];
        if (k === 'top' || k === 'parent') return W[k] === W ? sandbox : W[k];
        if (!builtin.has(k)) return typeof k === 'string' && /^\d+$/.test(k) ? W[k] : undefined;
        const value = W[k];
        // Methods such as setTimeout need the real window as `this`; constructors do not.
        if (typeof value !== 'function' || k === 'Proxy' || Object.hasOwn(value, 'prototype')) return value;
        let entry = bound.get(k);
        if (!entry || entry.value !== value) bound.set(k, (entry = { value, f: value.bind(W) }));
        return entry.f;
      },
      set(_, k, v) {
        if (k === 'location' || k === 'name') W[k] = v;
        else if (typeof k === 'string' && k.startsWith('on') && builtin.has(k)) W[k] = k === 'onmessage' ? wrap(v) : v;
        else locals[k] = v;
        return true;
      },
    });
    for (const k of ['window', 'self', 'globalThis', 'frames']) locals[k] = sandbox;
    // Servo lacks these classes. Extensions only test nodes against them, and nothing is one.
    for (const k of ['SVGStyleElement', 'CSSContainerRule', 'CSSScopeRule', 'CSSStartingStyleRule', 'HTMLPortalElement', 'Highlight']) {
      if (!builtin.has(k)) locals[k] = class {};
    }
    return (C.sandbox = sandbox);
  };

  // ---- injection --------------------------------------------------------------------------
  const extById = (id) => EXTS.find((e) => e.id === id);
  const addCss = (key, css) => {
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(css);
    sheets.set(key, sheet);
    D.adoptedStyleSheets = [...D.adoptedStyleSheets, sheet];
  };
  const sheets = new Map();
  const whenReady = (runAt, f) => {
    if (runAt === 'document_start') return f();
    if (D.readyState !== 'loading') return later(f, 0);
    D.addEventListener('DOMContentLoaded', () => (runAt === 'document_end' ? f() : later(f, 0)), { once: true });
  };
  const runIn = (id, world, body) => {
    if (world === 'MAIN') return body.call(W, undefined, W);
    const C = context(extById(id), 'content');
    return body.call(undefined, C.chrome, makeSandbox(C));
  };
  const matches = (entry) => {
    if (!isTop && !entry.allFrames) return false;
    let url = String(W.location.href);
    if (url.startsWith('about:')) {
      if (!entry.aboutBlank) return false;
      try { url = String(W.parent.location.href); } catch { return false; }
    }
    url = url.split('#')[0];
    const any = (list) => list.some((source) => new RegExp(source).test(url));
    return any(entry.matches) && !any(entry.excludeMatches) &&
      (!entry.includeGlobs.length || any(entry.includeGlobs)) && !any(entry.excludeGlobs);
  };

  const commands = {
    msg: deliver,
    // A content script from the manifest: `body(chrome, sandbox)`.
    content(id, entry, body, css) {
      if (!matches(entry)) return;
      if (css) addCss(`${id}:${css}`, css);
      whenReady(entry.runAt, () => {
        try { runIn(id, entry.world, body); } catch (error) { W.console.error(`[${extById(id).manifest.name}]`, error); }
      });
    },
    exec(id, call, world, body) {
      const send = (value, error) => raw(0, 'execdone', [call, value === undefined ? null : value, error ?? null]);
      try { PromiseC.resolve(runIn(id, world, body)).then((v) => send(v), (e) => send(null, String(e))); }
      catch (error) { send(null, String(error)); }
    },
    renew() { D = W.document; contexts.clear(); pending.clear(); sheets.clear(); start(); },
    css: addCss,
    uncss(key) {
      const sheet = sheets.get(key);
      D.adoptedStyleSheets = [...D.adoptedStyleSheets].filter((s) => s !== sheet);
      sheets.delete(key);
    },
  };
  defineProperty(W, HOOK, {
    enumerable: false, configurable: false, writable: false,
    value: (token, command, ...args) => { if (token === TOKEN) commands[command](...args); },
  });

  // ---- pages that belong to the browser or to an extension ----------------------------------
  const start = () => {
  const { protocol, host } = new URL(W.location.href);
  if (protocol === 'oxbow:') {
    W.oxbow = (op, ...args) => { const a = raw(0, `ui.${op}`, args); if (a.e) throw new ErrorC(a.e); return a.r; };
    return;
  }
  if (isTop) raw(0, 'document', [String(W.location.href)]);
  if (protocol !== 'chrome-extension:') return;
  const ext = extById(host);
  if (!ext) return;
  const background = W.location.pathname === '/_generated_background_page.html' || W.location.pathname === ext.backgroundPage;
  const C = context(ext, background ? 'background' : 'page');
  defineProperty(W, 'chrome', { value: C.chrome, writable: true, configurable: true, enumerable: true });
  if (!background || !ext.worker) return;

  // The background "service worker" is really a hidden page, so add what a worker would have.
  const added = {
    importScripts(...urls) {
      for (const url of urls) {
        const request = new XMLHttpRequest();
        request.open('GET', new URL(url, `chrome-extension://${ext.id}/${ext.worker}`).href, false);
        request.send();
        if (request.status !== 200) throw new ErrorC(`importScripts failed: ${url}`);
        (0, eval)(`${request.responseText}\n//# sourceURL=${url}`);
      }
    },
    skipWaiting: async () => {},
    registration: { scope: `chrome-extension://${ext.id}/`, active: { state: 'activated' }, showNotification: async () => {}, addEventListener() {} },
    clients: { claim: async () => {}, matchAll: async () => [], get: async () => undefined, openWindow: async (url) => C.chrome.tabs.create({ url }) },
    ServiceWorkerGlobalScope: class ServiceWorkerGlobalScope { static [Symbol.hasInstance](x) { return x === W; } },
    WorkerGlobalScope: class WorkerGlobalScope { static [Symbol.hasInstance](x) { return x === W; } },
  };
  for (const [k, value] of Object.entries(added)) defineProperty(W, k, { value, writable: true, configurable: true });
  W.addEventListener('load', () => {
    for (const type of ['install', 'activate']) {
      const e = new Event(type);
      e.waitUntil = () => {};
      W.dispatchEvent(e);
    }
  });
  };
  start();
})();
