//! What an unpacked Chrome extension is: manifest, locale, match patterns and its files.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use base64::Engine;
use regex::Regex;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use url::Url;

/// Enabled extensions. The network threads read this too, so it is global.
pub static REGISTRY: RwLock<Vec<Arc<Extension>>> = RwLock::new(Vec::new());

pub fn find(id: &str) -> Option<Arc<Extension>> {
    REGISTRY.read().unwrap().iter().find(|e| e.id == id).cloned()
}

pub struct Extension {
    pub id: String,
    pub dir: PathBuf,
    /// With `__MSG_…__` placeholders already replaced.
    pub manifest: Value,
    pub locale: String,
    messages: Map<String, Value>,
    pub hosts: Patterns,
}

impl Extension {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let dir = dir.canonicalize().map_err(|e| format!("{}: {e}", dir.display()))?;
        let text = fs::read_to_string(dir.join("manifest.json"))
            .map_err(|e| format!("{}/manifest.json: {e}", dir.display()))?;
        let mut manifest = parse_json(&text).map_err(|e| format!("manifest.json: {e}"))?;
        if !matches!(manifest["manifest_version"].as_u64(), Some(2 | 3)) {
            return Err("manifest_version must be 2 or 3".into());
        }
        let id = match manifest["key"].as_str() {
            Some(key) => {
                let key: String = key.split_whitespace().collect();
                let der = base64::engine::general_purpose::STANDARD
                    .decode(key)
                    .map_err(|e| format!("manifest key: {e}"))?;
                id_from(&der)
            },
            None => id_from(dir.to_string_lossy().as_bytes()),
        };

        let default_locale = manifest["default_locale"].as_str().unwrap_or("en").to_owned();
        let mut messages = Map::new();
        for locale in [default_locale.as_str(), "en", "en_US"] {
            let path = dir.join("_locales").join(locale).join("messages.json");
            let Ok(text) = fs::read_to_string(path) else { continue };
            for (name, entry) in parse_json(&text).ok().as_ref().and_then(Value::as_object).into_iter().flatten() {
                let placeholders: Map<String, Value> = entry["placeholders"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(k, v)| (k.to_lowercase(), v["content"].clone()))
                    .collect();
                messages.insert(
                    name.to_lowercase(),
                    json!({ "message": entry["message"].as_str().unwrap_or(""), "placeholders": placeholders }),
                );
            }
        }
        localize(&mut manifest, &messages);

