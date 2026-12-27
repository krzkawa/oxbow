//! Downloads the public filter lists and keeps them fresh.

use std::{error::Error, fs, path::Path, time::Duration};

use crate::lists_dir;

const LISTS: &[(&str, &str)] = &[
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    (
        "easyprivacy.txt",
        "https://easylist.to/easylist/easyprivacy.txt",
    ),
];
const MAX_AGE: Duration = Duration::from_secs(4 * 24 * 60 * 60);
const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Fetches every list that is missing or old. Returns whether any changed.
/// A list that fails to download keeps its previous copy.
pub fn refresh(dir: &Path) -> Result<bool, Box<dyn Error + Send + Sync>> {
    let dir = lists_dir(dir);
    fs::create_dir_all(&dir)?;
    let mut changed = false;
    let mut failure = None;
    for (name, url) in LISTS {
        let path = dir.join(name);
        if is_fresh(&path) {
            continue;
        }
        match fetch(url, &path) {
            Ok(()) => changed = true,
            Err(e) => failure = Some(e),
        }
    }
    match failure {
        Some(e) if !changed => Err(e),
        _ => Ok(changed),
    }
}

fn is_fresh(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < MAX_AGE)
}

fn fetch(url: &str, path: &Path) -> Result<(), Box<dyn Error + Send + Sync>> {
    let text = ureq::get(url)
        .call()?
        .body_mut()
        .with_config()
        .limit(MAX_BYTES)
        .read_to_string()?;
    // A captive portal answers with a web page; don't replace a list with it.
    if !text.trim_start().starts_with("[Adblock") {
        return Err(format!("{url} did not return a filter list").into());
    }
    let tmp = path.with_extension("part");
    fs::write(&tmp, text)?;
    fs::rename(tmp, path)?;
    Ok(())
}
