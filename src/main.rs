//! Oxbow on Servo: a small browser on the Servo engine that runs Chrome extensions.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod api;
mod browser;
mod dnr;
mod ext;
mod protocol;

use std::error::Error;
use std::path::PathBuf;
use std::rc::Rc;
use std::str::FromStr;
use std::time::{Duration, Instant};

use servo::{
    ClipboardAction, Code, EventLoopWaker, InputEvent, Key, KeyState, KeyboardEvent, Location,
    Modifiers, MouseButton, MouseButtonAction, MouseButtonEvent, NamedKey, Opts, Preferences,
    RenderingContext, ServoBuilder, WheelDelta, WheelEvent, WheelMode, WindowRenderingContext,
};
use servo::protocol_handler::ProtocolRegistry;
use url::Url;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyLocation, ModifiersState, PhysicalKey};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::Window;

use browser::{Browser, Kind, Options, address};

const HELP: &str = "\
oxbow-servo [options] [address…]
  --load-extension=PATH[,PATH]  load an unpacked extension, .crx or .zip
  --profile=DIR                 where settings and extension data are kept
  --size=WxH                    window size
  --verbose                     print console messages of every page
  --screenshot=FILE --after=SECONDS   save the window as PNG and quit";

struct Args {
    extensions: Vec<PathBuf>,
    urls: Vec<Url>,
    profile: PathBuf,
    size: (u32, u32),
    verbose: bool,
    screenshot: Option<(PathBuf, f32)>,
}

fn parse_args() -> Result<Args, String> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    let mut args = Args {
        extensions: vec![], urls: vec![], profile: home.join(".oxbow-servo"), size: (1280, 800), verbose: false, screenshot: None,
    };
    let (mut file, mut after) = (None, 5.0);
    for arg in std::env::args().skip(1) {
        let (name, value) = arg.split_once('=').unwrap_or((&arg, ""));
        match name {
            "--load-extension" => args.extensions.extend(value.split(',').filter(|p| !p.is_empty()).map(PathBuf::from)),
            "--profile" => args.profile = value.into(),
            "--size" => args.size = value.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).ok_or("--size=WxH")?,
            "--verbose" => args.verbose = true,
            "--screenshot" => file = Some(PathBuf::from(value)),
            "--after" => after = value.parse().map_err(|_| "--after=SECONDS")?,
            "--help" | "-h" => return Err(HELP.into()),
            _ if name.starts_with("--") => return Err(format!("Unknown option {name}\n{HELP}")),
            _ => args.urls.push(address(&arg)),
        }
    }
    args.screenshot = file.map(|f| (f, after));
    Ok(args)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = match parse_args() {
        Ok(args) => args,
        Err(text) => { eprintln!("{text}"); std::process::exit(2) },
    };
    std::fs::create_dir_all(&args.profile)?;
    rustls::crypto::aws_lc_rs::default_provider().install_default().expect("crypto provider");
    servo_url::extension::set_host_access(browser::host_access);
    let event_loop = EventLoop::with_user_event().build()?;
    let waker = Waker(event_loop.create_proxy());
    let quit_at = args.screenshot.as_ref().map(|(_, s)| Instant::now() + Duration::from_secs_f32(*s));
    let mut app = App { args, waker, browser: None, modifiers: Default::default(), quit_at };
    event_loop.run_app(&mut app)?;
    if let Some(browser) = app.browser.take() {
        browser.shut_down();
    }
    // Servo's helper threads can outlive it and trip over C++ destructors that run at a normal
    // exit, so leave without running those. Everything of ours is on disk by now.
    #[cfg(unix)]
    unsafe { libc::_exit(0) }
    #[cfg(not(unix))]
    Ok(())
}

struct App {
    args: Args,
    waker: Waker,
    browser: Option<Rc<Browser>>,
    modifiers: ModifiersState,
    quit_at: Option<Instant>,
}

