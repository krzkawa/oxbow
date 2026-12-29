//! The browser side of `chrome.*`: storage, messaging, tabs, scripting, request rules.
//!
//! Every page talks to `Api::call` through the shim in `shim.js`. An answer is `{r: value}`,
//! `{e: message}`, or `{p: id}` when the result will be sent later.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use http::HeaderMap;
use serde_json::{Map, Value, json};
use servo::{LoadStatus, WebResourceLoad, WebViewId};
use net_traits::request::Destination;
use url::Url;

use crate::browser::{Browser, Kind, Timer, View, block, change};
use crate::dnr::{Request, Rules, Verdict};
use crate::ext::{Extension, Patterns, REGISTRY, Store, find, strings, unpack, wrap};

type Reply = Result<Value, String>;
const LATER: &str = "\0later";
const NO_RECEIVER: &str = "Could not establish connection. Receiving end does not exist.";
/// How long a page request waits for an extension's blocking listener.
const BLOCKING_LIMIT: Duration = Duration::from_secs(3);

/// One extension in one document.
struct Context {
    ext: String,
    kind: String,
    view: WebViewId,
    top: bool,
    url: String,
    listens: HashMap<String, Vec<(Patterns, Vec<String>, bool)>>,
    /// Messages for a subframe, which has to come and fetch them.
    queue: Vec<Value>,
}

enum Pending {
    /// `sendMessage`: the first real answer wins.
    Message { from: u64, call: u64, left: usize },
    /// A page request held for `webRequest` listeners.
    Request { load: WebResourceLoad, left: usize, until: Instant },
    /// `executeScript`
    Script { from: u64, call: u64 },
}

struct Port {
    near: u64,
    far: Vec<u64>,
}

struct Alarm {
    ext: String,
    name: String,
    at: f64,
    period: Option<f64>,
}

struct Deferred {
    ext: String,
    from: u64,
    call: u64,
    op: String,
    args: Value,
}

pub struct Api {
    profile: PathBuf,
    next: Cell<u64>,
    contexts: RefCell<HashMap<u64, Context>>,
    pending: RefCell<HashMap<u64, Pending>>,
    ports: RefCell<HashMap<u64, Port>>,
    ready: RefCell<HashSet<String>>,
    deferred: RefCell<Vec<Deferred>>,
    /// Events for background scripts that are still starting: extension, name, arguments.
    missed: RefCell<Vec<(String, String, Value)>>,
    /// "extension/area" -> items
    storage: RefCell<Store>,
    session: RefCell<HashMap<String, Map<String, Value>>>,
    /// Browser state per extension: disabled flag, dynamic rules, granted permissions, …
    state: RefCell<Store>,
    rules: RefCell<HashMap<String, Rules>>,
    session_rules: RefCell<HashMap<String, Vec<Value>>>,
    scripts: RefCell<HashMap<String, Vec<Value>>>,
    /// Toolbar button settings: extension -> (tab or 0) -> values
    buttons: RefCell<HashMap<String, HashMap<u32, Map<String, Value>>>>,
    menus: RefCell<HashMap<String, Vec<Value>>>,
    alarms: RefCell<Vec<Alarm>>,
    /// All known extension folders, also disabled ones.
    known: RefCell<Vec<(String, PathBuf, String)>>,
    blocked: RefCell<HashMap<u32, u64>>,
    missing: RefCell<HashSet<String>>,
    badge_dirty: Cell<bool>,
}

fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

impl Api {
    pub fn new(profile: &Path) -> Self {
        Self {
            profile: profile.to_owned(),
            next: Cell::new(1),
            contexts: Default::default(),
            pending: Default::default(),
            ports: Default::default(),
            ready: Default::default(),
            deferred: Default::default(),
            missed: Default::default(),
            storage: RefCell::new(Store::open(profile.join("extension-storage.json"))),
            session: Default::default(),
            state: RefCell::new(Store::open(profile.join("extension-state.json"))),
            rules: Default::default(),
            session_rules: Default::default(),
            scripts: Default::default(),
            buttons: Default::default(),
            menus: Default::default(),
            alarms: Default::default(),
            known: Default::default(),
            blocked: Default::default(),
            missing: Default::default(),
            badge_dirty: Cell::new(false),
        }
    }

    fn id(&self) -> u64 {
        self.next.replace(self.next.get() + 1)
    }

    fn state_get(&self, ext: &str, key: &str) -> Value {
        self.state.borrow().data.get(ext).and_then(|m| m.get(key)).cloned().unwrap_or(Value::Null)
    }

    fn state_set(&self, ext: &str, key: &str, value: Value) {
        let mut state = self.state.borrow_mut();
        state.data.entry(ext.into()).or_default().insert(key.into(), value);
        state.save();
    }

    // ---- installing ------------------------------------------------------------------------

    /// Adds an extension from a folder, `.crx` or `.zip`. Returns its id.
    pub fn add(&self, path: &Path) -> Result<String, String> {
        let dir = if path.is_file() { unpack(path, &self.profile.join("extensions"))? } else { path.to_owned() };
        let extension = Extension::load(&dir)?;
        let id = extension.id.clone();
        let name = extension.name().to_owned();
        println!("extension {name} ({id}) from {}", extension.dir.display());
        self.known.borrow_mut().retain(|(known, ..)| *known != id);
        self.known.borrow_mut().push((id.clone(), extension.dir.clone(), name));
        REGISTRY.write().unwrap().retain(|e| e.id != id);
        if self.state_get(&id, "disabled") != true {
            let scripts = strings_or_values(&self.state_get(&id, "scripts"));
            self.scripts.borrow_mut().insert(id.clone(), scripts);
            self.compile_rules(&extension);
            REGISTRY.write().unwrap().push(Arc::new(extension));
        }
        Ok(id)
    }

    fn enabled_rulesets(&self, extension: &Extension) -> Vec<String> {
        let saved = self.state_get(&extension.id, "rulesets");
        if saved.is_array() {
            return strings(&saved);
        }
        let list = extension.manifest["declarative_net_request"]["rule_resources"].as_array();
        list.into_iter().flatten().filter(|r| r["enabled"] == true).filter_map(|r| r["id"].as_str()).map(str::to_owned).collect()
    }

    fn compile_rules(&self, extension: &Extension) {
        let mut rules = Rules::default();
        let enabled = self.enabled_rulesets(extension);
        let list = extension.manifest["declarative_net_request"]["rule_resources"].as_array();
        for resource in list.into_iter().flatten().filter(|r| r["id"].as_str().is_some_and(|id| enabled.iter().any(|e| e == id))) {
            let text = extension.read_text(resource["path"].as_str().unwrap_or(""));
            match text.and_then(|t| serde_json::from_str::<Vec<Value>>(&t).map_err(|e| e.to_string())) {
                Ok(list) => rules.add(&list),
                Err(error) => eprintln!("[{}] rules skipped: {error}", extension.name()),
            }
        }
        rules.add(&strings_or_values(&self.state_get(&extension.id, "dynamicRules")));
        rules.add(self.session_rules.borrow().get(&extension.id).map_or(&[], |v| v));
        if rules.len() > 0 {
            println!("[{}] {} request rules", extension.name(), rules.len());
        }
        self.rules.borrow_mut().insert(extension.id.clone(), rules);
    }

    pub fn registered_scripts(&self, ext: &str) -> Vec<Value> {
        self.scripts.borrow().get(ext).cloned().unwrap_or_default()
    }

    fn set_enabled(&self, browser: &Browser, id: &str, on: bool) {
        self.state_set(id, "disabled", json!(!on));
        let dir = self.known.borrow().iter().find(|(known, ..)| known == id).map(|(_, dir, _)| dir.clone());
        browser.stop_extension(id);
        self.ready.borrow_mut().remove(id);
        self.alarms.borrow_mut().retain(|a| a.ext != id);
        self.menus.borrow_mut().remove(id);
        self.buttons.borrow_mut().remove(id);
        REGISTRY.write().unwrap().retain(|e| e.id != id);
        if let (true, Some(dir)) = (on, dir)
            && let Err(error) = self.add(&dir)
        {
            eprintln!("extension not loaded: {error}");
        }
        browser.refresh_content();
        if let Some(extension) = find(id) {
            browser.start_background(&extension);
        }
        browser.update_toolbar();
    }

