//! The window: tabs, toolbar, popups, and everything Servo reports about them.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use euclid::{Point2D, Rect, Scale, Size2D};
use http::{HeaderMap, HeaderValue, StatusCode};
use serde_json::{Value, json};
use servo::{
    AlertDialog, ConfirmDialog, ConsoleLogLevel, ContextMenu, ContextMenuAction, ContextMenuItem,
    CreateNewWebViewRequest, Cursor, DevicePoint, EmbedderControl, EmbedderControlId, InputEvent,
    LoadStatus, MouseMoveEvent, NavigationRequest, OffscreenRenderingContext, PromptDialog,
    RenderingContext, SelectElement, SelectElementOptionOrOptgroup, Servo, SimpleDialog,
    UserContentManager, UserScript, WebResourceLoad, WebResourceResponse, WebView, WebViewBuilder,
    WebViewDelegate, WebViewId, WindowRenderingContext,
};
use url::Url;
use winit::window::Window;

use crate::api::Api;
use crate::ext::{self, Extension, REGISTRY};

pub const TOOLBAR_HEIGHT: f32 = 84.0;
pub const NEW_TAB: &str = "oxbow://newtab/";

#[derive(Clone, PartialEq, Debug)]
pub enum Kind {
    Toolbar,
    Tab(u32),
    Menu,
    Popup(String),
    /// Hidden page of an extension: its background script.
    Background(String),
    /// Hidden page opened with `chrome.offscreen`.
    Offscreen(String),
}

pub struct View {
    pub webview: WebView,
    context: Rc<OffscreenRenderingContext>,
    pub kind: Kind,
    /// Where it is drawn, in device pixels from the top left. Meaningless when hidden.
    rect: Cell<Rect<f32, servo::DevicePixel>>,
    pub url: RefCell<Option<Url>>,
    pub loading: Cell<bool>,
}

/// A question a page is waiting on.
enum Dialog {
    Alert(AlertDialog),
    Confirm(ConfirmDialog),
    Prompt(PromptDialog),
}

enum Menu {
    Select(SelectElement),
    Page { menu: ContextMenu, view: WebViewId },
}

pub enum Timer {
    MeasurePopup,
    Api,
}

pub struct Options {
    pub profile: PathBuf,
    pub verbose: bool,
}

pub struct Browser {
    pub window: Window,
    pub servo: Servo,
    pub options: Options,
    window_context: Rc<WindowRenderingContext>,
    content: Rc<UserContentManager>,
    scripts: RefCell<Vec<Rc<UserScript>>>,
    pub views: RefCell<HashMap<WebViewId, Rc<View>>>,
    /// Tab ids in the order they are shown.
    pub tabs: RefCell<Vec<u32>>,
    pub active: Cell<u32>,
    next_tab: Cell<u32>,
    focus: Cell<Option<WebViewId>>,
    mouse: Cell<DevicePoint>,
    pointed: Cell<Option<WebViewId>>,
    dialogs: RefCell<Vec<Dialog>>,
    menu: RefCell<Option<(Menu, Value)>>,
    timers: RefCell<Vec<(Instant, Timer)>>,
    toolbar_state: RefCell<String>,
    pub api: Api,
    pub hook: String,
    pub token: String,
    me: std::rc::Weak<Browser>,
}

impl Browser {
    pub fn new(window: Window, servo: Servo, window_context: Rc<WindowRenderingContext>, options: Options) -> Rc<Self> {
        let content = Rc::new(UserContentManager::new(&servo));
        let secret = || format!("{:032x}", rand::random::<u128>());
        Rc::new_cyclic(|me| Self {
            api: Api::new(&options.profile),
            window, servo, options, window_context, content,
            scripts: Default::default(),
            views: Default::default(),
            tabs: Default::default(),
            active: Cell::new(0),
            next_tab: Cell::new(1),
            focus: Default::default(),
            mouse: Cell::new(DevicePoint::zero()),
            pointed: Default::default(),
            dialogs: Default::default(),
            menu: Default::default(),
            timers: Default::default(),
            toolbar_state: Default::default(),
            hook: format!("__{}", secret()),
            token: secret(),
            me: me.clone(),
        })
    }

    pub fn handle(&self) -> std::rc::Weak<Browser> {
        self.me.clone()
    }