impl App {
    fn start(&mut self, event_loop: &ActiveEventLoop) -> Result<(), Box<dyn Error>> {
        let (width, height) = self.args.size;
        let attributes = Window::default_attributes().with_title("Oxbow on Servo").with_inner_size(LogicalSize::new(width, height));
        let window = event_loop.create_window(attributes)?;
        let context = WindowRenderingContext::new(event_loop.display_handle()?, window.window_handle()?, window.inner_size())
            .map_err(|e| format!("no OpenGL: {e:?}"))?;
        let context = Rc::new(context);
        let _ = context.make_current();

        let mut protocols = ProtocolRegistry::default();
        protocols.register("chrome-extension", protocol::ExtensionProtocol).map_err(|e| format!("{e:?}"))?;
        protocols.register("oxbow", protocol::OxbowProtocol).map_err(|e| format!("{e:?}"))?;
        // Things Chrome has and extensions rely on, which Servo still keeps behind switches.
        let preferences = Preferences {
            dom_adoptedstylesheet_enabled: true,
            dom_async_clipboard_enabled: true,
            dom_indexeddb_enabled: true,
            dom_intersection_observer_enabled: true,
            dom_fontface_enabled: true,
            dom_offscreen_canvas_enabled: true,
            dom_permissions_enabled: true,
            dom_notification_enabled: true,
            dom_web_animations_enabled: true,
            dom_exec_command_enabled: true,
            dom_visual_viewport_enabled: true,
            layout_css_container_queries_enabled: true,
            layout_css_columns_enabled: true,
            ..Default::default()
        };
        let opts = Opts { config_dir: Some(self.args.profile.join("servo")), ..Default::default() };
        let servo = ServoBuilder::default()
            .opts(opts)
            .preferences(preferences)
            .protocol_registry(protocols)
            .event_loop_waker(self.waker.clone_box())
            .build();
        servo.setup_logging();

        let options = Options { profile: self.args.profile.clone(), verbose: self.args.verbose };
        let browser = Browser::new(window, servo, context, options);
        let mut extensions = browser.api.added();
        extensions.append(&mut self.args.extensions);
        browser.start(&extensions, std::mem::take(&mut self.args.urls));
        self.browser = Some(browser);
        Ok(())
    }

    fn key(&self, browser: &Browser, event: &winit::event::KeyEvent) {
        let pressed = event.state == ElementState::Pressed;
        let command = if cfg!(target_os = "macos") { self.modifiers.super_key() } else { self.modifiers.control_key() };
        let Some(view) = browser.focused() else { return };
        if let (true, winit::keyboard::Key::Character(text)) = (pressed && command, &event.logical_key) {
            let active = browser.active_view();
            match text.to_lowercase().as_str() {
                "t" => { browser.new_tab(Url::parse(browser::NEW_TAB).unwrap(), true); return },
                "w" => return browser.close_tab(browser.active.get()),
                "r" => return active.into_iter().for_each(|v| v.webview.reload()),
                "l" => {
                    if let Some(bar) = browser.find(&Kind::Toolbar) {
                        browser.set_focus(bar.webview.id());
                        bar.webview.evaluate_javascript("window.focusAddress?.()", |_| {});
                    }
                    return;
                },
                "c" => { view.webview.notify_input_event(InputEvent::EditingAction(ClipboardAction::Copy)); return },
                "x" => { view.webview.notify_input_event(InputEvent::EditingAction(ClipboardAction::Cut)); return },
                "v" => { view.webview.notify_input_event(InputEvent::EditingAction(ClipboardAction::Paste)); return },
                _ => {},
            }
        }
        if pressed && matches!(event.logical_key, winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape)) && matches!(view.kind, Kind::Popup(_) | Kind::Menu) {
            return browser.close_popups();
        }
        let state = if pressed { KeyState::Down } else { KeyState::Up };
        let location = match event.location {
            KeyLocation::Standard => Location::Standard,
            KeyLocation::Left => Location::Left,
            KeyLocation::Right => Location::Right,
            KeyLocation::Numpad => Location::Numpad,
        };
        view.webview.notify_input_event(InputEvent::Keyboard(KeyboardEvent::new_without_event(
            state, key_name(&event.logical_key), key_code(&event.physical_key), location, self.modifiers(), event.repeat, false,
        )));
    }

    fn modifiers(&self) -> Modifiers {
        let mut out = Modifiers::empty();
        out.set(Modifiers::SHIFT, self.modifiers.shift_key());
        out.set(Modifiers::CONTROL, self.modifiers.control_key());
        out.set(Modifiers::ALT, self.modifiers.alt_key());
        out.set(Modifiers::META, self.modifiers.super_key());
        out
    }
}

