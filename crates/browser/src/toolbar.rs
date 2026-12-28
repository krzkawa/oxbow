//! Connects Shields to the button beside the address bar. Only Oxbow's own
//! engine has that button (engine/shields-button.patch), so its functions are
//! looked up at run time and the stock engine keeps working without them.

use std::{
    ffi::{CStr, c_char, c_int},
    sync::{Arc, OnceLock},
};

use libloading::Library;
use oxbow_shields::Shields;

/// The same as `CefOxbowShieldsState` in the engine.
#[repr(C)]
struct State {
    enabled: i64,
    blocked: i64,
    total: i64,
}

type StateFn = unsafe extern "C" fn(*const c_char, *mut State);
type EnableFn = unsafe extern "C" fn(*const c_char, c_int);
type ConnectFn = unsafe extern "C" fn(StateFn, EnableFn);
type ChangedFn = unsafe extern "C" fn();

struct Connection {
    shields: Arc<Shields>,
    changed: ChangedFn,
}

static CONNECTION: OnceLock<Connection> = OnceLock::new();

/// Call before the first window opens. Returns whether the engine has the button.
pub fn connect(shields: &Arc<Shields>) -> bool {
    let Some((connect, changed)) = engine_functions() else {
        return false;
    };
    CONNECTION.get_or_init(|| Connection {
        shields: shields.clone(),
        changed,
    });
    // SAFETY: the engine declares it with this signature and only stores the
    // two functions, which live as long as the program.
    unsafe { connect(state, enable) };
    true
}

/// Makes the button show new counts. Does nothing on the stock engine.
pub fn changed() {
    if let Some(connection) = CONNECTION.get() {
        // SAFETY: takes nothing and may be called on any thread.
        unsafe { (connection.changed)() };
    }
}

fn engine_functions() -> Option<(ConnectFn, ChangedFn)> {
    #[cfg(unix)]
    let engine: Library = libloading::os::unix::Library::this().into();
    #[cfg(windows)]
    let engine: Library = libloading::os::windows::Library::open_already_loaded("libcef.dll")
        .ok()?
        .into();
    // SAFETY: both have these signatures in the engine, which stays loaded
    // until the process ends.
    unsafe {
        Some((
            *engine.get(b"cef_oxbow_shields_connect\0").ok()?,
            *engine.get(b"cef_oxbow_shields_changed\0").ok()?,
        ))
    }
}

unsafe extern "C" fn state(url: *const c_char, state: *mut State) {
    if let Some(Connection { shields, .. }) = CONNECTION.get() {
        // SAFETY: the engine passes a C string and a struct it owns.
        let (url, state) = unsafe { (CStr::from_ptr(url).to_string_lossy(), &mut *state) };
        *state = State {
            enabled: shields.enabled_for(&url).into(),
            blocked: shields.blocked_on(&url).into(),
            total: shields.blocked_total().try_into().unwrap_or(i64::MAX),
        };
    }
}

unsafe extern "C" fn enable(url: *const c_char, enabled: c_int) {
    if let Some(Connection { shields, .. }) = CONNECTION.get() {
        // SAFETY: the engine passes a C string.
        let url = unsafe { CStr::from_ptr(url) }.to_string_lossy();
        if let Err(e) = shields.set_enabled_for(&url, enabled != 0) {
            eprintln!("oxbow: Shields choice not saved: {e}");
        }
    }
}