    // ---- sending to pages --------------------------------------------------------------------

    fn deliver(&self, browser: &Browser, to: u64, mut message: Value) {
        let mut contexts = self.contexts.borrow_mut();
        let Some(context) = contexts.get_mut(&to) else { return };
        message["ctx"] = json!(to);
        if context.top {
            browser.send(context.view, &format!("'msg', {message}"));
        } else {
            context.queue.push(message);
        }
    }

    fn finish(&self, browser: &Browser, to: u64, call: u64, result: Reply) {
        let message = match result {
            Ok(value) => json!({ "t": "result", "p": call, "r": value }),
            Err(error) => json!({ "t": "result", "p": call, "e": error }),
        };
        self.deliver(browser, to, message);
    }

    fn listeners(&self, ext: Option<&str>, name: &str) -> Vec<u64> {
        let contexts = self.contexts.borrow();
        let mut ids: Vec<u64> = contexts.iter()
            .filter(|(_, c)| ext.is_none_or(|e| c.ext == e) && c.listens.contains_key(name))
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Fires an event in every extension that listens.
    pub fn event(&self, browser: &Browser, name: &str, args: Value) {
        let extensions: Vec<_> = REGISTRY.read().unwrap().clone();
        for extension in extensions {
            // A background script that is still starting gets what it missed, as in Chrome.
            if extension.background_page().is_some() && !self.ready.borrow().contains(&extension.id) {
                self.missed.borrow_mut().push((extension.id.clone(), name.to_owned(), args.clone()));
            } else {
                self.event_to(browser, &extension.id, name, args.clone());
            }
        }
    }

    pub fn event_to(&self, browser: &Browser, ext: &str, name: &str, args: Value) {
        for to in self.listeners(Some(ext), name) {
            self.deliver(browser, to, json!({ "t": "event", "name": name, "args": args }));
        }
    }

    // ---- lifetime of pages -------------------------------------------------------------------

    /// Forgets every context in a view: it was closed, or it loaded another page.
    pub fn view_closed(&self, browser: &Browser, view: WebViewId) {
        let gone: Vec<u64> = self.contexts.borrow().iter().filter(|(_, c)| c.view == view).map(|(id, _)| *id).collect();
        for id in gone {
            self.contexts.borrow_mut().remove(&id);
            let mut closed = Vec::new();
            self.ports.borrow_mut().retain(|port, p| {
                if p.near == id {
                    closed.extend(p.far.iter().map(|to| (*to, *port)));
                    return false;
                }
                let before = p.far.len();
                p.far.retain(|f| *f != id);
                if p.far.is_empty() && before > 0 {
                    closed.push((p.near, *port));
                    return false;
                }
                true
            });
            for (to, port) in closed {
                self.deliver(browser, to, json!({ "t": "portclosed", "port": port }));
            }
        }
    }

    pub fn background_ready(&self, browser: &Browser, ext: &str) {
        if !self.ready.borrow_mut().insert(ext.into()) {
            return;
        }
        let Some(extension) = find(ext) else { return };
        let version = extension.manifest["version"].clone();
        let previous = self.state_get(ext, "version");
        if previous != version {
            let details = if previous.is_null() { json!({ "reason": "install" }) } else { json!({ "reason": "update", "previousVersion": previous }) };
            self.state_set(ext, "version", version);
            self.event_to(browser, ext, "runtime.onInstalled", json!([details]));
        }
        self.event_to(browser, ext, "runtime.onStartup", json!([]));
        let missed: Vec<_> = self.missed.borrow_mut().extract_if(.., |(id, ..)| id == ext).collect();
        for (_, name, args) in missed {
            self.event_to(browser, ext, &name, args);
        }
        let waiting: Vec<Deferred> = self.deferred.borrow_mut().extract_if(.., |d| d.ext == ext).collect();
        for d in waiting {
            let result = match d.op.as_str() {
                "runtime.sendMessage" => self.send_message(browser, d.from, d.call, ext, &d.args),
                _ => self.connect(browser, d.from, d.call, self.runtime_targets(d.from, ext, "runtime.onConnect"), &d.args).map(|_| ()),
            };
            if let Err(error) = result {
                if d.op == "runtime.sendMessage" {
                    self.finish(browser, d.from, d.call, Err(error));
                } else {
                    self.deliver(browser, d.from, json!({ "t": "portclosed", "port": d.call }));
                }
            }
        }
    }

    pub fn tab_status(&self, browser: &Browser, tab: u32, status: LoadStatus) {
        let info = browser.tab_json(tab);
        let details = json!([{
            "tabId": tab, "frameId": 0, "parentFrameId": -1, "url": info["url"], "timeStamp": now_ms(),
            "frameType": "outermost_frame", "documentLifecycle": "active",
        }]);
        match status {
            LoadStatus::Started => {
                self.blocked.borrow_mut().remove(&tab);
                self.event(browser, "tabs.onUpdated", json!([tab, { "status": "loading", "url": info["url"] }, info]));
            },
            LoadStatus::Complete => {
                self.event(browser, "webNavigation.onDOMContentLoaded", details.clone());
                self.event(browser, "webNavigation.onCompleted", details);
                self.event(browser, "tabs.onUpdated", json!([tab, { "status": "complete" }, info]));
            },
            _ => {},
        }
    }

    pub fn blocked(&self, tab: u32) -> u64 {
        self.blocked.borrow().get(&tab).copied().unwrap_or(0)
    }

    // ---- network ---------------------------------------------------------------------------

    /// Decides about one request: rules first, then `webRequest` listeners.
    pub fn request(&self, browser: &Browser, view: &View, load: WebResourceLoad) {
        let Kind::Tab(tab) = view.kind else { return };
        let request = load.request();
        let url = request.url.clone().into_url();
        if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") {
            return;
        }
        let kind = match request.destination {
            Destination::Document => "main_frame",
            Destination::IFrame | Destination::Frame => "sub_frame",
            Destination::Style | Destination::Xslt => "stylesheet",
            Destination::Script | Destination::Worker | Destination::SharedWorker | Destination::ServiceWorker
            | Destination::AudioWorklet | Destination::PaintWorklet => "script",
            Destination::Image => "image",
            Destination::Font => "font",
            Destination::Object | Destination::Embed => "object",
            Destination::Audio | Destination::Video | Destination::Track => "media",
            Destination::Report => "csp_report",
            _ if matches!(url.scheme(), "ws" | "wss") => "websocket",
            Destination::None | Destination::Json | Destination::Text => "xmlhttprequest",
            _ => "other",
        };
        let page = if kind == "main_frame" { None } else { view.url.borrow().clone() };
        let initiator = page.as_ref().and_then(|p| p.host_str());
        let query = Request { url: &url, initiator, kind, method: request.method.as_str(), tab: tab.into() };

        let mut decision: Option<Verdict> = None;
        for (ext, rules) in self.rules.borrow().iter() {
            // A block by any extension wins.
            match rules.check(&query) {
                Some((rule, Verdict::Block)) => {
                    if browser.options.verbose { println!("[blocked] {kind} {url} by {}", rules.describe(rule, &url)); }
                    decision = Some(Verdict::Block);
                    break;
                },
                Some((_, Verdict::Redirect(mut to))) => {
                    if to.host_str() == Some("self") && to.scheme() == "chrome-extension" {
                        let _ = to.set_host(Some(ext));
                    }
                    decision = Some(Verdict::Redirect(to));
                },
                _ => {},
            }
        }
        match decision {
            Some(Verdict::Block) => {
                self.count_blocked(browser, tab);
                return block(load);
            },
            Some(Verdict::Redirect(to)) => return change(load, Some(to), HeaderMap::new()),
            _ => {},
        }

        let mut asked = Vec::new();
        for (id, context) in self.contexts.borrow().iter() {
            let Some(filters) = context.listens.get("webRequest.onBeforeRequest") else { continue };
            let hit = filters.iter().filter(|(patterns, kinds, _)| patterns.matches(&url) && (kinds.is_empty() || kinds.iter().any(|k| k == kind)));
            let (mut any, mut blocking) = (false, false);
            for (.., b) in hit { any = true; blocking |= b; }
            if any { asked.push((*id, blocking)); }
        }
        if asked.is_empty() {
            return;
        }
        let call = self.id();
        let details = json!({
            "requestId": call.to_string(), "url": url, "method": request.method.as_str(), "type": kind, "tabId": tab,
            "frameId": 0, "parentFrameId": -1, "timeStamp": now_ms(),
            "initiator": page.as_ref().map(|p| p.origin().ascii_serialization()), "documentUrl": page,
        });
        let left = asked.iter().filter(|(_, blocking)| *blocking).count();
        if left > 0 {
            self.pending.borrow_mut().insert(call, Pending::Request { load, left, until: Instant::now() + BLOCKING_LIMIT });
            browser.after(BLOCKING_LIMIT + Duration::from_millis(10), Timer::Api);
        }
        for (to, blocking) in asked {
            let mut message = json!({ "t": "event", "name": "webRequest.onBeforeRequest", "args": [details] });
            if blocking { message["reply"] = json!(call); }
            self.deliver(browser, to, message);
        }
    }