/// winit and keyboard-types both use the names of the W3C spec, apart from the Meta key.
fn key_name(key: &winit::keyboard::Key) -> Key {
    match key {
        winit::keyboard::Key::Character(text) => Key::Character(text.to_string()),
        winit::keyboard::Key::Named(winit::keyboard::NamedKey::Space) => Key::Character(" ".into()),
        winit::keyboard::Key::Named(named) => {
            let name = format!("{named:?}").replace("Super", "Meta");
            Key::Named(NamedKey::from_str(&name).unwrap_or(NamedKey::Unidentified))
        },
        _ => Key::Named(NamedKey::Unidentified),
    }
}

fn key_code(key: &PhysicalKey) -> Code {
    match key {
        PhysicalKey::Code(code) => Code::from_str(&format!("{code:?}").replace("Super", "Meta")).unwrap_or(Code::Unidentified),
        PhysicalKey::Unidentified(_) => Code::Unidentified,
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.browser.is_none()
            && let Err(error) = self.start(event_loop)
        {
            eprintln!("Could not start: {error}");
            event_loop.exit();
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, _: Wake) {
        if let Some(browser) = &self.browser {
            browser.servo.spin_event_loop();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(browser) = &self.browser else { return };
        let mut next = browser.run_timers();
        if let Some(at) = self.quit_at {
            if Instant::now() >= at {
                self.quit_at = None;
                let (path, _) = self.args.screenshot.as_ref().unwrap();
                browser.draw();
                match browser.window_image().map(|image| image.save(path)) {
                    Some(Ok(())) => println!("saved {}", path.display()),
                    other => eprintln!("no screenshot: {other:?}"),
                }
                return event_loop.exit();
            }
            next = Some(next.map_or(at, |n| n.min(at)));
        }
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: winit::window::WindowId, event: WindowEvent) {
        let Some(browser) = self.browser.clone() else { return };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                browser.draw();
                browser.present();
            },
            WindowEvent::Resized(_) => browser.resized(),
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::KeyboardInput { event, .. } => self.key(&browser, &event),
            WindowEvent::CursorMoved { position, .. } => browser.mouse_moved(position.x as f32, position.y as f32),
            WindowEvent::MouseInput { state, button, .. } => {
                let button = match button {
                    winit::event::MouseButton::Left => MouseButton::Primary,
                    winit::event::MouseButton::Right => MouseButton::Secondary,
                    winit::event::MouseButton::Middle => MouseButton::Auxiliary,
                    winit::event::MouseButton::Back => MouseButton::Back,
                    winit::event::MouseButton::Forward => MouseButton::Forward,
                    winit::event::MouseButton::Other(n) => MouseButton::Other(n),
                };
                if let Some((view, point)) = browser.target() {
                    let down = state == ElementState::Pressed;
                    if down {
                        browser.pressed(&view);
                    }
                    let action = if down { MouseButtonAction::Down } else { MouseButtonAction::Up };
                    view.webview.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(action, button, point.into())));
                }
            },
            WindowEvent::MouseWheel { delta, .. } => {
                let (x, y, mode) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => ((x * 76.0) as f64, (y * 76.0) as f64, WheelMode::DeltaPixel),
                    MouseScrollDelta::PixelDelta(p) => (p.x, p.y, WheelMode::DeltaPixel),
                };
                if let Some((view, point)) = browser.target() {
                    view.webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(WheelDelta { x, y, z: 0.0, mode }, point.into(), self.modifiers())));
                }
            },
            _ => {},
        }
        browser.servo.spin_event_loop();
    }
}

#[derive(Debug)]
struct Wake;

#[derive(Clone)]
struct Waker(EventLoopProxy<Wake>);

impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }
    fn wake(&self) {
        // Fails only while the program is closing.
        let _ = self.0.send_event(Wake);
    }
}