    pub fn start(&self, extensions: &[PathBuf], urls: Vec<Url>) {
        for dir in extensions {
            if let Err(error) = self.api.add(dir) {
                eprintln!("extension not loaded: {error}");
            }
        }
        self.refresh_content();
        self.open(Kind::Toolbar, Url::parse("oxbow://toolbar/").unwrap());
        for extension in REGISTRY.read().unwrap().iter() {
            self.start_background(extension);
        }
        let urls = if urls.is_empty() { vec![Url::parse(NEW_TAB).unwrap()] } else { urls };
        for url in urls {
            self.new_tab(url, true);
        }
    }

    /// Closes every page and lets Servo write cookies and site data.
    pub fn shut_down(self: Rc<Self>) {
        let views = std::mem::take(&mut *self.views.borrow_mut());
        drop(views);
        for _ in 0..20 {
            self.servo.spin_event_loop();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    // ---- extensions ----------------------------------------------------------------------

    /// Rebuilds the scripts injected into every page. Pages pick them up when next loaded.
    pub fn refresh_content(&self) {
        for script in self.scripts.borrow_mut().drain(..) {
            self.content.remove_script(script);
        }
        let extensions = REGISTRY.read().unwrap().clone();
        let data: Vec<Value> = extensions.iter().map(|e| e.for_shim()).collect();
        let shim = include_str!("shim.js")
            .replacen("__TOKEN__", &json!(self.token).to_string(), 1)
            .replacen("__HOOK__", &json!(self.hook).to_string(), 1)
            .replacen("__EXTS__", &json!(data).to_string(), 1);
        let mut sources = vec![(shim, "oxbow-shim.js".to_owned())];
        for extension in &extensions {
            let registered = self.api.registered_scripts(&extension.id);
            let registered = registered.iter().filter_map(|e| extension.content_script(e, &self.hook, &self.token).ok());
            for script in extension.content_scripts(&self.hook, &self.token).into_iter().chain(registered) {
                sources.push((script, format!("chrome-extension://{}/content.js", extension.id)));
            }
        }
        for (source, name) in sources {
            let script = Rc::new(UserScript::new(source, Some(name.into())));
            self.content.add_script(script.clone());
            self.scripts.borrow_mut().push(script);
        }
    }

    pub fn start_background(&self, extension: &Extension) {
        if let Some(page) = extension.background_page() {
            let url = Url::parse(&format!("chrome-extension://{}{page}", extension.id)).unwrap();
            self.open(Kind::Background(extension.id.clone()), url);
        }
    }

    pub fn stop_extension(&self, id: &str) {
        let doomed: Vec<_> = self.views.borrow().values()
            .filter(|v| matches!(&v.kind, Kind::Background(e) | Kind::Offscreen(e) | Kind::Popup(e) if e == id))
            .map(|v| v.webview.id())
            .collect();
        for view in doomed {
            self.close_view(view);
        }
    }

    /// Calls the page shim in a view's top document.
    pub fn send(&self, view: WebViewId, arguments: &str) {
        if let Some(view) = self.view(view) {
            view.webview.evaluate_javascript(
                format!("window[{}]?.({}, {arguments})", json!(self.hook), json!(self.token)),
                |_| {},
            );
        }
    }

    // ---- views ---------------------------------------------------------------------------

    pub fn view(&self, id: WebViewId) -> Option<Rc<View>> {
        self.views.borrow().get(&id).cloned()
    }

    pub fn find(&self, kind: &Kind) -> Option<Rc<View>> {
        self.views.borrow().values().find(|v| v.kind == *kind).cloned()
    }

    fn popup(&self) -> Option<Rc<View>> {
        self.views.borrow().values().find(|v| matches!(v.kind, Kind::Popup(_))).cloned()
    }

    pub fn active_view(&self) -> Option<Rc<View>> {
        self.find(&Kind::Tab(self.active.get()))
    }

    fn scale(&self) -> f32 {
        self.window.scale_factor() as f32
    }

    /// Where a kind of view belongs by default.
    fn place(&self, kind: &Kind) -> Rect<f32, servo::DevicePixel> {
        let size = self.window.inner_size();
        let (width, height) = (size.width as f32, size.height as f32);
        let bar = TOOLBAR_HEIGHT * self.scale();
        match kind {
            Kind::Toolbar => Rect::new(Point2D::zero(), Size2D::new(width, bar)),
            Kind::Tab(_) => Rect::new(Point2D::new(0.0, bar), Size2D::new(width, (height - bar).max(1.0))),
            Kind::Popup(_) => {
                let size = Size2D::new(360.0 * self.scale(), 200.0 * self.scale());
                Rect::new(Point2D::new((width - size.width - 8.0).max(0.0), bar - 4.0), size)
            },
            _ => Rect::new(Point2D::zero(), Size2D::new(800.0, 600.0)),
        }
    }

    fn builder(&self, kind: &Kind) -> (WebViewBuilder, Rc<OffscreenRenderingContext>) {
        let size = self.place(kind).size;
        let size = PhysicalSize::new(size.width as u32, size.height as u32);
        let context = Rc::new(self.window_context.offscreen_context(size));
        (WebViewBuilder::new(&self.servo, context.clone()), context)
    }

    fn adopt(&self, builder: WebViewBuilder, context: Rc<OffscreenRenderingContext>, kind: Kind, url: Option<Url>) -> Rc<View> {
        let webview = builder
            .hidpi_scale_factor(Scale::new(self.scale()))
            .user_content_manager(self.content.clone())
            .delegate(self.me.upgrade().unwrap())
            .build();
        let view = Rc::new(View {
            rect: Cell::new(self.place(&kind)),
            webview, context, kind,
            url: RefCell::new(url),
            loading: Cell::new(true),
        });
        self.views.borrow_mut().insert(view.webview.id(), view.clone());
        view
    }

    pub fn open(&self, kind: Kind, url: Url) -> Rc<View> {
        let (builder, context) = self.builder(&kind);
        self.adopt(builder.url(url.clone()), context, kind, Some(url))
    }

    pub fn close_view(&self, id: WebViewId) {
        let view = self.views.borrow_mut().remove(&id);
        if view.is_some() {
            self.api.view_closed(self, id);
            if self.focus.get() == Some(id) {
                self.focus_active();
            }
        }
        self.window.request_redraw();
    }

    pub fn set_focus(&self, id: WebViewId) {
        if self.focus.replace(Some(id)) != Some(id) {
            for view in self.views.borrow().values() {
                view.webview.set_focused(view.webview.id() == id);
            }
        }
    }

    fn focus_active(&self) {
        if let Some(view) = self.active_view() {
            self.set_focus(view.webview.id());
        }
    }

    // ---- tabs ----------------------------------------------------------------------------

    fn insert_tab(&self, id: u32, activate: bool) {
        self.tabs.borrow_mut().push(id);
        self.api.event(self, "tabs.onCreated", json!([self.tab_json(id)]));
        if activate { self.activate(id) } else if let Some(view) = self.find(&Kind::Tab(id)) { view.webview.hide() }
        self.update_toolbar();
    }

    pub fn new_tab(&self, url: Url, activate: bool) -> u32 {
        let id = self.next_tab.replace(self.next_tab.get() + 1);
        self.open(Kind::Tab(id), url);
        self.insert_tab(id, activate);
        id
    }

    pub fn activate(&self, id: u32) {
        let Some(view) = self.find(&Kind::Tab(id)) else { return };
        if let Some(old) = self.active_view().filter(|old| old.webview.id() != view.webview.id()) {
            old.webview.hide();
        }
        self.close_popups();
        self.active.set(id);
        view.webview.show();
        self.set_focus(view.webview.id());
        self.api.event(self, "tabs.onActivated", json!([{ "tabId": id, "windowId": 1 }]));
        self.update_toolbar();
        self.window.request_redraw();
    }

    pub fn close_tab(&self, id: u32) {
        let Some(view) = self.find(&Kind::Tab(id)) else { return };
        let index = self.tabs.borrow().iter().position(|t| *t == id).unwrap_or(0);
        self.tabs.borrow_mut().retain(|t| *t != id);
        self.close_view(view.webview.id());
        self.api.event(self, "tabs.onRemoved", json!([id, { "windowId": 1, "isWindowClosing": false }]));
        if self.tabs.borrow().is_empty() {
            self.new_tab(Url::parse(NEW_TAB).unwrap(), true);
        } else if self.active.get() == id {
            let next = { let tabs = self.tabs.borrow(); tabs[index.min(tabs.len() - 1)] };
            self.activate(next);
        }
        self.update_toolbar();
    }

    pub fn tab_json(&self, id: u32) -> Value {
        let Some(view) = self.find(&Kind::Tab(id)) else { return Value::Null };
        let index = self.tabs.borrow().iter().position(|t| *t == id);
        let active = self.active.get() == id;
        let url = view.url.borrow().as_ref().map(|u| u.to_string()).unwrap_or_default();
        let size = view.rect.get().size;
        json!({
            "id": id, "index": index, "windowId": 1, "active": active, "highlighted": active, "selected": active,
            "pinned": false, "incognito": false, "discarded": false, "autoDiscardable": true, "audible": false,
            "mutedInfo": { "muted": false }, "groupId": -1, "frozen": false,
            "title": view.webview.page_title().filter(|t| !t.is_empty()).unwrap_or_else(|| url.clone()),
            "url": url, "status": if view.loading.get() { "loading" } else { "complete" },
            "width": (size.width / self.scale()) as u32, "height": (size.height / self.scale()) as u32,
        })
    }

    pub fn navigate(&self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if let Some(view) = self.active_view() {
            let url = address(text);
            *view.url.borrow_mut() = Some(url.clone());
            view.webview.load(url);
            self.focus_active();
        }
    }

    // ---- popups, menus and dialogs ---------------------------------------------------------

    pub fn close_popups(&self) {
        if let Some(popup) = self.popup() {
            self.close_view(popup.webview.id());
        }
        self.close_menu();
    }

    fn close_menu(&self) {
        // Dropping the request tells the page that nothing was picked.
        let menu = self.menu.borrow_mut().take();
        drop(menu);
        if let Some(view) = self.find(&Kind::Menu) {
            self.close_view(view.webview.id());
        }
    }

    pub fn open_popup(&self, id: &str, page: &str) {
        self.close_popups();
        if let Ok(url) = Url::parse(&format!("chrome-extension://{id}/")).and_then(|u| u.join(page)) {
            let view = self.open(Kind::Popup(id.into()), url);
            self.set_focus(view.webview.id());
        }
    }

    /// Popups are as large as their content, as in Chrome.
    fn measure_popup(&self) {
        let Some(popup) = self.popup() else { return };
        let (me, id) = (self.me.clone(), popup.webview.id());
        let script = "(() => { const h = document.documentElement, b = document.body; if (!b) return [0, 0];
            const old = h.style.width; h.style.width = 'max-content';
            const r = b.getBoundingClientRect(), c = getComputedStyle(b);
            const w = r.width + parseFloat(c.marginLeft) + parseFloat(c.marginRight);
            h.style.width = old;
            const s = b.getBoundingClientRect();
            return [Math.ceil(w), Math.ceil(Math.max(s.height + parseFloat(c.marginTop) + parseFloat(c.marginBottom), b.scrollHeight))]; })()";
        popup.webview.evaluate_javascript(script, move |result| {
            let (Some(browser), Ok(servo::JSValue::Array(size))) = (me.upgrade(), result) else { return };
            let [servo::JSValue::Number(width), servo::JSValue::Number(height)] = size[..] else { return };
            let Some(popup) = browser.view(id).filter(|_| width > 0.0) else { return };
            let (scale, window) = (browser.scale(), browser.window.inner_size());
            let top = popup.rect.get().origin.y;
            let width = ((width as f32).clamp(25.0, 800.0) * scale).min(window.width as f32 - 16.0);
            let height = ((height as f32).clamp(25.0, 600.0) * scale).min(window.height as f32 - top - 8.0).max(1.0);
            let left = (window.width as f32 - width - 8.0).max(0.0);
            browser.move_view(&popup, Rect::new(Point2D::new(left, top), Size2D::new(width, height)));
        });
    }