    fn count_blocked(&self, browser: &Browser, tab: u32) {
        *self.blocked.borrow_mut().entry(tab).or_default() += 1;
        // Pages can have hundreds of blocked requests; redraw the count a few times a second.
        if !self.badge_dirty.replace(true) {
            browser.after(Duration::from_millis(250), Timer::Api);
        }
    }

    fn request_answer(&self, browser: &Browser, load: WebResourceLoad, answer: &Value) {
        if answer["cancel"] == true {
            if let Some(Kind::Tab(tab)) = browser.active_view().map(|v| v.kind.clone()) {
                self.count_blocked(browser, tab);
            }
            block(load);
        } else if let Some(to) = answer["redirectUrl"].as_str().and_then(|u| Url::parse(u).ok()) {
            change(load, Some(to), HeaderMap::new());
        }
        // Otherwise dropping `load` lets the request go on.
    }

    // ---- toolbar buttons, menus, alarms ------------------------------------------------------

    fn button_value(&self, ext: &str, tab: u32, key: &str) -> Value {
        let buttons = self.buttons.borrow();
        let Some(values) = buttons.get(ext) else { return Value::Null };
        [tab, 0].iter().find_map(|t| values.get(t).and_then(|m| m.get(key))).cloned().unwrap_or(Value::Null)
    }

    pub fn button(&self, extension: &Extension, tab: u32) -> Value {
        let value = |key| self.button_value(&extension.id, tab, key);
        let icon = value("icon").as_str().map(str::to_owned).or_else(|| extension.icon().map(|path| {
            format!("chrome-extension://{}/{}", extension.id, path.trim_start_matches('/'))
        }));
        // The toolbar page is not allowed to read extension files, so icons go in as data.
        let icon = icon.and_then(|url| if url.starts_with("data:") { Some(url) } else {
            let path = extension.path(Url::parse(&url).ok()?.path())?;
            Some(data_url(crate::ext::mime(&path), &fs::read(path).ok()?))
        });
        let title = value("title").as_str().or(extension.action()["default_title"].as_str()).unwrap_or(extension.name()).to_owned();
        json!({
            "id": extension.id, "title": title, "icon": icon, "badge": value("badge"),
            "badgeColor": value("badgeColor"), "disabled": value("disabled") == true,
        })
    }

    fn clicked(&self, browser: &Browser, ext: &str) {
        let Some(extension) = find(ext) else { return };
        let tab = browser.active.get();
        let popup = self.button_value(ext, tab, "popup");
        let popup = popup.as_str().or(extension.action()["default_popup"].as_str()).unwrap_or("").to_owned();
        if !popup.is_empty() {
            let open = browser.find(&Kind::Popup(ext.into())).is_some();
            browser.close_popups();
            if !open {
                browser.open_popup(ext, &popup);
            }
            return;
        }
        self.event_to(browser, ext, "action.onClicked", json!([browser.tab_json(tab)]));
    }

    pub fn menu_items(&self, link: bool, image: bool, page: Option<&Url>) -> Vec<Value> {
        let mut out = Vec::new();
        for (ext, items) in self.menus.borrow().iter() {
            let mut rows: Vec<Value> = items.iter().filter(|item| {
                let contexts = strings(&item["contexts"]);
                let wanted = |c: &str| contexts.iter().any(|x| x == c || x == "all");
                let fits = (contexts.is_empty() && !link && !image) || wanted("page") && !link && !image || wanted("link") && link || wanted("image") && image || wanted("all");
                let patterns = strings(&item["documentUrlPatterns"]);
                fits && item["visible"] != false && item["type"] != "separator" && (patterns.is_empty() || page.is_some_and(|p| Patterns::new(&patterns).matches(p)))
            }).map(|item| json!({
                "id": { "ext": ext, "id": item["id"] }, "label": item["title"], "disabled": item["enabled"] == false,
            })).collect();
            if !rows.is_empty() {
                out.push(json!({ "separator": true }));
                out.append(&mut rows);
            }
        }
        out
    }

    /// Runs alarms that are due and lets go of requests nobody answered.
    pub fn tick(&self, browser: &Browser) {
        if self.badge_dirty.replace(false) {
            browser.update_toolbar();
        }
        let now = now_ms();
        let mut due = Vec::new();
        self.alarms.borrow_mut().retain_mut(|alarm| {
            if alarm.at > now { return true; }
            due.push((alarm.ext.clone(), json!([{ "name": alarm.name, "scheduledTime": alarm.at, "periodInMinutes": alarm.period }])));
            match alarm.period {
                Some(minutes) => { alarm.at = now + minutes * 60_000.0; true },
                None => false,
            }
        });
        for (ext, args) in due {
            self.event_to(browser, &ext, "alarms.onAlarm", args);
        }
        let next = self.alarms.borrow().iter().map(|a| a.at).fold(f64::INFINITY, f64::min);
        if next.is_finite() {
            browser.after(Duration::from_secs_f64(((next - now) / 1000.0).clamp(0.05, 3600.0)), Timer::Api);
        }
        let instant = Instant::now();
        self.pending.borrow_mut().retain(|_, p| !matches!(p, Pending::Request { until, .. } if *until <= instant));
    }

    // ---- messaging -------------------------------------------------------------------------

    fn sender(&self, browser: &Browser, from: u64) -> Value {
        let contexts = self.contexts.borrow();
        let Some(context) = contexts.get(&from) else { return Value::Null };
        let origin = Url::parse(&context.url).map(|u| servo::ServoUrl::from_url(u).origin().ascii_serialization().into_owned()).unwrap_or_default();
        let mut sender = json!({ "id": context.ext, "url": context.url, "origin": origin });
        if let Some(Kind::Tab(tab)) = browser.view(context.view).map(|v| v.kind.clone()) {
            sender["tab"] = browser.tab_json(tab);
            sender["frameId"] = json!(if context.top { 0 } else { from });
            sender["documentLifecycle"] = json!("active");
        }
        sender
    }

    /// Pages of the extension itself (never content scripts) that listen for `event`.
    fn runtime_targets(&self, from: u64, ext: &str, event: &str) -> Vec<u64> {
        let contexts = self.contexts.borrow();
        self.listeners(Some(ext), event).into_iter().filter(|id| *id != from && contexts[id].kind != "content").collect()
    }

