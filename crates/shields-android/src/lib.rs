//! The Shields library of the Android browser. Java opens it and shows its
//! panel, and Chromium's C++ asks it about every request, all in one process.

use std::{
    ffi::{CStr, c_char},
    sync::OnceLock,
};

use jni::{
    JNIEnv,
    objects::{JClass, JString},
    sys::{jboolean, jint},
};
use oxbow_shields::{Decision, RequestInfo, Shields};

static SHIELDS: OnceLock<Shields> = OnceLock::new();

/// Whether a request has to be stopped. Allows everything until Java has
/// opened Shields.
///
/// `page_url` is only the site of the tab, which is all Chromium knows here.
///
/// # Safety
/// All arguments must be valid C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn oxbow_shields_blocks(
    url: *const c_char,
    page_url: *const c_char,
    kind: *const c_char,
    method: *const c_char,
) -> bool {
    let Some(shields) = SHIELDS.get() else {
        return false;
    };
    // SAFETY: the caller promises valid C strings.
    let text = |p| unsafe { CStr::from_ptr(p) }.to_str().ok();
    let (Some(url), Some(page_url), Some(kind), Some(method)) =
        (text(url), text(page_url), text(kind), text(method))
    else {
        return false;
    };
    // Blocked requests are counted per site here, so opening a page has to
    // clear the count of its site.
    let url = if kind == "document" { page_url } else { url };
    let block = shields.decide(RequestInfo {
        url,
        page_url,
        kind,
        method,
    }) == Decision::Block;
    // Android ends apps without telling them, so the total is saved on the way.
    if block && shields.blocked_total().is_multiple_of(20) {
        save();
    }
    block
}

/// How many requests Shields has stopped, ever and since the browser started.
///
/// # Safety
/// Both arguments must point to a writable number.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn oxbow_shields_counts(total: *mut u64, session: *mut u64) {
    let Some(shields) = SHIELDS.get() else {
        return;
    };
    // SAFETY: the caller promises writable numbers.
    unsafe {
        *total = shields.blocked_total();
        *session = shields.blocked_this_session();
    }
    save();
}

/// Writes the total to disk without holding up the caller.
fn save() {
    std::thread::spawn(|| SHIELDS.get().map(Shields::save));
}

macro_rules! export {
    ($name:ident, |$env:ident $(, $arg:ident: $ty:ty)*| $(-> $ret:ty)? $body:block) => {
        #[unsafe(no_mangle)]
        pub extern "system" fn $name<'a>(
            #[allow(unused_mut, unused_variables)] mut $env: JNIEnv<'a>,
            _class: JClass<'a>,
            $($arg: $ty),*
        ) $(-> $ret)? $body
    };
}

fn text(env: &mut JNIEnv, value: &JString) -> String {
    env.get_string(value).map(Into::into).unwrap_or_default()
}

export!(
    Java_org_chromium_chrome_browser_toolbar_top_OxbowShields_nativeOpen,
    |env, dir: JString<'a>| {
        let dir = text(&mut env, &dir);
        SHIELDS.get_or_init(|| Shields::open(dir));
    }
);

export!(
    Java_org_chromium_chrome_browser_toolbar_top_OxbowShields_nativeReloadLists,
    |env| {
        if let Some(shields) = SHIELDS.get() {
            shields.reload_lists();
        }
    }
);

export!(
    Java_org_chromium_chrome_browser_toolbar_top_OxbowShields_nativeIsEnabled,
    |env, page: JString<'a>| -> jboolean {
        let page = text(&mut env, &page);
        SHIELDS.get().is_none_or(|s| s.enabled_for(&page)).into()
    }
);

export!(
    Java_org_chromium_chrome_browser_toolbar_top_OxbowShields_nativeSetEnabled,
    |env, page: JString<'a>, enabled: jboolean| -> jboolean {
        let page = text(&mut env, &page);
        SHIELDS
            .get()
            .is_some_and(|s| s.set_enabled_for(&page, enabled != 0).is_ok())
            .into()
    }
);

export!(
    Java_org_chromium_chrome_browser_toolbar_top_OxbowShields_nativeBlockedOn,
    |env, page: JString<'a>| -> jint {
        let page = text(&mut env, &page);
        SHIELDS
            .get()
            .map_or(0, |s| s.blocked_on(&page))
            .try_into()
            .unwrap_or(jint::MAX)
    }
);
