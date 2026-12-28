//! The built-in extension that draws the Shields panel and the new tab page,
//! and the private address through which it talks to Shields.

use std::{
    borrow::Cow,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use cef::*;
use oxbow_shields::Shields;

/// Follows from the `key` in `ui/manifest.json`.
pub const EXTENSION_ID: &str = "odecjekdllhfpeciklnjefnjfolbifem";
pub const HOST: &str = "shields.oxbow.internal";

macro_rules! files {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_bytes!(concat!("../ui/", $name)))),*]
    };
}

const FILES: &[(&str, &[u8])] = files![
    "manifest.json",
    "shields.js",
    "badge.js",
    "panel.html",
    "panel.css",
    "panel.js",
    "newtab.html",
    "newtab.css",
    "newtab.js",
    "ridges.svg",
    "icon.svg",
    "icon.png",
];

/// Writes the extension into the profile, since Chromium loads it from a folder.
/// With `has_button` the engine draws Shields itself, which leaves the
/// extension only the new tab page.
pub fn install(profile: &Path, has_button: bool) -> io::Result<PathBuf> {
    let dir = profile.join("Built-in UI");
    fs::create_dir_all(&dir)?;
    for (name, bytes) in FILES {
        let path = dir.join(name);
        let mut bytes = Cow::Borrowed(*bytes);
        if has_button && *name == "manifest.json" {
            bytes = without_shields(&bytes).into();
        }
        if fs::read(&path).ok().as_deref() != Some(&*bytes) {
            fs::write(path, bytes)?;
        }
    }
    Ok(dir)
}

fn without_shields(manifest: &[u8]) -> Vec<u8> {
    let mut manifest: serde_json::Value =
        serde_json::from_slice(manifest).expect("our own manifest");
    let fields = manifest.as_object_mut().expect("our own manifest");
    fields.remove("action");
    fields.remove("background");
    manifest.to_string().into_bytes()
}

/// Settings a new profile starts with. Chromium owns the file afterwards.
pub fn write_first_preferences(profile_dir: &Path) -> io::Result<()> {
    let prefs = serde_json::json!({
        "extensions": { "pinned_extensions": [EXTENSION_ID] },
        "NewTabPage": { "FooterVisible": false },
    });
    fs::create_dir_all(profile_dir)?;
    match fs::File::create_new(profile_dir.join("Preferences")) {
        Ok(file) => serde_json::to_writer(file, &prefs).map_err(Into::into),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

/// Only the built-in extension may use the private address. Without this any
/// website could read what was blocked or turn Shields off.
pub fn may_call(initiator: Option<&CefString>) -> bool {
    initiator.is_some_and(|i| {
        i.to_string().trim_end_matches('/') == format!("chrome-extension://{EXTENSION_ID}")
    })
}

pub fn is_api(url: &str) -> bool {
    url.split_once("://")
        .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
        .is_some_and(|host| host.split(':').next() == Some(HOST))
}

pub fn register(context: &RequestContext, shields: &Arc<Shields>) {
    context.register_scheme_handler_factory(
        Some(&CefString::from("https")),
        Some(&CefString::from(HOST)),
        Some(&mut ApiFactory::new(shields.clone())),
    );
}

wrap_scheme_handler_factory! {
    struct ApiFactory {
        shields: Arc<Shields>,
    }

    impl SchemeHandlerFactory {
        fn create(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _scheme: Option<&CefString>,
            request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            let request = request?;
            let url = CefString::from(&request.url()).to_string();
            let post = CefString::from(&request.method()).to_string() == "POST";
            let body = answer(&self.shields, &url, post).into_bytes();
            Some(JsonReply::new(body.into(), Arc::default()))
        }
    }
}

wrap_resource_handler! {
    struct JsonReply {
        body: Arc<[u8]>,
        sent: Arc<AtomicUsize>,
    }

    impl ResourceHandler {
        fn open(
            &self,
            _request: Option<&mut Request>,
            handle_request: Option<&mut i32>,
            _callback: Option<&mut Callback>,
        ) -> i32 {
            if let Some(now) = handle_request {
                *now = 1;
            }
            1
        }

        fn response_headers(
            &self,
            response: Option<&mut Response>,
            response_length: Option<&mut i64>,
            _redirect_url: Option<&mut CefString>,
        ) {
            if let Some(response) = response {
                response.set_status(200);
                response.set_mime_type(Some(&CefString::from("application/json")));
                let origin = format!("chrome-extension://{EXTENSION_ID}");
                for (name, value) in [
                    ("Access-Control-Allow-Origin", origin.as_str()),
                    ("Cache-Control", "no-store"),
                ] {
                    response.set_header_by_name(
                        Some(&CefString::from(name)),
                        Some(&CefString::from(value)),
                        1,
                    );
                }
            }
            if let Some(length) = response_length {
                *length = self.body.len() as i64;
            }
        }

        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        fn read(
            &self,
            data_out: *mut u8,
            bytes_to_read: i32,
            bytes_read: Option<&mut i32>,
            _callback: Option<&mut ResourceReadCallback>,
        ) -> i32 {
            let rest = &self.body[self.sent.load(Ordering::Relaxed)..];
            let count = rest.len().min(usize::try_from(bytes_to_read).unwrap_or(0));
            // SAFETY: Chromium passes a buffer of `bytes_to_read` bytes, and
            // `count` is at most that and at most what is left of the body.
            unsafe { std::ptr::copy_nonoverlapping(rest.as_ptr(), data_out, count) };
            self.sent.fetch_add(count, Ordering::Relaxed);
            if let Some(read) = bytes_read {
                *read = count as i32;
            }
            i32::from(count > 0)
        }
    }
}

/// `GET /state?url=` reports, `POST /enable?url=` and `/disable?url=` change.
fn answer(shields: &Shields, url: &str, post: bool) -> String {
    let (action, page) = match url::Url::parse(url) {
        Ok(url) => (
            url.path().to_owned(),
            url.query_pairs()
                .find_map(|(k, v)| (k == "url").then(|| v.into_owned()))
                .unwrap_or_default(),
        ),
        Err(_) => Default::default(),
    };
    if post
        && matches!(action.as_str(), "/enable" | "/disable")
        && let Err(e) = shields.set_enabled_for(&page, action == "/enable")
    {
        eprintln!("oxbow: Shields choice not saved: {e}");
    }
    serde_json::json!({
        "enabled": shields.enabled_for(&page),
        "blocked": shields.blocked_on(&page),
        "total": shields.blocked_total(),
        "session": shields.blocked_this_session(),
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_the_private_address_only() {
        assert!(is_api("https://shields.oxbow.internal/state?url=x"));
        assert!(is_api("https://shields.oxbow.internal:443/"));
        assert!(!is_api("https://shields.oxbow.internal.evil.example/"));
        assert!(!is_api("https://evil.example/shields.oxbow.internal/"));
    }
}