    fn tab_targets(&self, browser: &Browser, ext: &str, tab: &Value, frame: &Value, event: &str) -> Vec<u64> {
        let Some(view) = tab.as_u64().and_then(|t| browser.find(&Kind::Tab(t as u32))) else { return vec![] };
        let contexts = self.contexts.borrow();
        self.listeners(Some(ext), event).into_iter().filter(|id| {
            let context = &contexts[id];
            context.view == view.webview.id() && match frame.as_u64() { None => true, Some(0) => context.top, Some(f) => f == *id }
        }).collect()
    }

    fn post(&self, browser: &Browser, from: u64, call: u64, to: Vec<u64>, message: &Value) -> Result<(), String> {
        if to.is_empty() {
            return Err(NO_RECEIVER.into());
        }
        let sender = self.sender(browser, from);
        let reply = self.id();
        self.pending.borrow_mut().insert(reply, Pending::Message { from, call, left: to.len() });
        for target in to {
            self.deliver(browser, target, json!({ "t": "event", "name": "runtime.onMessage", "args": [message, sender], "reply": reply }));
        }
        Ok(())
    }

    fn send_message(&self, browser: &Browser, from: u64, call: u64, ext: &str, args: &Value) -> Result<(), String> {
        self.post(browser, from, call, self.runtime_targets(from, ext, "runtime.onMessage"), &args[0])
    }

    fn connect(&self, browser: &Browser, from: u64, port: u64, to: Vec<u64>, info: &Value) -> Reply {
        if to.is_empty() {
            return Err(NO_RECEIVER.into());
        }
        let sender = self.sender(browser, from);
        let name = info["name"].as_str().unwrap_or("");
        self.ports.borrow_mut().insert(port, Port { near: from, far: to.clone() });
        for target in to {
            self.deliver(browser, target, json!({ "t": "event", "name": "runtime.onConnect", "args": [port, name, sender] }));
        }
        Ok(json!(port))
    }

    fn port_ends(&self, port: u64, from: u64) -> Vec<u64> {
        self.ports.borrow().get(&port).map(|p| if p.near == from { p.far.clone() } else { vec![p.near] }).unwrap_or_default()
    }

    fn answered(&self, browser: &Browser, args: &Value) {
        let Some(reply) = args[0].as_u64() else { return };
        let answered = args[1] == true;
        let Some(pending) = self.pending.borrow_mut().remove(&reply) else { return };
        match pending {
            Pending::Message { from, call, left } => {
                if answered || left <= 1 {
                    self.finish(browser, from, call, Ok(args[2].clone()));
                } else {
                    self.pending.borrow_mut().insert(reply, Pending::Message { from, call, left: left - 1 });
                }
            },
            Pending::Request { load, left, until } => {
                let decided = args[2]["cancel"] == true || args[2]["redirectUrl"].is_string();
                if decided || left <= 1 {
                    self.request_answer(browser, load, &args[2]);
                } else {
                    self.pending.borrow_mut().insert(reply, Pending::Request { load, left: left - 1, until });
                }
            },
            script => { self.pending.borrow_mut().insert(reply, script); },
        }
    }

    // ---- calls from pages --------------------------------------------------------------------

    pub fn call(&self, browser: &Browser, view: &View, call: Value) -> Value {
        let op = call["op"].as_str().unwrap_or("");
        if std::env::var_os("OXBOW_TRACE").is_some() { eprintln!("call {:?} {}", view.kind, call.to_string().chars().take(200).collect::<String>()); }
        let args = &call["args"];
        let result = if let Some(op) = op.strip_prefix("ui.") {
            // Only the shim on an oxbow:// page can send these, but check anyway.
            let own = view.url.borrow().as_ref().is_some_and(|u| u.scheme() == "oxbow");
            if own { self.ui(browser, op, args) } else { Err("Not allowed".into()) }
        } else {
            let from = call["ctx"].as_u64().unwrap_or(0);
            let ext = self.contexts.borrow().get(&from).map(|c| c.ext.clone());
            match (ext, from) {
                (_, 0) => self.page_call(browser, view, op, args),
                (None, _) => Err("Extension context invalidated.".into()),
                (Some(ext), from) => {
                    let id = self.id();
                    match find(&ext) {
                        Some(extension) => match self.ext_call(browser, view, &extension, from, id, op, args) {
                            Err(e) if e == LATER => return json!({ "p": id }),
                            other => other,
                        },
                        None => Err("Extension context invalidated.".into()),
                    }
                },
            }
        };
        match result {
            Ok(value) => json!({ "r": value }),
            Err(error) => json!({ "e": error }),
        }
    }

