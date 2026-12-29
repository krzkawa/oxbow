//! `declarativeNetRequest`: rules that block, allow, redirect or upgrade requests.

use std::cell::OnceCell;
use std::collections::HashMap;

use regex::{Regex, RegexBuilder};
use serde_json::Value;
use url::Url;

use crate::ext::{escape, strings};

pub struct Request<'a> {
    pub url: &'a Url,
    /// Host of the page that asked, if known.
    pub initiator: Option<&'a str>,
    pub kind: &'a str,
    pub method: &'a str,
    pub tab: u64,
}

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Allow,
    Block,
    Redirect(Url),
}

const CONDITIONS: [&str; 17] = [
    "urlFilter", "regexFilter", "isUrlFilterCaseSensitive", "requestDomains", "excludedRequestDomains",
    "initiatorDomains", "excludedInitiatorDomains", "domains", "excludedDomains", "resourceTypes",
    "excludedResourceTypes", "requestMethods", "excludedRequestMethods", "domainType", "tabIds",
    "excludedTabIds", "comment",
];

enum Filter {
    Any,
    /// Plain text to look for (lower case).
    Text(String),
    /// Compiled on first use: most rules are never reached.
    Pattern { source: String, insensitive: bool, regex: OnceCell<Option<Regex>> },
}

struct Rule {
    id: u64,
    condition: Value,
    priority: u64,
    action: Value,
    filter: Filter,
    domains: Vec<String>,
    not_domains: Vec<String>,
    initiators: Vec<String>,
    not_initiators: Vec<String>,
    kinds: Vec<String>,
    not_kinds: Vec<String>,
    methods: Vec<String>,
    not_methods: Vec<String>,
    third_party: Option<bool>,
    tabs: Option<Vec<Value>>,
    not_tabs: Vec<Value>,
}

#[derive(Default)]
pub struct Rules {
    rules: Vec<Rule>,
    /// Rules tied to a host are found by that host; the rest are tried one by one.
    by_host: HashMap<String, Vec<usize>>,
    generic: Vec<usize>,
}

/// Is `host` the domain itself or below it?
fn within(host: &str, domain: &str) -> bool {
    host == domain || (host.ends_with(domain) && host.as_bytes()[host.len() - domain.len() - 1] == b'.')
}

fn suffixes(host: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(host), |h| h.split_once('.').map(|(_, rest)| rest))
}

/// Good enough for third-party checks: Servo's public suffix list decides the registrable domain.
fn site(host: &str) -> &str {
    suffixes(host).find(|h| servo::is_reg_domain(h)).unwrap_or(host)
}

impl Rules {
    pub fn add(&mut self, list: &[Value]) {
        for value in list {
            let Some(rule) = Rule::parse(value) else { continue };
            let index = self.rules.len();
            let hosts = if rule.domains.is_empty() { anchored_host(value).into_iter().collect() } else { rule.domains.clone() };
            if hosts.is_empty() {
                self.generic.push(index);
            }
            for host in hosts {
                self.by_host.entry(host).or_default().push(index);
            }
            self.rules.push(rule);
        }
    }

