// The GM functions. This function's source is put in front of each script,
// so it can't use anything from outside its own body.
export function gm(token, info, values, resources, narrow, excludeRegex) {
  const url = location.href;
  const glob = (g) => new RegExp(`^${g.replace(/[.+?^${}()|[\]\\]/g, "\\$&").replace(/\*/g, ".*")}$`);
  const match = (m) => {
    if (m === "<all_urls>") return true;
    const [, scheme, host, path] = /^([^:]+):\/\/([^/]*)(\/.*)$/.exec(m) ?? [];
    if (!scheme || (scheme === "*" ? !/^https?:$/.test(location.protocol) : location.protocol !== `${scheme}:`)) return false;
    const h = location.hostname;
    const okHost = host === "*" || (host.startsWith("*.") ? h === host.slice(2) || h.endsWith(host.slice(1)) : host === h || host === location.host);
    return okHost && glob(path).test(location.pathname + location.search);
  };
  if (excludeRegex.some((r) => new RegExp(r).test(url))) return null;
  if (narrow && !(narrow.regex.some((r) => new RegExp(r).test(url)) || narrow.matches.some(match) || narrow.globs.some((g) => glob(g).test(url)))) return null;

  const api = { GM_info: info, unsafeWindow: window };
  const runtime = globalThis.chrome?.runtime;
  if (!runtime?.sendMessage) return api;

  const send = async (type, data = {}) => {
    const reply = await runtime.sendMessage({ token, type, ...data });
    if (reply?.error) throw new Error(reply.error);
    return reply?.value;
  };
  const copy = (v) => (v === undefined ? undefined : JSON.parse(JSON.stringify(v)));
  const listeners = new Map();
  const commands = new Map();
  let nextId = 0;
  let port;
  const connect = () => {
    if (port) return;
    port = runtime.connect({ name: token });
    port.onMessage.addListener((m) => {
      if (m.type === "command") commands.get(m.id)?.run();
      if (m.type === "value") change(m.key, m.value, true);
    });
    // The worker sleeps when idle; come back so commands stay listed.
    port.onDisconnect.addListener(() => {
      port = null;
      if (commands.size || listeners.size) setTimeout(listCommands, 1000);
    });
  };
  const listCommands = () => {
    connect();
    port.postMessage({ type: "commands", list: [...commands].map(([id, c]) => ({ id, title: c.title })) });
  };
  const change = (key, value, remote) => {
    const old = values[key];
    if (value === undefined) delete values[key];
    else values[key] = value;
    for (const l of listeners.values()) if (l.key === key) l.run(key, old, copy(value), remote);
  };

  api.GM_getValue = (key, fallback) => (Object.hasOwn(values, key) ? copy(values[key]) : fallback);
  api.GM_setValue = (key, value) => {
    change(key, copy(value), false);
    return send("set", { key, value: copy(value) });
  };
  api.GM_deleteValue = (key) => {
    change(key, undefined, false);
    return send("set", { key });
  };
  api.GM_listValues = () => Object.keys(values);
  api.GM_getValues = (keys) =>
    Object.fromEntries((Array.isArray(keys) ? keys.map((k) => [k]) : Object.entries(keys)).map(([k, d]) => [k, api.GM_getValue(k, d)]));
  api.GM_setValues = (all) => Object.entries(all).forEach(([k, v]) => api.GM_setValue(k, v));
  api.GM_deleteValues = (keys) => keys.forEach(api.GM_deleteValue);
  api.GM_addValueChangeListener = (key, run) => {
    listeners.set(++nextId, { key, run });
    connect();
    return nextId;
  };
  api.GM_removeValueChangeListener = (id) => listeners.delete(id);
  api.GM_addElement = (parent, tag, attributes) => {
    if (typeof parent === "string") [parent, tag, attributes] = [null, parent, tag];
    const el = document.createElement(tag);
    for (const [k, v] of Object.entries(attributes ?? {})) {
      if (k === "textContent") el.textContent = v;
      else el.setAttribute(k, v);
    }
    (parent ?? document.head ?? document.documentElement).append(el);
    return el;
  };
  api.GM_addStyle = (css) => api.GM_addElement("style", { textContent: css });
  api.GM_log = (...args) => console.log(`[${info.script.name}]`, ...args);
  api.GM_getResourceText = (name) => {
    const r = resources[name];
    return r && new TextDecoder().decode(Uint8Array.from(atob(r.base64), (c) => c.charCodeAt(0)));
  };
  api.GM_getResourceURL = (name) => resources[name] && `data:${resources[name].type};base64,${resources[name].base64}`;
  api.GM_openInTab = (to, options) => {
    const background = typeof options === "object" ? options.active === false : options === true;
    send("open", { url: new URL(to, url).href, background });
  };
  api.GM_setClipboard = (text) => navigator.clipboard.writeText(text);
  api.GM_notification = (text, title) => send("notify", typeof text === "object" ? { text: text.text, title: text.title } : { text, title });
  api.GM_registerMenuCommand = (title, run) => {
    commands.set(++nextId, { title, run });
    listCommands();
    return nextId;
  };
  api.GM_unregisterMenuCommand = (id) => {
    commands.delete(id);
    listCommands();
  };
  api.GM_xmlhttpRequest = (d) => {
    let stopped = false;
    const done = (async () => {
      let body = d.data;
      const headers = { ...d.headers };
      if (body instanceof URLSearchParams) headers["content-type"] ??= "application/x-www-form-urlencoded;charset=UTF-8";
      if (body !== undefined && body !== null && typeof body !== "string") {
        const r = new Response(body);
        const type = r.headers.get("content-type");
        if (type) headers["content-type"] ??= type;
        body = { base64: await base64(await r.blob()) };
      }
      const r = await send("fetch", {
        url: new URL(d.url, url).href, method: d.method ?? "GET", headers, body,
        anonymous: !!d.anonymous, timeout: d.timeout ?? 0,
      });
      const bytes = Uint8Array.from(atob(r.base64), (c) => c.charCodeAt(0));
      const text = () => new TextDecoder(/charset=([\w-]+)/i.exec(r.type)?.[1] ?? "utf-8").decode(bytes);
      const result = { status: r.status, statusText: r.statusText, finalUrl: r.url, responseHeaders: r.headers, readyState: 4, context: d.context };
      if (d.responseType === "arraybuffer") result.response = bytes.buffer;
      else if (d.responseType === "blob") result.response = new Blob([bytes], { type: r.type });
      else {
        result.responseText = result.response = text();
        if (d.responseType === "json") try { result.response = JSON.parse(result.responseText); } catch { result.response = null; }
        if (d.responseType === "document") result.response = new DOMParser().parseFromString(result.responseText, "text/html");
      }
      return result;
    })();
    done.then(
      (r) => {
        if (stopped) return;
        d.onreadystatechange?.(r);
        d.onload?.(r);
        d.onloadend?.(r);
      },
      (e) => {
        if (stopped) return;
        const r = { error: e.message, readyState: 4, status: 0, context: d.context };
        (e.message === "timeout" ? d.ontimeout : d.onerror)?.(r);
        d.onloadend?.(r);
      },
    );
    return { abort: () => { stopped = true; d.onabort?.(); }, done };
  };
  const base64 = (blob) => new Promise((ok) => {
    const reader = new FileReader();
    reader.onload = () => ok(reader.result.slice(reader.result.indexOf(",") + 1));
    reader.readAsDataURL(blob);
  });

  // GM.* are the same functions with promises.
  const later = (f) => async (...args) => f(...args);
  api.GM = { info };
  for (const [name, f] of Object.entries(api)) if (name.startsWith("GM_") && typeof f === "function") api.GM[name.slice(3)] = later(f);
  api.GM.getResourceUrl = api.GM.getResourceURL;
  api.GM.xmlHttpRequest = (d) => api.GM_xmlhttpRequest(d).done;
  return api;
}