    fn move_view(&self, view: &View, rect: Rect<f32, servo::DevicePixel>) {
        if view.rect.replace(rect).size != rect.size {
            view.webview.resize(PhysicalSize::new(rect.size.width as u32, rect.size.height as u32));
        }
        self.window.request_redraw();
    }

    fn open_menu(&self, menu: Menu, items: Vec<Value>, at: DevicePoint, width: f32) {
        self.close_menu();
        let scale = self.scale();
        let rows: f32 = items.iter().map(|i| if i["separator"] == true { 9.0 } else { 28.0 }).sum();
        let window = self.window.inner_size();
        let size = Size2D::new(width.max(220.0 * scale), (rows + 10.0).min(420.0) * scale);
        let x = at.x.min(window.width as f32 - size.width).max(0.0);
        let y = at.y.min(window.height as f32 - size.height).max(0.0);
        *self.menu.borrow_mut() = Some((menu, json!(items)));
        let view = self.open(Kind::Menu, Url::parse("oxbow://menu/").unwrap());
        self.move_view(&view, Rect::new(Point2D::new(x, y), size));
        self.set_focus(view.webview.id());
    }

    pub fn menu_items(&self) -> Value {
        self.menu.borrow().as_ref().map_or(Value::Null, |(_, items)| items.clone())
    }