    /// For the log: which rule was it?
    pub fn describe(&self, id: u64, url: &Url) -> String {
        self.rules.iter().filter(|r| r.id == id && r.filter_matches(url, &url.as_str().to_lowercase())).map(|r| r.condition.to_string().chars().take(200).collect::<String>()).collect::<Vec<_>>().join(" or ")
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    /// The winning rule: highest priority, then allow, block, upgrade, redirect, as in Chrome.
    pub fn check(&self, request: &Request) -> Option<(u64, Verdict)> {
        let host = request.url.host_str().unwrap_or("");
        let lower = request.url.as_str().to_lowercase();
        let hosted = suffixes(host).filter_map(|h| self.by_host.get(h)).flatten();
        let mut best: Option<(&Rule, u8)> = None;
        for &index in hosted.chain(&self.generic) {
            let rule = &self.rules[index];
            let rank = match rule.action["type"].as_str() {
                Some("allow" | "allowAllRequests") => 4,
                Some("block") => 3,
                Some("upgradeScheme") if matches!(request.url.scheme(), "http" | "ws") => 2,
                Some("redirect") => 1,
                _ => continue,
            };
            if best.is_some_and(|(b, r)| (b.priority, r) >= (rule.priority, rank)) || !rule.matches(request, host, &lower) {
                continue;
            }
            best = Some((rule, rank));
        }
        let (rule, rank) = best?;
        let verdict = match rank {
            4 => Verdict::Allow,
            3 => Verdict::Block,
            2 => {
                let mut url = request.url.clone();
                let secure = if url.scheme() == "http" { "https" } else { "wss" };
                url.set_scheme(secure).ok()?;
                Verdict::Redirect(url)
            },
            _ => Verdict::Redirect(rule.redirect(request.url)?),
        };
        Some((rule.id, verdict))
    }
}

/// The host in a `||host^` or `||host/` filter.
fn anchored_host(rule: &Value) -> Option<String> {
    let rest = rule["condition"]["urlFilter"].as_str()?.strip_prefix("||")?;
    let end = rest.find(['^', '/'])?;
    let host = &rest[..end];
    (!host.is_empty() && !host.contains(['*', ':']) && !host.ends_with('.')).then(|| host.to_lowercase())
}

impl Rule {
    fn parse(value: &Value) -> Option<Self> {
        let condition = &value["condition"];
        // A condition we cannot check (say, on response headers) would make the rule match too
        // much. One such rule in uBlock Origin Lite blocked every script on GitHub.
        if condition.as_object().is_some_and(|c| c.keys().any(|k| !CONDITIONS.contains(&k.as_str()))) {
            return None;
        }
        let sensitive = condition["isUrlFilterCaseSensitive"] == true;
        let list = |key: &str| strings(&condition[key]);
        let mut domains = list("requestDomains");
        domains.iter_mut().for_each(|d| *d = d.to_lowercase());
        let mut initiators = list("initiatorDomains");
        initiators.extend(list("domains"));
        let mut not_initiators = list("excludedInitiatorDomains");
        not_initiators.extend(list("excludedDomains"));
        let filter = if let Some(source) = condition["regexFilter"].as_str() {
            Filter::Pattern { source: source.into(), insensitive: !sensitive, regex: OnceCell::new() }
        } else if let Some(filter) = condition["urlFilter"].as_str() {
            if !sensitive && !filter.contains(['*', '^', '|']) {
                Filter::Text(filter.to_lowercase())
            } else {
                Filter::Pattern { source: filter_source(filter), insensitive: !sensitive, regex: OnceCell::new() }
            }
        } else {
            Filter::Any
        };
        Some(Self {
            id: value["id"].as_u64()?,
            condition: condition.clone(),
            priority: value["priority"].as_u64().unwrap_or(1),
            action: value["action"].clone(),
            filter,
            domains,
            not_domains: list("excludedRequestDomains"),
            initiators,
            not_initiators,
            kinds: list("resourceTypes"),
            not_kinds: list("excludedResourceTypes"),
            methods: list("requestMethods"),
            not_methods: list("excludedRequestMethods"),
            tabs: condition["tabIds"].as_array().cloned(),
            not_tabs: condition["excludedTabIds"].as_array().cloned().unwrap_or_default(),
            third_party: condition["domainType"].as_str().map(|t| t == "thirdParty"),
        })
    }

