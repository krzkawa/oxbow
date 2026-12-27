use url::Url;

/// Query parameters that only identify a click, campaign or person.
const TRACKING: &[&str] = &[
    "fbclid",
    "gclid",
    "gbraid",
    "wbraid",
    "dclid",
    "msclkid",
    "yclid",
    "twclid",
    "ttclid",
    "igshid",
    "mc_eid",
    "mkt_tok",
    "oly_anon_id",
    "oly_enc_id",
    "vero_id",
    "_hsenc",
    "_openstat",
];

fn is_tracking(name: &str) -> bool {
    TRACKING.contains(&name)
}

/// Returns the URL without tracking parameters, or `None` if it has none.
/// The remaining parameters keep their exact original encoding.
pub fn strip_tracking_params(url: &str) -> Option<String> {
    let mut parsed = Url::parse(url).ok()?;
    let query = parsed.query()?;
    let name = |pair: &str| pair.split('=').next().unwrap_or_default().to_owned();
    if !query.split('&').any(|p| is_tracking(&name(p))) {
        return None;
    }
    let kept = query
        .split('&')
        .filter(|p| !is_tracking(&name(p)))
        .collect::<Vec<_>>()
        .join("&");
    parsed.set_query((!kept.is_empty()).then_some(&kept));
    Some(parsed.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_only_trackers() {
        let f = |u| strip_tracking_params(u);
        assert_eq!(
            f("https://a.example/?gclid=1").as_deref(),
            Some("https://a.example/")
        );
        assert_eq!(
            f("https://a.example/s?q=a%20b+c&gclid=1&x=%2F#top").as_deref(),
            Some("https://a.example/s?q=a%20b+c&x=%2F#top")
        );
        assert_eq!(f("https://a.example/?q=gclid"), None);
        assert_eq!(f("https://a.example/"), None);
    }

    #[test]
    fn result_is_stable_so_it_cannot_redirect_forever() {
        let once = strip_tracking_params("https://a.example/?a=1&fbclid=2").unwrap();
        assert_eq!(strip_tracking_params(&once), None);
    }
}