        let mut hosts = strings(&manifest["host_permissions"]);
        // Manifest V2 lists hosts among the permissions.
        hosts.extend(strings(&manifest["permissions"]).into_iter().filter(|p| p.contains("://") || p == "<all_urls>"));
        Ok(Self { id, dir, hosts: Patterns::new(&hosts), manifest, locale: default_locale, messages })
    }

    pub fn name(&self) -> &str {
        self.manifest["name"].as_str().unwrap_or("Unnamed extension")
    }

    pub fn has_permission(&self, name: &str) -> bool {
        strings(&self.manifest["permissions"]).iter().any(|p| p == name)
    }

    /// Path of a file inside the extension, or `None` if it would escape the folder.
    pub fn path(&self, relative: &str) -> Option<PathBuf> {
        let relative = relative.trim_start_matches('/').split(['?', '#']).next()?;
        let path = self.dir.join(relative).canonicalize().ok()?;
        path.starts_with(&self.dir).then_some(path)
    }

    pub fn read_text(&self, relative: &str) -> Result<String, String> {
        let path = self.path(relative).ok_or_else(|| format!("Could not load file: '{relative}'"))?;
        let bytes = fs::read(path).map_err(|e| format!("{relative}: {e}"))?;
        Ok(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_owned())
    }

    pub fn worker(&self) -> Option<&str> {
        self.manifest["background"]["service_worker"].as_str()
    }

    /// The page that hosts the background script, if the extension has one.
    pub fn background_page(&self) -> Option<String> {
        let background = &self.manifest["background"];
        if let Some(page) = background["page"].as_str() {
            return Some(format!("/{}", page.trim_start_matches('/')));
        }
        (self.worker().is_some() || background["scripts"].is_array())
            .then(|| "/_generated_background_page.html".to_owned())
    }

    pub fn background_html(&self) -> String {
        let background = &self.manifest["background"];
        let module = if background["type"] == "module" { " type=\"module\"" } else { "" };
        let mut html = String::from("<!DOCTYPE html><meta charset=\"utf-8\"><title>background</title>\n");
        let scripts = match self.worker() {
            Some(worker) => vec![worker.to_owned()],
            None => strings(&background["scripts"]),
        };
        for script in scripts {
            let src = format!("/{}", script.trim_start_matches('/')).replace('&', "&amp;").replace('"', "&quot;");
            html.push_str(&format!("<script{module} src=\"{src}\"></script>\n"));
        }
        html
    }

    /// Action (toolbar button) section, whichever name the manifest uses.
    pub fn action(&self) -> &Value {
        ["action", "browser_action", "page_action"]
            .iter()
            .map(|k| &self.manifest[*k])
            .find(|v| v.is_object())
            .unwrap_or(&Value::Null)
    }

    pub fn icon(&self) -> Option<String> {
        let icon = &self.action()["default_icon"];
        icon.as_str()
            .map(str::to_owned)
            .or_else(|| biggest(icon))
            .or_else(|| biggest(&self.manifest["icons"]))
    }

    /// May a page at `origin` load this file?
    pub fn web_accessible(&self, path: &str, page: Option<&Url>) -> bool {
        let path = path.trim_start_matches('/');
        let list = self.manifest["web_accessible_resources"].as_array();
        list.into_iter().flatten().any(|entry| match entry {
            Value::String(glob) => glob_regex(glob.trim_start_matches('/')).is_match(path),
            entry => {
                strings(&entry["resources"]).iter().any(|g| glob_regex(g.trim_start_matches('/')).is_match(path))
                    && page.is_none_or(|page| Patterns::new(&strings(&entry["matches"])).matches(page))
            },
        })
    }

    /// What the page shim needs to know.
    pub fn for_shim(&self) -> Value {
        json!({
            "id": self.id, "manifest": self.manifest, "messages": self.messages, "locale": self.locale,
            "worker": self.worker(), "backgroundPage": self.background_page(),
        })
    }

    /// One user script per content script entry, ready for injection by Servo.
    pub fn content_scripts(&self, hook: &str, token: &str) -> Vec<String> {
        let entries = self.manifest["content_scripts"].as_array().cloned().unwrap_or_default();
        entries.iter().filter_map(|entry| match self.content_script(entry, hook, token) {
            Ok(script) => Some(script),
            Err(error) => {
                eprintln!("[{}] content script skipped: {error}", self.name());
                None
            },
        }).collect()
    }

    pub fn content_script(&self, entry: &Value, hook: &str, token: &str) -> Result<String, String> {
        let pick = |a: &str, b: &str| if entry[a].is_null() { entry[b].clone() } else { entry[a].clone() };
        let regexes = |v: &Value| -> Vec<String> { strings(v).iter().filter_map(|p| pattern_source(p)).collect() };
        let globs = |v: &Value| -> Vec<String> { strings(v).iter().map(|g| glob_source(g)).collect() };
        let config = json!({
            "matches": regexes(&entry["matches"]),
            "excludeMatches": regexes(&pick("exclude_matches", "excludeMatches")),
            "includeGlobs": globs(&entry["include_globs"]),
            "excludeGlobs": globs(&entry["exclude_globs"]),
            "allFrames": pick("all_frames", "allFrames") == true,
            "aboutBlank": entry["match_about_blank"] == true || entry["match_origin_as_fallback"] == true,
            "runAt": pick("run_at", "runAt").as_str().unwrap_or("document_idle"),
            "world": entry["world"].as_str().unwrap_or("ISOLATED"),
        });
        let mut css = String::new();
        for file in strings(&entry["css"]) {
            css.push_str(&self.localize_text(&self.read_text(&file)?));
            css.push('\n');
        }
        let mut code = String::new();
        for file in strings(&entry["js"]) {
            code.push_str(&self.read_text(&file)?);
            code.push_str("\n;\n");
        }
        Ok(format!(
            "window[{}]?.({}, 'content', {}, {config}, {}, {});",
            json!(hook), json!(token), json!(self.id), wrap(&code, false), json!(css),
        ))
    }

    pub fn localize_text(&self, text: &str) -> String {
        replace_messages(text, &self.messages).replace("__MSG_@@extension_id__", &self.id)
    }
}