    fn matches(&self, request: &Request, host: &str, lower: &str) -> bool {
        let listed = |list: &[String], x: &str| list.iter().any(|d| within(x, d));
        let has = |list: &[String], x: &str| list.iter().any(|d| d.eq_ignore_ascii_case(x));
        // With no types given, a rule covers everything except top-level pages.
        if self.kinds.is_empty() {
            if has(&self.not_kinds, request.kind) || (self.not_kinds.is_empty() && request.kind == "main_frame") {
                return false;
            }
        } else if !has(&self.kinds, request.kind) {
            return false;
        }
        if (!self.methods.is_empty() && !has(&self.methods, request.method)) || has(&self.not_methods, request.method) {
            return false;
        }
        if self.tabs.as_ref().is_some_and(|t| !t.iter().any(|t| *t == request.tab)) || self.not_tabs.iter().any(|t| *t == request.tab) {
            return false;
        }
        if (!self.domains.is_empty() && !listed(&self.domains, host)) || listed(&self.not_domains, host) {
            return false;
        }
        if !self.initiators.is_empty() && !request.initiator.is_some_and(|i| listed(&self.initiators, i)) {
            return false;
        }
        if request.initiator.is_some_and(|i| listed(&self.not_initiators, i)) {
            return false;
        }
        if let Some(third_party) = self.third_party
            && request.initiator.is_some_and(|i| site(i) != site(host)) != third_party
        {
            return false;
        }
        self.filter_matches(request.url, lower)
    }

    fn filter_matches(&self, url: &Url, lower: &str) -> bool {
        match &self.filter {
            Filter::Any => true,
            Filter::Text(text) => lower.contains(text),
            pattern => pattern.regex().is_some_and(|r| r.is_match(url.as_str())),
        }
    }