    pub fn pick(&self, choice: &Value) {
        let Some((menu, _)) = self.menu.borrow_mut().take() else { return };
        self.close_menu();
        match menu {
            Menu::Select(mut select) => {
                if let Some(id) = choice.as_u64() {
                    select.select(vec![id as usize]);
                }
                select.submit();
            },
            Menu::Page { menu, view } => {
                if let Some(index) = choice.as_u64() {
                    if let Some(ContextMenuItem::Item { action, .. }) = menu.items().get(index as usize) {
                        let action: ContextMenuAction = *action;
                        menu.select(action);
                    }
                } else if choice["ext"].is_string() {
                    let info = menu.element_info();
                    let page = self.view(view).and_then(|v| v.url.borrow().clone());
                    let tab = match self.view(view).map(|v| v.kind.clone()) { Some(Kind::Tab(id)) => self.tab_json(id), _ => Value::Null };
                    let details = json!({
                        "menuItemId": choice["id"], "pageUrl": page, "editable": false,
                        "linkUrl": info.link_url, "srcUrl": info.image_url,
                    });
                    self.api.event_to(self, choice["ext"].as_str().unwrap(), "contextMenus.onClicked", json!([details, tab]));
                }
            },
        }
    }

    pub fn answer_dialog(&self, accept: bool, text: Option<&str>) {
        if self.dialogs.borrow().is_empty() {
            return;
        }
        match self.dialogs.borrow_mut().remove(0) {
            Dialog::Alert(dialog) => dialog.confirm(),
            Dialog::Confirm(dialog) => if accept { dialog.confirm() } else { dialog.dismiss() },
            Dialog::Prompt(mut dialog) => {
                if accept {
                    dialog.set_current_value(text.unwrap_or(""));
                    dialog.confirm()
                } else {
                    dialog.dismiss()
                }
            },
        }
        self.update_toolbar();
    }