/// `body(chrome, sandbox)`, with free names looked up in the sandbox first. Written out as
/// source rather than eval'd, because a page's CSP forbids eval.
pub fn wrap(code: &str, expression: bool) -> String {
    if expression {
        format!("function(chrome, __sandbox) {{ with (__sandbox) {{ return ({code}\n); }} }}")
    } else {
        format!("function(chrome, __sandbox) {{ with (__sandbox) {{ return (function() {{ {code}\n }}).call(__sandbox); }} }}")
    }
}

fn biggest(icons: &Value) -> Option<String> {
    icons.as_object()?.iter().max_by_key(|(size, _)| size.parse::<u32>().unwrap_or(0))?.1.as_str().map(str::to_owned)
}

pub fn strings(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

/// Chrome ids are the first 16 bytes of a SHA-256, spelled with the letters a to p.
fn id_from(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    hash[..16].iter().flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect()
}

/// Chrome accepts `//` and `/* */` comments in manifests.
fn parse_json(text: &str) -> Result<Value, serde_json::Error> {
    let text = text.trim_start_matches('\u{feff}');
    serde_json::from_str(text).or_else(|_| {
        let (mut out, mut chars, mut in_string) = (String::new(), text.chars().peekable(), false);
        while let Some(c) = chars.next() {
            match c {
                '\\' if in_string => { out.push(c); out.extend(chars.next()); },
                '"' => { in_string = !in_string; out.push(c); },
                '/' if !in_string && chars.peek() == Some(&'/') => {
                    while chars.next_if(|c| *c != '\n').is_some() {}
                },
                '/' if !in_string && chars.peek() == Some(&'*') => {
                    chars.next();
                    let mut last = ' ';
                    for c in chars.by_ref() {
                        if last == '*' && c == '/' { break; }
                        last = c;
                    }
                },
                _ => out.push(c),
            }
        }
        serde_json::from_str(&out)
    })
}

fn replace_messages(text: &str, messages: &Map<String, Value>) -> String {
    let pattern = Regex::new(r"__MSG_([A-Za-z0-9_@]+)__").unwrap();
    pattern.replace_all(text, |c: &regex::Captures| {
        messages.get(&c[1].to_lowercase())
            .and_then(|m| m["message"].as_str())
            .map_or_else(|| c[0].to_owned(), str::to_owned)
    }).into_owned()
}

fn localize(value: &mut Value, messages: &Map<String, Value>) {
    match value {
        Value::String(text) if text.contains("__MSG_") => *text = replace_messages(text, messages),
        Value::Array(items) => items.iter_mut().for_each(|v| localize(v, messages)),
        Value::Object(map) => map.values_mut().for_each(|v| localize(v, messages)),
        _ => {},
    }
}

/// A list of Chrome match patterns such as `*://*.example.com/*`.
#[derive(Default)]
pub struct Patterns(Vec<Regex>);

impl Patterns {
    pub fn new(patterns: &[String]) -> Self {
        Self(patterns.iter().filter_map(|p| pattern_source(p)).filter_map(|s| Regex::new(&s).ok()).collect())
    }
    pub fn matches(&self, url: &Url) -> bool {
        let url = url.as_str().split('#').next().unwrap_or_default();
        self.0.iter().any(|r| r.is_match(url))
    }
}

/// Regex source that means the same in Rust and in JavaScript.
pub fn pattern_source(pattern: &str) -> Option<String> {
    if pattern == "<all_urls>" {
        return Some(r"^(?:https?|file|ftp|wss?):\/\/".into());
    }
    let (scheme, rest) = pattern.split_once("://")?;
    let (host, path) = rest.split_at(rest.find('/')?);
    let scheme = match scheme {
        "*" => "(?:https?|wss?)".to_owned(),
        "http" | "https" | "file" | "ftp" | "ws" | "wss" | "chrome-extension" => scheme.to_owned(),
        _ => return None,
    };
    let host = match host {
        "*" => r"[^\/]*".to_owned(),
        "" if scheme == "file" => String::new(),
        "" => return None,
        host => {
            let (sub, host) = match host.strip_prefix("*.") {
                Some(host) => (r"(?:[^\/]+\.)?", host),
                None => ("", host),
            };
            let (host, port) = match host.split_once(':') {
                Some((h, "*")) => (h, r"(?::\d+)?".to_owned()),
                Some((h, port)) => (h, format!(":{}", escape(port))),
                None => (host, r"(?::\d+)?".to_owned()),
            };
            format!("{sub}{}{port}", escape(&host.to_lowercase()))
        },
    };
    let path = path.split('*').map(escape).collect::<Vec<_>>().join(".*");
    Some(format!(r"^{scheme}:\/\/{host}{path}$"))
}

pub fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if r"\^$.|?*+()[]{}/".contains(c) { out.push('\\'); }
        out.push(c);
    }
    out
}