    fn redirect(&self, url: &Url) -> Option<Url> {
        let redirect = &self.action["redirect"];
        if let Some(target) = redirect["url"].as_str() {
            return Url::parse(target).ok();
        }
        if let Some(path) = redirect["extensionPath"].as_str() {
            // The caller fills in which extension.
            return Url::parse(&format!("chrome-extension://self{path}")).ok();
        }
        if let Some(substitution) = redirect["regexSubstitution"].as_str() {
            let captures = self.filter.regex()?.captures(url.as_str())?;
            let mut out = String::new();
            let mut chars = substitution.chars();
            while let Some(c) = chars.next() {
                match (c, c == '\\') {
                    (_, true) => match chars.next()? {
                        d if d.is_ascii_digit() => out.push_str(captures.get(d as usize - 48).map_or("", |m| m.as_str())),
                        other => out.push(other),
                    },
                    (c, _) => out.push(c),
                }
            }
            return Url::parse(&out).ok();
        }
        let transform = redirect["transform"].as_object()?;
        let mut out = url.clone();
        for (key, value) in transform {
            let text = value.as_str();
            match key.as_str() {
                "scheme" => out.set_scheme(text?).ok()?,
                "host" => out.set_host(text).ok()?,
                "path" => out.set_path(text?),
                "port" => out.set_port(text?.parse().ok()).ok()?,
                "fragment" => out.set_fragment(text.map(|t| t.trim_start_matches('#')).filter(|t| !t.is_empty())),
                "query" => out.set_query(text.map(|t| t.trim_start_matches('?')).filter(|t| !t.is_empty())),
                "queryTransform" => {
                    let remove = strings(&value["removeParams"]);
                    let mut pairs: Vec<(String, String)> = out.query_pairs().into_owned().filter(|(k, _)| !remove.contains(k)).collect();
                    for param in value["addOrReplaceParams"].as_array().into_iter().flatten() {
                        let (k, v) = (param["key"].as_str()?.to_owned(), param["value"].as_str()?.to_owned());
                        match pairs.iter_mut().find(|(key, _)| *key == k) {
                            Some(pair) => pair.1 = v,
                            None if param["replaceOnly"] == true => {},
                            None => pairs.push((k, v)),
                        }
                    }
                    if pairs.is_empty() { out.set_query(None) } else { out.query_pairs_mut().clear().extend_pairs(pairs); }
                },
                _ => {},
            }
        }
        // Redirecting to the same address would loop for ever.
        (out != *url).then_some(out)
    }
}

impl Filter {
    fn regex(&self) -> Option<&Regex> {
        let Filter::Pattern { source, insensitive, regex } = self else { return None };
        regex.get_or_init(|| RegexBuilder::new(source).case_insensitive(*insensitive).build().ok()).as_ref()
    }
}

/// Turns the `||host^path*` filter language into a regex.
fn filter_source(filter: &str) -> String {
    let (mut out, mut rest) = (String::new(), filter);
    if let Some(r) = rest.strip_prefix("||") {
        out.push_str(r"^[a-z][a-z0-9+.-]*://(?:[^/?#]*\.)?");
        rest = r;
    } else if let Some(r) = rest.strip_prefix('|') {
        out.push('^');
        rest = r;
    }
    let (rest, end) = match rest.strip_suffix('|') { Some(r) => (r, "$"), None => (rest, "") };
    for c in rest.chars() {
        match c {
            '*' => out.push_str(".*"),
            '^' => out.push_str(r"(?:[^A-Za-z0-9_.%-]|$)"),
            c => out.push_str(&escape(&c.to_string())),
        }
    }
    out + end
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn check(rules: Value, url: &str, initiator: &str, kind: &str) -> Option<Verdict> {
        let mut set = Rules::default();
        set.add(rules.as_array().unwrap());
        let url = Url::parse(url).unwrap();
        set.check(&Request { url: &url, initiator: Some(initiator), kind, method: "GET", tab: 1 }).map(|(_, v)| v)
    }

    #[test]
    fn filters() {
        let rule = |filter: &str| json!([{"id": 1, "action": {"type": "block"}, "condition": {"urlFilter": filter}}]);
        let hit = |filter: &str, url: &str| check(rule(filter), url, "page.test", "script").is_some();
        assert!(hit("||ads.test^", "https://ads.test/x.js"));
        assert!(hit("||ads.test^", "https://cdn.ads.test/x.js"));
        assert!(hit("||ads.test^", "https://ads.test:8443/x.js"));
        assert!(!hit("||ads.test^", "https://ads.test.evil.test/x.js"));
        assert!(!hit("||ads.test^", "https://badads.test/x.js"));
        assert!(!hit("||ads.test^", "https://ok.test/?u=ads.test/"));
        assert!(hit("/banner/*.gif|", "https://ok.test/banner/1.gif"));
        assert!(!hit("/banner/*.gif|", "https://ok.test/banner/1.gif?x"));
        assert!(hit("TRACK", "https://ok.test/track"));
        assert!(hit("||ads.test:8443^", "https://ads.test:8443/x.js"));
        assert!(hit("||ads.*/x", "https://ads.test/x"));
        assert!(check(rule("||ads.test^"), "https://ads.test/", "page.test", "main_frame").is_none());
        let unknown = json!([{"id": 1, "action": {"type": "block"}, "condition": {"urlFilter": "x", "responseHeaders": []}}]);
        assert!(check(unknown, "https://a.test/x", "page.test", "script").is_none());
    }

    #[test]
    fn priorities_and_redirects() {
        let rules = json!([
            {"id": 1, "priority": 1, "action": {"type": "block"}, "condition": {"urlFilter": "||a.test^"}},
            {"id": 2, "priority": 2, "action": {"type": "allow"}, "condition": {"urlFilter": "||a.test/ok"}},
            {"id": 3, "action": {"type": "redirect", "redirect": {"transform": {"queryTransform": {"removeParams": ["utm"]}}}},
             "condition": {"urlFilter": "utm", "resourceTypes": ["main_frame"]}}
        ]);
        assert_eq!(check(rules.clone(), "https://a.test/x", "p.test", "image"), Some(Verdict::Block));
        assert_eq!(check(rules.clone(), "https://a.test/ok", "p.test", "image"), Some(Verdict::Allow));
        assert_eq!(
            check(rules.clone(), "https://b.test/?utm=1&k=2", "p.test", "main_frame"),
            Some(Verdict::Redirect(Url::parse("https://b.test/?k=2").unwrap()))
        );
        assert_eq!(check(rules, "https://b.test/?k=utm", "p.test", "main_frame"), None);
    }

    #[test]
    fn third_party() {
        let rules = json!([{"id": 1, "action": {"type": "block"}, "condition": {"urlFilter": "x.js", "domainType": "thirdParty"}}]);
        assert!(check(rules.clone(), "https://cdn.a.com/x.js", "www.b.com", "script").is_some());
        assert!(check(rules, "https://cdn.a.com/x.js", "www.a.com", "script").is_none());
    }
}
