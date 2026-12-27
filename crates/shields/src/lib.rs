//! Decides which requests a page may make. Knows nothing about the browser
//! engine, so it can be tested without one and shared with an Android build.

mod params;
mod settings;
#[cfg(feature = "download")]
pub mod update;

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
};

use adblock::{
    Engine,
    lists::{FilterSet, ParseOptions},
    request::Request,
};
use url::Url;

pub use params::strip_tracking_params;
use settings::Settings;

const MAX_PAGES: usize = 1000;
const STARTER_RULES: &str = include_str!("starter.txt");

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Block,
    /// Load this URL instead of the requested one.
    Rewrite(String),
}

#[derive(Debug, Clone, Copy)]
pub struct RequestInfo<'a> {
    pub url: &'a str,
    /// Address of the page in the tab, not of the frame that asked.
    pub page_url: &'a str,
    /// Filter-list resource type, such as `script` or `image`.
    pub kind: &'a str,
    pub method: &'a str,
}

pub struct Shields {
    engine: RwLock<Arc<Engine>>,
    settings: Mutex<Settings>,
    /// Blocked requests by page address, for pages opened since the start.
    blocked: Mutex<HashMap<String, u32>>,
    /// Running total when the browser started.
    total_at_start: u64,
    first_run: bool,
    dir: PathBuf,
}