    // ---- toolbar -------------------------------------------------------------------------

    pub fn toolbar_json(&self) -> Value {
        let tabs: Vec<Value> = self.tabs.borrow().iter().map(|id| self.tab_json(*id)).collect();
        let active = self.active_view();
        let extensions: Vec<Value> = REGISTRY.read().unwrap().iter()
            .filter(|e| e.action().is_object())
            .map(|e| self.api.button(e, self.active.get()))
            .collect();
        let dialog = self.dialogs.borrow().first().map(|d| match d {
            Dialog::Alert(d) => json!({ "kind": "alert", "message": d.message() }),
            Dialog::Confirm(d) => json!({ "kind": "confirm", "message": d.message() }),
            Dialog::Prompt(d) => json!({ "kind": "prompt", "message": d.message(), "value": d.current_value() }),
        });
        json!({
            "tabs": tabs, "active": self.active.get(), "extensions": extensions, "dialog": dialog,
            "back": active.as_ref().is_some_and(|v| v.webview.can_go_back()),
            "forward": active.as_ref().is_some_and(|v| v.webview.can_go_forward()),
            "blocked": self.api.blocked(self.active.get()),
        })
    }

    pub fn update_toolbar(&self) {
        let state = self.toolbar_json().to_string();
        if *self.toolbar_state.borrow() == state {
            return;
        }
        if let Some(view) = self.find(&Kind::Toolbar) {
            view.webview.evaluate_javascript(format!("window.update?.({state})"), |_| {});
        }
        *self.toolbar_state.borrow_mut() = state;
    }

    // ---- window events -------------------------------------------------------------------

    pub fn resized(&self) {
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        self.close_popups();
        self.window_context.resize(size);
        for view in self.views.borrow().values() {
            if matches!(view.kind, Kind::Toolbar | Kind::Tab(_)) {
                self.move_view(view, self.place(&view.kind));
            }
        }
    }

    /// Views on screen, topmost last.
    fn visible(&self) -> Vec<Rc<View>> {
        let popup = self.popup();
        [self.find(&Kind::Toolbar), self.active_view(), popup, self.find(&Kind::Menu)].into_iter().flatten().collect()
    }

    pub fn draw(&self) {
        let height = self.window.inner_size().height as f32;
        let _ = self.window_context.make_current();
        self.window_context.prepare_for_rendering();
        let gl = self.window_context.glow_gl_api();
        for view in self.visible() {
            let rect = view.rect.get();
            // OpenGL counts from the bottom.
            let target = Rect::new(
                Point2D::new(rect.origin.x as i32, (height - rect.max_y()) as i32),
                Size2D::new(rect.size.width as i32, rect.size.height as i32),
            );
            if matches!(view.kind, Kind::Popup(_) | Kind::Menu) {
                fill(&gl, target.inflate(1, 1), 0.45);
            }
            if let Some(blit) = view.context.render_to_parent_callback() {
                blit(&gl, target);
            }
        }
    }