    fn page_call(&self, browser: &Browser, view: &View, op: &str, args: &Value) -> Reply {
        match op {
            // The shim starts in a new top document: whatever was in this view is gone.
            "document" => {
                self.view_closed(browser, view.webview.id());
                if let Kind::Tab(tab) = view.kind {
                    for name in ["webNavigation.onBeforeNavigate", "webNavigation.onCommitted"] {
                        self.event(browser, name, json!([{
                            "tabId": tab, "frameId": 0, "parentFrameId": -1, "url": args[0], "timeStamp": now_ms(),
                            "transitionType": "link", "transitionQualifiers": [], "frameType": "outermost_frame",
                        }]));
                    }
                }
                Ok(Value::Null)
            },
            "hello" => {
                let id = self.id();
                self.contexts.borrow_mut().insert(id, Context {
                    ext: args[0].as_str().unwrap_or("").into(),
                    kind: args[1].as_str().unwrap_or("").into(),
                    url: args[2].as_str().unwrap_or("").into(),
                    top: args[3] == true,
                    view: view.webview.id(),
                    listens: Default::default(),
                    queue: vec![],
                });
                Ok(json!(id))
            },
            "execdone" => {
                let id = args[0].as_u64().unwrap_or(0);
                if let Some(Pending::Script { from, call }) = self.pending.borrow_mut().remove(&id) {
                    let mut result = json!({ "frameId": 0, "documentId": "", "result": args[1] });
                    if args[2].is_string() { result["error"] = args[2].clone(); }
                    let result = if args[2].is_string() && args[1].is_null() { Err(args[2].as_str().unwrap().into()) } else { Ok(json!([result])) };
                    self.finish(browser, from, call, result);
                }
                Ok(Value::Null)
            },
            _ => Err(format!("Unknown call {op}")),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn ext_call(&self, browser: &Browser, view: &View, ext: &Extension, from: u64, call: u64, op: &str, args: &Value) -> Reply {
        let id = ext.id.as_str();
        let later = || Err::<Value, String>(LATER.into());
        let own_page = self.contexts.borrow().get(&from).is_some_and(|c| c.kind != "content");
        if let Some((area, op)) = op.strip_prefix("storage.").and_then(|r| r.split_once('.')) {
            return self.storage(browser, id, area, op, args);
        }
        // What a content script may do.
        match op {
            "poll" => return Ok(json!(self.contexts.borrow_mut().get_mut(&from).map(|c| std::mem::take(&mut c.queue)))),
            "listen" => {
                let name = args[0].as_str().unwrap_or("").to_owned();
                let filter = &args[1];
                let entry = (Patterns::new(&strings(&filter["urls"])), strings(&filter["types"]), strings(&args[2]).iter().any(|x| x == "blocking"));
                if let Some(context) = self.contexts.borrow_mut().get_mut(&from) {
                    context.listens.entry(name).or_default().push(entry);
                }
                return Ok(Value::Null);
            },
            "unlisten" => {
                if let Some(context) = self.contexts.borrow_mut().get_mut(&from) {
                    context.listens.remove(args[0].as_str().unwrap_or(""));
                }
                return Ok(Value::Null);
            },
            "reply" => { self.answered(browser, args); return Ok(Value::Null) },
            "missing" => {
                let what = format!("{}: chrome.{}", ext.name(), args[0].as_str().unwrap_or("?"));
                if self.missing.borrow_mut().insert(what.clone()) {
                    println!("[missing] {what}");
                }
                return Ok(Value::Null);
            },
            "runtime.sendMessage" | "runtime.connect" => {
                let target = args[1].as_str().filter(|_| op == "runtime.sendMessage").unwrap_or(id);
                if target != id {
                    return Err(NO_RECEIVER.into());
                }
                let message = op == "runtime.sendMessage";
                // The background script may still be starting; Chrome waits for it too.
                if ext.background_page().is_some() && !self.ready.borrow().contains(id) {
                    let args = if message { args.clone() } else { args[0].clone() };
                    self.deferred.borrow_mut().push(Deferred { ext: id.into(), from, call, op: op.into(), args });
                    return if message { later() } else { Ok(json!(call)) };
                }
                if message {
                    self.send_message(browser, from, call, id, args)?;
                    return later();
                }
                return self.connect(browser, from, call, self.runtime_targets(from, id, "runtime.onConnect"), &args[0]);
            },
            "port.post" => {
                let port = args[0].as_u64().unwrap_or(0);
                for to in self.port_ends(port, from) {
                    self.deliver(browser, to, json!({ "t": "port", "port": port, "message": args[1] }));
                }
                return Ok(Value::Null);
            },
            "port.close" => {
                let port = args[0].as_u64().unwrap_or(0);
                let ends = self.port_ends(port, from);
                self.ports.borrow_mut().remove(&port);
                for to in ends {
                    self.deliver(browser, to, json!({ "t": "portclosed", "port": port }));
                }
                return Ok(Value::Null);
            },
            _ if !own_page => return Err(format!("chrome.{op} is not available to content scripts")),
            _ => {},
        }

        let active = browser.active.get();
        let tab_of = |v: &Value| v.as_u64().map_or(active, |t| t as u32);
        let sees = |tab: &Value| ext.has_permission("tabs") || tab["url"].as_str().and_then(|u| Url::parse(u).ok()).is_some_and(|u| ext.hosts.matches(&u))
            // activeTab: we do not track clicks, so the current tab counts while the extension's popup is open.
            || (ext.has_permission("activeTab") && tab["active"] == true && browser.find(&Kind::Popup(id.into())).is_some());
        let show = |mut tab: Value| {
            if tab.is_object() && !sees(&tab) {
                let map = tab.as_object_mut().unwrap();
                map.remove("url");
                map.remove("title");
            }
            tab
        };
        let window = || json!({ "id": 1, "focused": true, "top": 0, "left": 0, "width": browser.window.inner_size().width, "height": browser.window.inner_size().height, "incognito": false, "type": "normal", "state": "normal", "alwaysOnTop": false });

        match op {
            "runtime.reload" => { self.set_enabled(browser, id, true); Ok(Value::Null) },
            "runtime.openOptionsPage" => {
                let page = ext.manifest["options_ui"]["page"].as_str().or(ext.manifest["options_page"].as_str()).ok_or("Could not create an options page.")?;
                browser.new_tab(extension_url(id, page)?, true);
                Ok(Value::Null)
            },
            "runtime.getPlatformInfo" => {
                let os = match std::env::consts::OS { "macos" => "mac", "windows" => "win", "android" => "android", _ => "linux" };
                let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x86-64" };
                Ok(json!({ "os": os, "arch": arch, "nacl_arch": arch }))
            },
            "runtime.setUninstallURL" => Ok(Value::Null),
            "runtime.requestUpdateCheck" => Ok(json!({ "status": "no_update" })),
            "runtime.getContexts" => {
                let wanted = strings(&args[0]["contextTypes"]);
                let list: Vec<Value> = self.contexts.borrow().iter().filter(|(_, c)| c.ext == id && c.kind != "content").filter_map(|(n, c)| {
                    let kind = match browser.view(c.view)?.kind { Kind::Background(_) => "BACKGROUND", Kind::Popup(_) => "POPUP", Kind::Offscreen(_) => "OFFSCREEN_DOCUMENT", _ => "TAB" };
                    (wanted.is_empty() || wanted.iter().any(|w| w == kind)).then(|| json!({ "contextId": n.to_string(), "contextType": kind, "documentUrl": c.url, "tabId": -1, "windowId": -1, "frameId": 0, "incognito": false }))
                }).collect();
                Ok(json!(list))
            },

            "tabs.query" => {
                let query = &args[0];
                let patterns = match &query["url"] { Value::String(s) => Some(vec![s.clone()]), Value::Array(_) => Some(strings(&query["url"])), _ => None };
                let patterns = patterns.map(|p| Patterns::new(&p));
                let tabs: Vec<Value> = browser.tabs.borrow().iter().map(|t| browser.tab_json(*t)).filter(|tab| {
                    ["active", "highlighted", "status", "index", "pinned", "audible", "discarded"].iter().all(|k| query[*k].is_null() || query[*k] == tab[*k])
                        && patterns.as_ref().is_none_or(|p| tab["url"].as_str().and_then(|u| Url::parse(u).ok()).is_some_and(|u| p.matches(&u)))
                }).map(show).collect();
                Ok(json!(tabs))
            },
            "tabs.get" => {
                let tab = browser.tab_json(args[0].as_u64().unwrap_or(0) as u32);
                if tab.is_null() { Err(format!("No tab with id: {}.", args[0])) } else { Ok(show(tab)) }
            },
            "tabs.getCurrent" => Ok(if let Kind::Tab(t) = view.kind { browser.tab_json(t) } else { Value::Null }),
            "tabs.create" => {
                let url = match args[0]["url"].as_str() { Some(u) => extension_url(id, u)?, None => Url::parse(crate::browser::NEW_TAB).unwrap() };
                Ok(browser.tab_json(browser.new_tab(url, args[0]["active"] != false)))
            },
            "windows.create" => {
                // One window only: open a tab instead.
                let url = args[0]["url"].as_str().or(args[0]["url"][0].as_str()).unwrap_or(crate::browser::NEW_TAB);
                browser.new_tab(extension_url(id, url)?, true);
                Ok(window())
            },
            "tabs.update" => {
                let (tab, change) = if args[0].is_object() { (active, &args[0]) } else { (tab_of(&args[0]), &args[1]) };
                let view = browser.find(&Kind::Tab(tab)).ok_or_else(|| format!("No tab with id: {tab}."))?;
                if let Some(url) = change["url"].as_str() { view.webview.load(extension_url(id, url)?); }
                if change["active"] == true || change["highlighted"] == true { browser.activate(tab); }
                Ok(show(browser.tab_json(tab)))
            },
            "tabs.duplicate" => {
                let url = browser.find(&Kind::Tab(tab_of(&args[0]))).and_then(|v| v.url.borrow().clone()).ok_or("No tab")?;
                Ok(browser.tab_json(browser.new_tab(url, true)))
            },
            "tabs.remove" => {
                let tabs = if let Some(list) = args[0].as_array() { list.clone() } else { vec![args[0].clone()] };
                tabs.iter().filter_map(Value::as_u64).for_each(|t| browser.close_tab(t as u32));
                Ok(Value::Null)
            },
            "tabs.reload" | "tabs.goBack" | "tabs.goForward" => {
                let view = browser.find(&Kind::Tab(tab_of(&args[0]))).ok_or("No such tab")?;
                match op {
                    "tabs.reload" => view.webview.reload(),
                    "tabs.goBack" => { view.webview.go_back(1); },
                    _ => { view.webview.go_forward(1); },
                }
                Ok(Value::Null)
            },
            "tabs.getZoom" => Ok(json!(browser.find(&Kind::Tab(tab_of(&args[0]))).ok_or("No such tab")?.webview.page_zoom())),
            "tabs.setZoom" => {
                let (tab, zoom) = if args[1].is_null() { (active, &args[0]) } else { (tab_of(&args[0]), &args[1]) };
                browser.find(&Kind::Tab(tab)).ok_or("No such tab")?.webview.set_page_zoom(zoom.as_f64().unwrap_or(1.0) as f32);
                Ok(Value::Null)
            },
            "tabs.captureVisibleTab" => {
                if !sees(&browser.tab_json(active)) {
                    return Err("Either the '<all_urls>' or 'activeTab' permission is required.".into());
                }
                let view = browser.active_view().ok_or("No active tab")?;
                let handle = browser.handle();
                view.webview.take_screenshot(None, move |image| {
                    let Some(browser) = handle.upgrade() else { return };
                    let result = image.map_err(|e| format!("{e:?}")).and_then(|image| {
                        let mut png = std::io::Cursor::new(Vec::new());
                        image.write_to(&mut png, image::ImageFormat::Png).map_err(|e| e.to_string())?;
                        Ok(json!(data_url("image/png", png.get_ref())))
                    });
                    browser.api.finish(&browser, from, call, result);
                });
                later()
            },
            "tabs.sendMessage" => {
                let frame = &args[2]["frameId"];
                self.post(browser, from, call, self.tab_targets(browser, id, &args[0], frame, "runtime.onMessage"), &args[1])?;
                later()
            },
            "tabs.connect" => {
                let to = self.tab_targets(browser, id, &args[0], &args[1]["frameId"], "runtime.onConnect");
                self.connect(browser, from, call, to, &args[1])
            },

            "windows.getCurrent" | "windows.getLastFocused" | "windows.get" | "windows.update" | "windows.getAll" => {
                let mut value = window();
                let options = args.as_array().and_then(|a| a.iter().rev().find(|v| v.is_object())).cloned().unwrap_or_default();
                if options["populate"] == true {
                    value["tabs"] = browser.tabs.borrow().iter().map(|t| show(browser.tab_json(*t))).collect();
                }
                Ok(if op == "windows.getAll" { json!([value]) } else { value })
            },

            "scripting.executeScript" | "tabs.executeScript" => {
                let (injection, tab) = normalize(op, args, active);
                let info = browser.tab_json(tab);
                if info.is_null() { return Err(format!("No tab with id: {tab}")); }
                if !sees_for_script(ext, &info, &sees) {
                    return Err("Cannot access contents of the page. Extension manifest must request permission to access the respective host.".into());
                }
                let target = browser.find(&Kind::Tab(tab)).unwrap();
                let body = if let Some(func) = injection["func"].as_str() {
                    let list = if injection["args"].is_array() { injection["args"].clone() } else { json!([]) };
                    wrap(&format!("({func}).apply(null, {list})"), true)
                } else if let Some(code) = injection["code"].as_str() {
                    // Manifest V2 returns the last expression, which needs eval.
                    wrap(&format!("(0, eval)({})", json!(code)), true)
                } else {
                    let mut code = String::new();
                    for file in strings(&injection["files"]) {
                        code.push_str(&ext.read_text(&file)?);
                        code.push_str("\n;\n");
                    }
                    wrap(&code, false)
                };
                let world = injection["world"].as_str().unwrap_or("ISOLATED");
                let done = self.id();
                self.pending.borrow_mut().insert(done, Pending::Script { from, call });
                browser.send(target.webview.id(), &format!("'exec', {}, {done}, {}, {body}", json!(id), json!(world)));
                later()
            },
            "scripting.insertCSS" | "tabs.insertCSS" | "scripting.removeCSS" | "tabs.removeCSS" => {
                let (injection, tab) = normalize(op, args, active);
                let info = browser.tab_json(tab);
                if info.is_null() || !sees_for_script(ext, &info, &sees) { return Err("Cannot access contents of the page.".into()); }
                let mut css = injection["css"].as_str().or(injection["code"].as_str()).unwrap_or("").to_owned();
                for file in strings(&injection["files"]) {
                    css.push_str(&ext.localize_text(&ext.read_text(&file)?));
                }
                let target = browser.find(&Kind::Tab(tab)).unwrap();
                let key = json!(format!("{id}:{css}"));
                let command = if op.ends_with("insertCSS") { format!("'css', {key}, {}", json!(css)) } else { format!("'uncss', {key}") };
                browser.send(target.webview.id(), &command);
                Ok(Value::Null)
            },
            "scripting.registerContentScripts" | "scripting.updateContentScripts" | "scripting.unregisterContentScripts" => {
                {
                    let mut all = self.scripts.borrow_mut();
                    let list = all.entry(id.into()).or_default();
                    if op.ends_with("unregisterContentScripts") {
                        let ids = &args[0]["ids"];
                        let ids = ids.is_array().then(|| strings(ids));
                        list.retain(|s| ids.as_ref().is_some_and(|ids| !ids.iter().any(|i| s["id"] == *i)));
                    } else {
                        for script in args[0].as_array().into_iter().flatten() {
                            match list.iter_mut().find(|s| s["id"] == script["id"]) {
                                Some(_) if op.ends_with("registerContentScripts") => return Err(format!("Duplicate script ID {}", script["id"])),
                                Some(old) => for (k, v) in script.as_object().into_iter().flatten() { old[k] = v.clone(); },
                                None => list.push(script.clone()),
                            }
                        }
                    }
                    let kept: Vec<&Value> = list.iter().filter(|s| s["persistAcrossSessions"] != false).collect();
                    self.state_set(id, "scripts", json!(kept));
                }
                browser.refresh_content();
                Ok(Value::Null)
            },
            "scripting.getRegisteredContentScripts" => {
                let ids = strings(&args[0]["ids"]);
                Ok(json!(self.registered_scripts(id).into_iter().filter(|s| ids.is_empty() || ids.iter().any(|i| s["id"] == *i)).collect::<Vec<_>>()))
            },

            "offscreen.createDocument" => {
                if browser.find(&Kind::Offscreen(id.into())).is_some() { return Err("Only a single offscreen document may be created.".into()); }
                browser.open(Kind::Offscreen(id.into()), extension_url(id, args[0]["url"].as_str().unwrap_or(""))?);
                // Answer once its listeners had a moment to register.
                Ok(Value::Null)
            },
            "offscreen.closeDocument" => {
                let view = browser.find(&Kind::Offscreen(id.into())).ok_or("No current offscreen document.")?;
                browser.close_view(view.webview.id());
                Ok(Value::Null)
            },
            "offscreen.hasDocument" => Ok(json!(browser.find(&Kind::Offscreen(id.into())).is_some())),

            "permissions.getAll" => {
                let hosts: Vec<String> = host_permissions(ext);
                let names: Vec<String> = strings(&ext.manifest["permissions"]).into_iter().filter(|p| !hosts.contains(p)).collect();
                Ok(json!({ "permissions": names, "origins": hosts }))
            },
            "permissions.contains" | "permissions.request" => {
                let names = strings(&args[0]["permissions"]).iter().all(|p| ext.has_permission(p));
                let hosts = host_permissions(ext);
                let origins = strings(&args[0]["origins"]).iter().all(|o| hosts.contains(o) || hosts.iter().any(|h| h == "<all_urls>" || h == "*://*/*"));
                Ok(json!(names && origins))
            },
            "permissions.remove" => Ok(json!(false)),
            "management.getSelf" => Ok(json!({
                "id": id, "name": ext.name(), "version": ext.manifest["version"], "enabled": true, "type": "extension",
                "installType": "development", "description": ext.manifest["description"], "mayDisable": true,
            })),
            "commands.getAll" => Ok(json!(ext.manifest["commands"].as_object().into_iter().flatten().map(|(name, c)| json!({
                "name": name, "description": c["description"], "shortcut": "",
            })).collect::<Vec<_>>())),

            "alarms.create" => {
                let (name, info) = if args[0].is_string() { (args[0].as_str().unwrap(), &args[1]) } else { ("", &args[0]) };
                let period = info["periodInMinutes"].as_f64();
                let at = info["when"].as_f64().unwrap_or_else(|| now_ms() + info["delayInMinutes"].as_f64().or(period).unwrap_or(0.0) * 60_000.0);
                self.alarms.borrow_mut().retain(|a| a.ext != id || a.name != name);
                self.alarms.borrow_mut().push(Alarm { ext: id.into(), name: name.into(), at, period });
                browser.after(Duration::from_millis(1), Timer::Api);
                Ok(Value::Null)
            },
            "alarms.get" | "alarms.getAll" => {
                let list: Vec<Value> = self.alarms.borrow().iter().filter(|a| a.ext == id)
                    .map(|a| json!({ "name": a.name, "scheduledTime": a.at, "periodInMinutes": a.period })).collect();
                if op == "alarms.getAll" { return Ok(json!(list)); }
                Ok(list.into_iter().find(|a| a["name"] == args[0].as_str().unwrap_or("")).unwrap_or(Value::Null))
            },
            "alarms.clear" | "alarms.clearAll" => {
                let mut alarms = self.alarms.borrow_mut();
                let before = alarms.len();
                alarms.retain(|a| a.ext != id || (op == "alarms.clear" && a.name != args[0].as_str().unwrap_or("")));
                Ok(json!(alarms.len() < before))
            },

            "contextMenus.create" => {
                let mut menus = self.menus.borrow_mut();
                let list = menus.entry(id.into()).or_default();
                if list.iter().any(|m| m["id"] == args[0]["id"]) { return Err(format!("Cannot create item with duplicate id {}", args[0]["id"])); }
                list.push(args[0].clone());
                Ok(Value::Null)
            },
            "contextMenus.update" => {
                if let Some(item) = self.menus.borrow_mut().entry(id.into()).or_default().iter_mut().find(|m| m["id"] == args[0]) {
                    for (k, v) in args[1].as_object().into_iter().flatten() { item[k] = v.clone(); }
                }
                Ok(Value::Null)
            },
            "contextMenus.remove" => { self.menus.borrow_mut().entry(id.into()).or_default().retain(|m| m["id"] != args[0]); Ok(Value::Null) },
            "contextMenus.removeAll" => { self.menus.borrow_mut().remove(id); Ok(Value::Null) },

            "webNavigation.getFrame" | "webNavigation.getAllFrames" => {
                let info = browser.tab_json(args[0]["tabId"].as_u64().unwrap_or(0) as u32);
                let frame = json!({ "frameId": 0, "parentFrameId": -1, "url": info["url"], "errorOccurred": false });
                Ok(if op.ends_with("getFrame") { frame } else { json!([frame]) })
            },
            "webRequest.handlerBehaviorChanged" => Ok(Value::Null),

            _ if op.starts_with("action.") => self.action(browser, ext, &op[7..], args),
            _ if op.starts_with("declarativeNetRequest.") => self.rules_call(ext, &op[22..], args),
            _ => Err(format!("chrome.{op} is not supported by Oxbow on Servo yet")),
        }
    }

    fn storage(&self, browser: &Browser, ext: &str, area: &str, op: &str, args: &Value) -> Reply {
        let key = format!("{ext}/{area}");
        let mut stored = self.storage.borrow_mut();
        let mut session = self.session.borrow_mut();
        let items = if area == "session" { session.entry(key).or_default() } else { stored.data.entry(key).or_default() };
        let names = |v: &Value| if let Some(s) = v.as_str() { vec![s.to_owned()] } else { strings(v) };
        let mut changes = Map::new();
        match op {
            "get" => {
                return Ok(match &args[0] {
                    Value::Null => json!(items),
                    // An object gives defaults for keys that are not there.
                    Value::Object(defaults) => json!(defaults.iter().map(|(k, v)| (k.clone(), items.get(k).unwrap_or(v).clone())).collect::<Map<_, _>>()),
                    list => json!(names(list).into_iter().filter_map(|k| items.get(&k).cloned().map(|v| (k, v))).collect::<Map<_, _>>()),
                });
            },
            "getKeys" => return Ok(json!(items.keys().collect::<Vec<_>>())),
            "getBytesInUse" => {
                let wanted = (!args[0].is_null()).then(|| names(&args[0]));
                return Ok(json!(items.iter().filter(|(k, _)| wanted.as_ref().is_none_or(|w| w.contains(k))).map(|(k, v)| k.len() + v.to_string().len()).sum::<usize>()));
            },
            "setAccessLevel" => return Ok(Value::Null),
            _ if area == "managed" => return Err("This is a read-only store.".into()),
            "set" => for (k, v) in args[0].as_object().ok_or("Expected an object")? {
                let old = items.insert(k.clone(), v.clone());
                if old.as_ref() != Some(v) {
                    let mut change = json!({ "newValue": v });
                    if let Some(old) = old { change["oldValue"] = old; }
                    changes.insert(k.clone(), change);
                }
            },
            "remove" | "clear" => {
                let keys = if op == "clear" { items.keys().cloned().collect() } else { names(&args[0]) };
                for k in keys {
                    if let Some(old) = items.remove(&k) { changes.insert(k, json!({ "oldValue": old })); }
                }
            },
            _ => return Err(format!("storage.{area}.{op} is not supported")),
        }
        if !changes.is_empty() {
            if area != "session" { stored.save(); }
            drop((stored, session));
            self.event_to(browser, ext, "storage.onChanged", json!([changes, area]));
            self.event_to(browser, ext, &format!("storage.{area}.onChanged"), json!([changes]));
        }
        Ok(Value::Null)
    }

    fn action(&self, browser: &Browser, ext: &Extension, op: &str, args: &Value) -> Reply {
        let details = &args[0];
        let tab = details["tabId"].as_u64().unwrap_or(0) as u32;
        let set = |key: &str, value: Value| {
            self.buttons.borrow_mut().entry(ext.id.clone()).or_default().entry(tab).or_default().insert(key.into(), value);
            browser.update_toolbar();
            Ok(Value::Null)
        };
        let get = |key: &str| self.button_value(&ext.id, tab, key);
        match op {
            "setBadgeText" => set("badge", details["text"].clone()),
            "getBadgeText" => Ok(json!(get("badge").as_str().unwrap_or(""))),
            "setBadgeBackgroundColor" => set("badgeColor", match &details["color"] {
                Value::Array(c) => json!(format!("rgba({},{},{},{})", c[0], c[1], c[2], c.get(3).and_then(Value::as_f64).unwrap_or(255.0) / 255.0)),
                other => other.clone(),
            }),
            "getBadgeBackgroundColor" => Ok(json!([0, 0, 0, 0])),
            "setBadgeTextColor" => Ok(Value::Null),
            "setTitle" => set("title", details["title"].clone()),
            "getTitle" => Ok(json!(get("title").as_str().or(ext.action()["default_title"].as_str()).unwrap_or(""))),
            "setIcon" => {
                let path = details["path"].as_str().map(str::to_owned).or_else(|| {
                    details["path"].as_object()?.iter().max_by_key(|(k, _)| k.parse::<u32>().unwrap_or(0))?.1.as_str().map(str::to_owned)
                });
                match path { Some(path) => set("icon", json!(extension_url(&ext.id, &path)?)), None => Ok(Value::Null) }
            },
            "setPopup" => set("popup", details["popup"].clone()),
            "getPopup" => Ok(json!(get("popup").as_str().or(ext.action()["default_popup"].as_str()).unwrap_or(""))),
            "enable" => set("disabled", json!(false)),
            "disable" => set("disabled", json!(true)),
            "isEnabled" => Ok(json!(get("disabled") != true)),
            "openPopup" => { self.clicked(browser, &ext.id); Ok(Value::Null) },
            "getUserSettings" => Ok(json!({ "isOnToolbar": true })),
            _ => Err(format!("action.{op} is not supported")),
        }
    }

    fn rules_call(&self, ext: &Extension, op: &str, args: &Value) -> Reply {
        let id = ext.id.as_str();
        let merge = |mut rules: Vec<Value>| -> Result<Vec<Value>, String> {
            let gone: Vec<&Value> = args[0]["removeRuleIds"].as_array().into_iter().flatten().collect();
            rules.retain(|r| !gone.contains(&&r["id"]));
            for rule in args[0]["addRules"].as_array().into_iter().flatten() {
                if rules.iter().any(|r| r["id"] == rule["id"]) {
                    return Err(format!("Rule with id {} does not have a unique ID.", rule["id"]));
                }
                rules.push(rule.clone());
            }
            Ok(rules)
        };
        let session = || self.session_rules.borrow().get(id).cloned().unwrap_or_default();
        let dynamic = || strings_or_values(&self.state_get(id, "dynamicRules"));
        let only = |rules: Vec<Value>| {
            let ids = args[0]["ruleIds"].as_array().cloned();
            Ok(json!(rules.into_iter().filter(|r| ids.as_ref().is_none_or(|i| i.contains(&r["id"]))).collect::<Vec<_>>()))
        };
        match op {
            "getDynamicRules" => only(dynamic()),
            "getSessionRules" => only(session()),
            "updateDynamicRules" => {
                self.state_set(id, "dynamicRules", json!(merge(dynamic())?));
                self.compile_rules(ext);
                Ok(Value::Null)
            },
            "updateSessionRules" => {
                let rules = merge(session())?;
                self.session_rules.borrow_mut().insert(id.into(), rules);
                self.compile_rules(ext);
                Ok(Value::Null)
            },
            "getEnabledRulesets" => Ok(json!(self.enabled_rulesets(ext))),
            "updateEnabledRulesets" => {
                let mut on = self.enabled_rulesets(ext);
                let off = strings(&args[0]["disableRulesetIds"]);
                on.retain(|r| !off.contains(r));
                for new in strings(&args[0]["enableRulesetIds"]) {
                    if !on.contains(&new) { on.push(new); }
                }
                self.state_set(id, "rulesets", json!(on));
                self.compile_rules(ext);
                Ok(Value::Null)
            },
            "getAvailableStaticRuleCount" => Ok(json!(300_000)),
            "isRegexSupported" => {
                let good = regex::Regex::new(args[0]["regex"].as_str().unwrap_or("")).is_ok();
                Ok(if good { json!({ "isSupported": true }) } else { json!({ "isSupported": false, "reason": "syntaxError" }) })
            },
            "getMatchedRules" => Ok(json!({ "rulesMatchedInfo": [] })),
            "getDisabledRuleIds" => Ok(json!([])),
            "setExtensionActionOptions" => Ok(Value::Null),
            _ => Err(format!("declarativeNetRequest.{op} is not supported")),
        }
    }

    /// Calls from the browser's own pages.
    fn ui(&self, browser: &Browser, op: &str, args: &Value) -> Reply {
        let tab = args[0].as_u64().unwrap_or(0) as u32;
        let view = browser.active_view();
        match op {
            "state" => return Ok(browser.toolbar_json()),
            "menu" => return Ok(browser.menu_items()),
            "extensions" => {
                return Ok(json!(self.known.borrow().iter().map(|(id, dir, name)| {
                    let on = find(id);
                    json!({
                        "id": id, "name": name, "folder": dir, "enabled": on.is_some(),
                        "description": on.as_ref().map(|e| e.manifest["description"].clone()),
                        "version": on.as_ref().map(|e| e.manifest["version"].clone()),
                        "manifestVersion": on.as_ref().map(|e| e.manifest["manifest_version"].clone()),
                        "icon": on.as_ref().map(|e| self.button(e, 0)["icon"].clone()),
                        "rules": self.rules.borrow().get(id).map(Rules::len),
                        "options": on.as_ref().is_some_and(|e| e.manifest["options_page"].is_string() || e.manifest["options_ui"].is_object()),
                        "missing": self.missing.borrow().iter().filter_map(|m| m.strip_prefix(&format!("{name}: "))).collect::<Vec<_>>(),
                    })
                }).collect::<Vec<_>>()));
            },
            "add" => {
                let id = self.add(Path::new(args[0].as_str().unwrap_or("")))?;
                let mut added = strings(&self.state_get("", "added"));
                let dir = self.known.borrow().iter().find(|(k, ..)| *k == id).map(|(_, d, _)| d.to_string_lossy().into_owned());
                added.extend(dir.filter(|d| !added.contains(d)));
                self.state_set("", "added", json!(added));
                self.set_enabled(browser, &id, true);
            },
            "enable" => self.set_enabled(browser, args[0].as_str().unwrap_or(""), args[1] == true),
            "options" => {
                if let Some(e) = find(args[0].as_str().unwrap_or("")) {
                    let page = e.manifest["options_ui"]["page"].as_str().or(e.manifest["options_page"].as_str()).unwrap_or("");
                    browser.new_tab(extension_url(&e.id, page)?, true);
                }
            },
            "newtab" => { browser.new_tab(Url::parse(crate::browser::NEW_TAB).unwrap(), true); },
            "manage" => { browser.new_tab(Url::parse("oxbow://extensions/").unwrap(), true); },
            "activate" => browser.activate(tab),
            "close" => browser.close_tab(tab),
            "go" => { browser.close_popups(); browser.navigate(args[0].as_str().unwrap_or("")) },
            "back" => if let Some(v) = view { v.webview.go_back(1); },
            "forward" => if let Some(v) = view { v.webview.go_forward(1); },
            "reload" => if let Some(v) = view { v.webview.reload(); },
            "action" => self.clicked(browser, args[0].as_str().unwrap_or("")),
            "blur" => browser.close_popups(),
            "pick" => browser.pick(&args[0]),
            "dialog" => browser.answer_dialog(args[0] == true, args[1].as_str()),
            _ => return Err(format!("Unknown call {op}")),
        }
        Ok(Value::Null)
    }

    /// Folders added from the extensions page in earlier runs.
    pub fn added(&self) -> Vec<PathBuf> {
        strings(&self.state_get("", "added")).into_iter().map(PathBuf::from).collect()
    }
}

/// May the extension run code in this tab? Unlike `sees`, the "tabs" permission is not enough.
fn sees_for_script(ext: &Extension, tab: &Value, sees: &dyn Fn(&Value) -> bool) -> bool {
    let url = tab["url"].as_str().and_then(|u| Url::parse(u).ok());
    let web = url.as_ref().is_some_and(|u| matches!(u.scheme(), "http" | "https" | "file"));
    web && (url.is_some_and(|u| ext.hosts.matches(&u)) || (!ext.has_permission("tabs") && sees(tab)) || (ext.has_permission("activeTab") && tab["active"] == true))
}

/// `tabs.executeScript(tabId?, {file, code})` in the shape of `scripting.executeScript({…})`.
fn normalize(op: &str, args: &Value, active: u32) -> (Value, u32) {
    if op.starts_with("scripting.") {
        let tab = args[0]["target"]["tabId"].as_u64().unwrap_or(0) as u32;
        return (args[0].clone(), tab);
    }
    let (tab, mut details) = if args[0].is_object() { (active, args[0].clone()) } else { (args[0].as_u64().map_or(active, |t| t as u32), args[1].clone()) };
    if details["file"].is_string() {
        details["files"] = json!([details["file"]]);
    }
    (details, tab)
}

fn host_permissions(ext: &Extension) -> Vec<String> {
    let mut hosts = strings(&ext.manifest["host_permissions"]);
    hosts.extend(strings(&ext.manifest["permissions"]).into_iter().filter(|p| p.contains("://") || p == "<all_urls>"));
    hosts
}

fn strings_or_values(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

fn extension_url(id: &str, url: &str) -> Result<Url, String> {
    Url::parse(&format!("chrome-extension://{id}/")).and_then(|base| base.join(url)).map_err(|e| format!("Invalid url: {e}"))
}

fn data_url(mime: &str, bytes: &[u8]) -> String {
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}