impl Shields {
    /// Loads settings and downloaded filter lists from `dir`.
    pub fn open(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        let first_run = !dir.exists();
        // Marks the first run as done.
        let _ = fs::create_dir_all(&dir);
        let settings = Settings::load(&dir);
        Self {
            engine: RwLock::new(Arc::new(build_engine(&dir))),
            total_at_start: settings.blocked_total,
            settings: Mutex::new(settings),
            blocked: Mutex::default(),
            first_run,
            dir,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Rebuilds the engine from the lists on disk.
    pub fn reload_lists(&self) {
        let engine = Arc::new(build_engine(&self.dir));
        *self.engine.write().unwrap() = engine;
    }

    pub fn decide(&self, req: RequestInfo<'_>) -> Decision {
        if !is_web(req.url) {
            return Decision::Allow;
        }

        // A navigation is judged by where it goes: the page being left has no say.
        if req.kind == "document" {
            self.blocked.lock().unwrap().remove(page_key(req.url));
            if !self.enabled_for(req.url) || !req.method.eq_ignore_ascii_case("GET") {
                return Decision::Allow;
            }
            return strip_tracking_params(req.url).map_or(Decision::Allow, Decision::Rewrite);
        }

        if !is_web(req.page_url) || !self.enabled_for(req.page_url) {
            return Decision::Allow;
        }
        let Ok(request) = Request::new(req.url, req.page_url, req.kind, req.method) else {
            return Decision::Allow;
        };
        let result = self.engine().check_network_request(&request);
        if result.important || (result.filter.is_some() && result.exception.is_none()) {
            self.count_blocked(req.page_url);
            return Decision::Block;
        }
        result
            .rewritten_url
            .map_or(Decision::Allow, Decision::Rewrite)
    }

    /// CSS that hides ad placeholders on `page_url`, if there is any.
    pub fn hiding_css(&self, page_url: &str) -> Option<String> {
        if !is_web(page_url) || !self.enabled_for(page_url) {
            return None;
        }
        let mut selectors: Vec<_> = self
            .engine()
            .url_cosmetic_resources(page_url)
            .hide_selectors
            .into_iter()
            .collect();
        if selectors.is_empty() {
            return None;
        }
        selectors.sort_unstable();
        // One rule per selector: a selector the engine can't parse would
        // otherwise drop the whole group.
        Some(
            selectors
                .iter()
                .map(|s| format!("{s}{{display:none!important}}\n"))
                .collect(),
        )
    }

    pub fn enabled_for(&self, page_url: &str) -> bool {
        host(page_url).is_none_or(|h| !self.settings.lock().unwrap().is_disabled(&h))
    }

    /// Turns Shields on or off for the site of `page_url` and saves the choice.
    pub fn set_enabled_for(&self, page_url: &str, enabled: bool) -> std::io::Result<()> {
        let Some(host) = host(page_url) else {
            return Ok(());
        };
        let mut settings = self.settings.lock().unwrap();
        settings.set_disabled(host, !enabled);
        settings.save(&self.dir)
    }

    /// Whether this profile was created by this start of the browser.
    pub fn is_first_run(&self) -> bool {
        self.first_run
    }

    /// Requests blocked on `page_url` since it was last opened.
    pub fn blocked_on(&self, page_url: &str) -> u32 {
        let blocked = self.blocked.lock().unwrap();
        blocked.get(page_key(page_url)).copied().unwrap_or(0)
    }

    pub fn blocked_total(&self) -> u64 {
        self.settings.lock().unwrap().blocked_total
    }

    pub fn blocked_this_session(&self) -> u64 {
        self.blocked_total() - self.total_at_start
    }

    /// Writes the running total to disk. Call before quitting.
    pub fn save(&self) -> std::io::Result<()> {
        self.settings.lock().unwrap().save(&self.dir)
    }

    fn count_blocked(&self, page_url: &str) {
        self.settings.lock().unwrap().blocked_total += 1;
        let mut blocked = self.blocked.lock().unwrap();
        if blocked.len() >= MAX_PAGES {
            blocked.clear();
        }
        *blocked.entry(page_key(page_url).to_owned()).or_default() += 1;
    }

    fn engine(&self) -> Arc<Engine> {
        self.engine.read().unwrap().clone()
    }
}

/// Folder of `.txt` filter lists inside the Shields folder.
pub fn lists_dir(dir: &Path) -> PathBuf {
    dir.join("filters")
}

fn build_engine(dir: &Path) -> Engine {
    let mut set = FilterSet::new(false);
    set.add_filter_list(STARTER_RULES.to_owned(), ParseOptions::default());
    if let Ok(entries) = fs::read_dir(lists_dir(dir)) {
        for path in entries.flatten().map(|e| e.path()) {
            if path.extension().is_some_and(|e| e == "txt")
                && let Ok(text) = fs::read_to_string(&path)
            {
                set.add_filter_list(text, ParseOptions::default());
            }
        }
    }
    Engine::new_with_filter_set(set)
}

fn page_key(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

fn is_web(url: &str) -> bool {
    ["http://", "https://", "ws://", "wss://"]
        .iter()
        .any(|s| url.starts_with(s))
}

fn host(url: &str) -> Option<String> {
    let host = Url::parse(url).ok()?.host_str()?.to_owned();
    Some(
        host.strip_prefix("www.")
            .map_or(host.clone(), str::to_owned),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "https://news.example/story";
    const TRACKER: &str = "https://www.google-analytics.com/analytics.js";

    fn shields() -> (tempfile::TempDir, Shields) {
        let dir = tempfile::tempdir().unwrap();
        let shields = Shields::open(dir.path());
        (dir, shields)
    }

    fn req<'a>(url: &'a str, page_url: &'a str, kind: &'a str) -> RequestInfo<'a> {
        RequestInfo {
            url,
            page_url,
            kind,
            method: "GET",
        }
    }

    #[test]
    fn is_shareable_between_threads() {
        fn check<T: Send + Sync>() {}
        check::<Shields>();
    }

    #[test]
    fn blocks_trackers_and_leaves_the_page_alone() {
        let (_dir, s) = shields();
        assert_eq!(s.decide(req(TRACKER, PAGE, "script")), Decision::Block);
        assert_eq!(
            s.decide(req("https://news.example/app.js", PAGE, "script")),
            Decision::Allow
        );
    }

    #[test]
    fn never_touches_extension_or_internal_traffic() {
        let (_dir, s) = shields();
        let ext = "chrome-extension://abcdefghijklmnop/bg.html";
        assert_eq!(s.decide(req(TRACKER, ext, "script")), Decision::Allow);
        assert_eq!(
            s.decide(req("chrome://settings/", PAGE, "document")),
            Decision::Allow
        );
    }

    #[test]
    fn navigating_to_a_listed_host_is_allowed() {
        let (_dir, s) = shields();
        let url = "https://www.criteo.com/";
        assert_eq!(s.decide(req(url, PAGE, "document")), Decision::Allow);
    }

    #[test]
    fn cleans_links_but_not_form_posts() {
        let (_dir, s) = shields();
        let url = "https://shop.example/p?id=7&fbclid=abc";
        assert_eq!(
            s.decide(req(url, "", "document")),
            Decision::Rewrite("https://shop.example/p?id=7".into())
        );
        let post = RequestInfo {
            method: "POST",
            ..req(url, "", "document")
        };
        assert_eq!(s.decide(post), Decision::Allow);
    }

    #[test]
    fn site_choice_is_kept_after_restart() {
        let (dir, s) = shields();
        s.set_enabled_for("https://www.news.example/", false)
            .unwrap();
        assert_eq!(s.decide(req(TRACKER, PAGE, "script")), Decision::Allow);
        assert!(s.hiding_css(PAGE).is_none());

        let again = Shields::open(dir.path());
        assert!(!again.enabled_for(PAGE));
        assert!(again.enabled_for("https://other.example/"));
        again.set_enabled_for(PAGE, true).unwrap();
        assert_eq!(again.decide(req(TRACKER, PAGE, "script")), Decision::Block);
    }

    #[test]
    fn counts_per_page_and_in_total() {
        let (dir, s) = shields();
        s.decide(req(TRACKER, PAGE, "script"));
        s.decide(req(TRACKER, PAGE, "script"));
        assert_eq!(s.blocked_on(&format!("{PAGE}#part")), 2);
        s.decide(req(PAGE, "", "document"));
        assert_eq!((s.blocked_on(PAGE), s.blocked_total()), (0, 2));
        s.save().unwrap();
        let again = Shields::open(dir.path());
        assert_eq!(
            (again.blocked_total(), again.blocked_this_session()),
            (2, 0)
        );
    }

    #[test]
    fn downloaded_lists_apply_after_reload() {
        let (dir, s) = shields();
        let ad = "https://cdn.example/banner/1.png";
        assert_eq!(s.decide(req(ad, PAGE, "image")), Decision::Allow);

        let lists = lists_dir(dir.path());
        fs::create_dir_all(&lists).unwrap();
        fs::write(
            lists.join("x.txt"),
            "||cdn.example/banner/\n@@||cdn.example/banner/ok.png\nnews.example##.sponsor\n",
        )
        .unwrap();
        s.reload_lists();

        assert_eq!(s.decide(req(ad, PAGE, "image")), Decision::Block);
        assert_eq!(
            s.decide(req("https://cdn.example/banner/ok.png", PAGE, "image")),
            Decision::Allow
        );
        assert!(
            s.hiding_css(PAGE)
                .unwrap()
                .contains(".sponsor{display:none!important}")
        );
    }
}