    pub fn present(&self) {
        self.window_context.present();
    }

    pub fn window_image(&self) -> Option<servo::RgbaImage> {
        let size = self.window.inner_size();
        self.window_context.read_to_image(Rect::new(Point2D::zero(), Size2D::new(size.width as i32, size.height as i32)).to_box2d())
    }

    fn view_at(&self, point: DevicePoint) -> Option<Rc<View>> {
        self.visible().into_iter().rev().find(|v| v.rect.get().contains(point))
    }

    pub fn mouse_moved(&self, x: f32, y: f32) {
        let point = DevicePoint::new(x, y);
        self.mouse.set(point);
        let Some(view) = self.view_at(point) else { return };
        let id = view.webview.id();
        if let Some(old) = self.pointed.replace(Some(id)).filter(|old| *old != id).and_then(|old| self.view(old)) {
            old.webview.notify_input_event(InputEvent::MouseLeftViewport(Default::default()));
        }
        let local = point - view.rect.get().origin.to_vector();
        view.webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(local.into())));
        self.set_cursor(view.webview.cursor());
    }

    /// The view under the mouse and the position inside it.
    pub fn target(&self) -> Option<(Rc<View>, DevicePoint)> {
        let point = self.mouse.get();
        let view = self.view_at(point)?;
        let local = point - view.rect.get().origin.to_vector();
        Some((view, local))
    }

    /// A press outside a popup or menu closes it.
    pub fn pressed(&self, view: &View) {
        if view.kind != Kind::Menu {
            self.close_menu();
            if !matches!(view.kind, Kind::Popup(_)) {
                // The toolbar decides itself: a second click on the button only closes the popup.
                if view.kind != Kind::Toolbar {
                    self.close_popups();
                }
            }
        }
        self.set_focus(view.webview.id());
    }

    pub fn focused(&self) -> Option<Rc<View>> {
        self.focus.get().and_then(|id| self.view(id)).or_else(|| self.active_view())
    }

    fn set_cursor(&self, cursor: Cursor) {
        use winit::window::CursorIcon as I;
        self.window.set_cursor_visible(cursor != Cursor::None);
        self.window.set_cursor(match cursor {
            Cursor::Pointer => I::Pointer,
            Cursor::Text => I::Text,
            Cursor::VerticalText => I::VerticalText,
            Cursor::Wait => I::Wait,
            Cursor::Progress => I::Progress,
            Cursor::Help => I::Help,
            Cursor::Crosshair => I::Crosshair,
            Cursor::Move => I::Move,
            Cursor::NotAllowed => I::NotAllowed,
            Cursor::Grab => I::Grab,
            Cursor::Grabbing => I::Grabbing,
            Cursor::EwResize | Cursor::ColResize | Cursor::EResize | Cursor::WResize => I::EwResize,
            Cursor::NsResize | Cursor::RowResize | Cursor::NResize | Cursor::SResize => I::NsResize,
            Cursor::ZoomIn => I::ZoomIn,
            Cursor::ZoomOut => I::ZoomOut,
            _ => I::Default,
        });
    }

    // ---- timers --------------------------------------------------------------------------

    pub fn after(&self, delay: Duration, timer: Timer) {
        self.timers.borrow_mut().push((Instant::now() + delay, timer));
    }

    /// Runs what is due and says when to come back.
    pub fn run_timers(&self) -> Option<Instant> {
        let now = Instant::now();
        let due: Vec<Timer> = self.timers.borrow_mut().extract_if(.., |(at, _)| *at <= now).map(|(_, t)| t).collect();
        for timer in due {
            match timer {
                Timer::MeasurePopup => self.measure_popup(),
                Timer::Api => self.api.tick(self),
            }
        }
        self.timers.borrow().iter().map(|(at, _)| *at).min()
    }
}

fn fill(gl: &glow::Context, rect: Rect<i32, euclid::UnknownUnit>, gray: f32) {
    use glow::HasContext;
    unsafe {
        gl.clear_color(gray, gray, gray, 1.0);
        gl.scissor(rect.origin.x, rect.origin.y, rect.width(), rect.height());
        gl.enable(glow::SCISSOR_TEST);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.disable(glow::SCISSOR_TEST);
    }
}