fn glob_source(glob: &str) -> String {
    let body: String = glob.chars().map(|c| match c {
        '*' => ".*".to_owned(),
        '?' => ".".to_owned(),
        c => escape(&c.to_string()),
    }).collect();
    format!("^{body}$")
}

fn glob_regex(glob: &str) -> Regex {
    Regex::new(&glob_source(glob)).unwrap()
}

/// Unpacks a `.crx` or `.zip` into `into` and returns the folder that holds the manifest.
pub fn unpack(archive: &Path, into: &Path) -> Result<PathBuf, String> {
    let bytes = fs::read(archive).map_err(|e| e.to_string())?;
    // A CRX is a zip with a signed header; the zip reader finds the zip part by itself.
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let name = archive.file_stem().unwrap_or_default().to_string_lossy();
    let target = into.join(&*name);
    if target.exists() {
        return Ok(manifest_dir(&target));
    }
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).map_err(|e| e.to_string())?;
        // `enclosed_name` refuses entries that point outside the target.
        let Some(path) = file.enclosed_name() else { return Err("Archive has an unsafe path".into()) };
        let path = target.join(path);
        if file.is_dir() {
            fs::create_dir_all(&path).map_err(|e| e.to_string())?;
            continue;
        }
        fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        let mut data = Vec::new();
        file.read_to_end(&mut data).map_err(|e| e.to_string())?;
        fs::write(&path, data).map_err(|e| e.to_string())?;
    }
    Ok(manifest_dir(&target))
}

fn manifest_dir(dir: &Path) -> PathBuf {
    if !dir.join("manifest.json").exists() {
        let inner = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
        if let Some(found) = inner.into_iter().find(|p| p.join("manifest.json").exists()) {
            return found;
        }
    }
    dir.to_owned()
}

pub fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// JSON storage kept in one file.
pub struct Store {
    path: PathBuf,
    pub data: HashMap<String, Map<String, Value>>,
}

impl Store {
    pub fn open(path: PathBuf) -> Self {
        let data = fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Self { path, data }
    }
    pub fn save(&self) {
        // Write beside the file, then swap, so a crash cannot leave half a file.
        let temporary = self.path.with_extension("tmp");
        let result = fs::write(&temporary, serde_json::to_vec(&self.data).unwrap())
            .and_then(|_| fs::rename(&temporary, &self.path));
        if let Err(error) = result {
            eprintln!("could not save {}: {error}", self.path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(pattern: &str, url: &str) -> bool {
        Patterns::new(&[pattern.to_owned()]).matches(&Url::parse(url).unwrap())
    }

    #[test]
    fn match_patterns() {
        assert!(hit("<all_urls>", "https://a.test/x"));
        assert!(!hit("<all_urls>", "chrome-extension://abc/x"));
        assert!(hit("*://*.example.com/*", "https://example.com/"));
        assert!(hit("*://*.example.com/*", "http://a.b.example.com/x?y#z"));
        assert!(!hit("*://*.example.com/*", "https://badexample.com/"));
        assert!(!hit("*://*.example.com/*", "https://evil.test/example.com/"));
        assert!(hit("https://a.test/foo*", "https://a.test/foobar"));
        assert!(!hit("https://a.test/foo", "https://a.test/foobar"));
        assert!(hit("http://127.0.0.1/*", "http://127.0.0.1:8000/x"));
        assert!(hit("http://127.0.0.1:8000/*", "http://127.0.0.1:8000/x"));
        assert!(!hit("http://127.0.0.1:81/*", "http://127.0.0.1:8000/x"));
        assert!(hit("file:///*", "file:///tmp/x"));
    }

    #[test]
    fn known_id_from_key() {
        // The empty key hashes to e3b0c442..., so the id starts "od" for 0xe3.
        assert!(id_from(b"").starts_with("odlameec"));
    }

    #[test]
    fn json_comments() {
        assert_eq!(parse_json("{ // x\n \"a\": \"http://b\" /* y */ }").unwrap(), json!({"a": "http://b"}));
    }
}