/// What a person typed in the address bar: an address, or words to search for.
pub fn address(text: &str) -> Url {
    let is_known = |u: &Url| matches!(u.scheme(), "http" | "https" | "file" | "data" | "about" | "chrome-extension" | "oxbow");
    if let Some(url) = Url::parse(text).ok().filter(is_known) {
        return url;
    }
    let host = text.split(['/', '?', '#']).next().unwrap_or("");
    let name = host.split(':').next().unwrap_or("");
    if !text.contains(' ') && (name.contains('.') || name == "localhost") {
        let local = name == "localhost" || name.parse::<std::net::Ipv4Addr>().is_ok();
        let scheme = if local { "http" } else { "https" };
        if let Ok(url) = Url::parse(&format!("{scheme}://{text}")) {
            return url;
        }
    }
    Url::parse_with_params("https://html.duckduckgo.com/html/", [("q", text)]).unwrap()
}

/// Stops a request, as if the network had failed.
pub fn block(load: WebResourceLoad) {
    let url = load.request().url.clone().into_url();
    load.intercept(WebResourceResponse::new(url)).cancel();
}

/// Sends a request elsewhere or edits its headers. Uses our patch in `servo-net`.
pub fn change(load: WebResourceLoad, url: Option<Url>, mut headers: HeaderMap) {
    let url = url.unwrap_or_else(|| load.request().url.clone().into_url());
    headers.insert("x-oxbow-change-request", HeaderValue::from_static("1"));
    load.intercept(WebResourceResponse::new(url).headers(headers).status_code(StatusCode::OK)).finish();
}

impl WebViewDelegate for Browser {
    fn notify_new_frame_ready(&self, webview: WebView) {
        webview.paint();
        self.window.request_redraw();
    }

    fn notify_url_changed(&self, webview: WebView, url: Url) {
        let Some(view) = self.view(webview.id()) else { return };
        let changed = view.url.replace(Some(url.clone())).as_ref() != Some(&url);
        if let Kind::Tab(id) = view.kind {
            if changed {
                self.api.event(self, "tabs.onUpdated", json!([id, { "url": url }, self.tab_json(id)]));
            }
            self.update_toolbar();
        }
    }

    fn notify_page_title_changed(&self, webview: WebView, title: Option<String>) {
        if let Some(Kind::Tab(id)) = self.view(webview.id()).map(|v| v.kind.clone()) {
            self.api.event(self, "tabs.onUpdated", json!([id, { "title": title }, self.tab_json(id)]));
            self.update_toolbar();
        }
    }

    fn notify_load_status_changed(&self, webview: WebView, status: LoadStatus) {
        let Some(view) = self.view(webview.id()) else { return };
        view.loading.set(!matches!(status, LoadStatus::Complete | LoadStatus::Stopped));
        match &view.kind {
            Kind::Tab(id) => self.api.tab_status(self, *id, status),
            Kind::Background(ext) if status == LoadStatus::Complete => self.api.background_ready(self, ext),
            Kind::Popup(_) if status == LoadStatus::Complete => {
                for delay in [0, 150, 500, 1500] {
                    self.after(Duration::from_millis(delay), Timer::MeasurePopup);
                }
            },
            Kind::Toolbar if status == LoadStatus::Complete => {
                self.toolbar_state.borrow_mut().clear();
            },
            _ => {},
        }
        self.update_toolbar();
    }

    fn notify_history_changed(&self, _: WebView, _: Vec<Url>, _: usize) {
        self.update_toolbar();
    }

    fn notify_cursor_changed(&self, webview: WebView, cursor: Cursor) {
        if self.pointed.get() == Some(webview.id()) {
            self.set_cursor(cursor);
        }
    }

    fn notify_closed(&self, webview: WebView) {
        match self.view(webview.id()).map(|v| v.kind.clone()) {
            Some(Kind::Tab(id)) => self.close_tab(id),
            Some(_) => self.close_view(webview.id()),
            None => {},
        }
    }

    fn notify_crashed(&self, webview: WebView, reason: String, backtrace: Option<String>) {
        let kind = self.view(webview.id()).map(|v| v.kind.clone());
        eprintln!("[crash] {kind:?}: {reason}\n{}", backtrace.unwrap_or_default());
    }

    fn request_navigation(&self, webview: WebView, request: NavigationRequest) {
        // Links in an extension popup open in a tab, not inside the popup.
        let popup = self.view(webview.id()).is_some_and(|v| matches!(v.kind, Kind::Popup(_)));
        if popup && matches!(request.url.scheme(), "http" | "https") {
            let url = request.url.clone();
            request.deny();
            self.new_tab(url, true);
        } else {
            request.allow();
        }
    }

    fn request_create_new(&self, _: WebView, request: CreateNewWebViewRequest) {
        let id = self.next_tab.replace(self.next_tab.get() + 1);
        let kind = Kind::Tab(id);
        let size = self.place(&kind).size;
        let context = Rc::new(self.window_context.offscreen_context(PhysicalSize::new(size.width as u32, size.height as u32)));
        self.adopt(request.builder(context.clone()), context, kind, None);
        self.insert_tab(id, true);
    }

    fn show_embedder_control(&self, webview: WebView, control: EmbedderControl) {
        let Some(view) = self.view(webview.id()) else { return };
        let origin = view.rect.get().origin.to_vector();
        match control {
            EmbedderControl::SimpleDialog(SimpleDialog::Prompt(mut dialog)) if dialog.message().starts_with(&self.token) => {
                let answer = match serde_json::from_str(&dialog.message()[self.token.len()..]) {
                    Ok(call) => self.api.call(self, &view, call),
                    Err(error) => json!({ "e": error.to_string() }),
                };
                dialog.set_current_value(&answer.to_string());
                dialog.confirm();
            },
            EmbedderControl::SimpleDialog(dialog) => {
                if !matches!(view.kind, Kind::Tab(_) | Kind::Popup(_)) {
                    return; // Dropping it answers with the default.
                }
                self.dialogs.borrow_mut().push(match dialog {
                    SimpleDialog::Alert(d) => Dialog::Alert(d),
                    SimpleDialog::Confirm(d) => Dialog::Confirm(d),
                    SimpleDialog::Prompt(d) => Dialog::Prompt(d),
                });
                self.update_toolbar();
            },
            EmbedderControl::SelectElement(select) => {
                let selected = select.selected_options();
                let row = |o: &servo::SelectElementOption| json!({
                    "id": o.id, "label": o.label, "disabled": o.is_disabled, "checked": selected.contains(&o.id),
                });
                let mut items = Vec::new();
                for option in select.options() {
                    match option {
                        SelectElementOptionOrOptgroup::Option(option) => items.push(row(option)),
                        SelectElementOptionOrOptgroup::Optgroup { label, options } => {
                            items.push(json!({ "label": label, "disabled": true }));
                            items.extend(options.iter().map(row));
                        },
                    }
                }
                let area = select.position().to_f32();
                let at = DevicePoint::new(area.min.x, area.max.y) + origin;
                self.open_menu(Menu::Select(select), items, at, area.width());
            },
            EmbedderControl::ContextMenu(menu) if matches!(view.kind, Kind::Tab(_) | Kind::Popup(_)) => {
                let mut items: Vec<Value> = menu.items().iter().enumerate().map(|(index, item)| match item {
                    ContextMenuItem::Item { label, enabled, .. } => json!({ "id": index, "label": label, "disabled": !enabled }),
                    ContextMenuItem::Separator => json!({ "separator": true }),
                }).collect();
                let info = menu.element_info();
                let page = view.url.borrow().clone();
                items.extend(self.api.menu_items(info.link_url.is_some(), info.image_url.is_some(), page.as_ref()));
                let at = menu.position().min.to_f32() + origin;
                let view = webview.id();
                self.open_menu(Menu::Page { menu, view }, items, at, 0.0);
            },
            _ => {},
        }
    }

    fn hide_embedder_control(&self, _: WebView, id: EmbedderControlId) {
        let open = self.menu.borrow().as_ref().is_some_and(|(menu, _)| match menu {
            Menu::Select(select) => select.id() == id,
            Menu::Page { menu, .. } => menu.id() == id,
        });
        if open {
            self.close_menu();
        }
    }

    fn load_web_resource(&self, webview: WebView, load: WebResourceLoad) {
        if let Some(view) = self.view(webview.id()) {
            self.api.request(self, &view, load);
        }
    }

    fn show_console_message(&self, webview: WebView, level: ConsoleLogLevel, message: String) {
        let kind = self.view(webview.id()).map(|v| v.kind.clone());
        if self.options.verbose || matches!(level, ConsoleLogLevel::Error) && !matches!(kind, Some(Kind::Tab(_))) {
            let kind = kind.map_or("closed".into(), |k| format!("{k:?}"));
            println!("[{kind}] {level:?}: {message}");
        }
    }
}

/// Lets extension pages read from the hosts in their manifest, or granted later.
pub fn host_access(id: &str, url: &Url) -> bool {
    ext::find(id).is_some_and(|e| e.hosts.matches(url))
}
