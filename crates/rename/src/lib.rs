//! Chromium keeps its interface texts in one `.pak` file per language, and
//! they call the browser "Chromium" or "Chrome". This rewrites those files so
//! that they say "Oxbow", which works on the ready-made engine too.
//!
//! The logos in the picture packs are replaced as well, see `logos`.
//!
//! Texts have the same number in every language. The English one decides what
//! may be replaced, because it is the only one with predictable wording.

mod logos;

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

const NAME: &str = "Oxbow";

/// Names of other products and features. A text with one of these keeps
/// "Chrome" in all languages.
const OTHER_PRODUCTS: &[&str] = &[
    "Google Chrome",
    "Google Search in Chrome",
    "Gemini in Chrome",
    "Gemini on Chrome",
    "Chrome Web Store",
    "Chrome Enterprise",
    "Chrome Browser Cloud",
    "Chrome Education",
    "Chrome Remote Desktop",
    "Chrome OS",
];

#[derive(Clone, Copy)]
struct Rule {
    chromium: bool,
    chrome: bool,
}

fn rule(english: &str) -> Rule {
    Rule {
        // Copyright lines have to keep naming the authors, and the credit to
        // the Chromium project stays true.
        chromium: !english.contains("Chromium Authors")
            && !english.contains("made possible by the Chromium"),
        chrome: !OTHER_PRODUCTS.iter().any(|p| english.contains(p)),
    }
}

fn rename(text: &str, rule: Rule) -> String {
    // The credit links to the Chromium project by name.
    const LINK: &str = ">Chromium</a>";
    let mut text = text.to_owned();
    if rule.chromium {
        text = text
            .split(LINK)
            .map(|part| replace_word(part, "Chromium"))
            .collect::<Vec<_>>()
            .join(LINK);
    }
    if rule.chrome {
        text = replace_word(&text, "Chrome");
    }
    text
}

/// Leaves longer words such as "Chromebook" and "ChromeOS" alone. Only Latin
/// letters count, since some languages write without spaces.
fn replace_word(text: &str, word: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(word) {
        let (before, found) = rest.split_at(at);
        let after = &found[word.len()..];
        let part_of_longer = before.ends_with(|c: char| c.is_ascii_alphabetic())
            || after.starts_with(|c: char| c.is_ascii_alphabetic());
        out.push_str(before);
        out.push_str(if part_of_longer { word } else { NAME });
        rest = after;
    }
    out + rest
}

/// Version 5 of Chromium's data pack format: a header, a table of numbers and
/// offsets, a table of entries shared by several numbers, and the entries.
struct Pak {
    encoding: [u8; 4],
    entries: Vec<(u16, Vec<u8>)>,
    aliases: Vec<u8>,
}

const HEADER: usize = 12;
const ENTRY: usize = 6;
const ALIAS: usize = 4;

impl Pak {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let u16_at = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
        let u32_at = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        if u32_at(0)? != 5 {
            return None;
        }
        let count = usize::from(u16_at(8)?);
        let aliases_at = HEADER + (count + 1) * ENTRY;
        let aliases = bytes.get(aliases_at..aliases_at + usize::from(u16_at(10)?) * ALIAS)?;
        let entries = (0..count)
            .map(|i| {
                let at = HEADER + i * ENTRY;
                let start = u32_at(at + 2)? as usize;
                let end = u32_at(at + ENTRY + 2)? as usize;
                Some((u16_at(at)?, bytes.get(start..end)?.to_vec()))
            })
            .collect::<Option<_>>()?;
        Some(Self {
            encoding: bytes[4..8].try_into().ok()?,
            entries,
            aliases: aliases.to_vec(),
        })
    }

    /// Every number with its entry, shared ones included. Languages differ in
    /// which texts they can share.
    fn all(&self) -> impl Iterator<Item = (u16, &[u8])> {
        let own = self.entries.iter().map(|(id, text)| (*id, &text[..]));
        let shared = self
            .aliases
            .as_chunks::<ALIAS>()
            .0
            .iter()
            .filter_map(|alias| {
                let id = u16::from_le_bytes([alias[0], alias[1]]);
                let index = u16::from_le_bytes([alias[2], alias[3]]);
                Some((id, &self.entries.get(usize::from(index))?.1[..]))
            });
        own.chain(shared)
    }

    fn write(&self) -> Vec<u8> {
        let mut out = 5u32.to_le_bytes().to_vec();
        out.extend(self.encoding);
        out.extend((self.entries.len() as u16).to_le_bytes());
        out.extend(((self.aliases.len() / ALIAS) as u16).to_le_bytes());
        let mut offset = HEADER + (self.entries.len() + 1) * ENTRY + self.aliases.len();
        for (id, text) in &self.entries {
            out.extend(id.to_le_bytes());
            out.extend((offset as u32).to_le_bytes());
            offset += text.len();
        }
        out.extend(0u16.to_le_bytes());
        out.extend((offset as u32).to_le_bytes());
        out.extend(&self.aliases);
        out.extend(self.entries.iter().flat_map(|(_, text)| text));
        out
    }
}

fn read(path: &Path) -> io::Result<Pak> {
    Pak::parse(&fs::read(path)?)
        .ok_or_else(|| io::Error::other(format!("not a data pack: {}", path.display())))
}

/// What `rename_engine` changed.
#[derive(Debug, Default, PartialEq)]
pub struct Changed {
    pub texts: usize,
    pub logos: usize,
}

/// Text packs are `locales/*.pak`, and `<language>.lproj/locale.pak` on macOS.
#[derive(Default)]
struct Packs {
    texts: Vec<PathBuf>,
    others: Vec<PathBuf>,
}

impl Packs {
    fn find(&mut self, dir: &Path) -> io::Result<()> {
        let has_texts = dir
            .file_name()
            .is_some_and(|d| d == "locales" || d.to_string_lossy().ends_with(".lproj"));
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            // The macOS framework links to its own folders.
            if path.is_symlink() {
                continue;
            }
            if path.is_dir() {
                self.find(&path)?;
            } else if path.extension().is_some_and(|e| e == "pak") {
                let packs = if has_texts {
                    &mut self.texts
                } else {
                    &mut self.others
                };
                packs.push(path);
            }
        }
        Ok(())
    }
}

/// Puts Oxbow's name and logo into every engine under `dir`. Running it again
/// changes nothing.
pub fn rename_engine(dir: &Path) -> io::Result<Changed> {
    let mut packs = Packs::default();
    packs.find(dir)?;
    let mut changed = Changed::default();

    // The folder may hold several engines, each with its own English texts.
    let mut found_english = false;
    for english in &packs.texts {
        // How far up the folder with all languages is.
        let levels = if english.ends_with("locales/en-US.pak") {
            1
        } else if english.ends_with("en.lproj/locale.pak") {
            2
        } else {
            continue;
        };
        found_english = true;
        let root = english.ancestors().nth(levels).unwrap_or(dir);
        let rules: HashMap<u16, Rule> = read(english)?
            .all()
            .map(|(id, text)| (id, rule(&String::from_utf8_lossy(text))))
            .collect();
        for path in packs.texts.iter().filter(|p| p.starts_with(root)) {
            changed.texts += rewrite(path, |id, bytes| {
                // Without an English text to go by, leave it alone.
                let text = std::str::from_utf8(bytes).ok()?;
                Some(rename(text, *rules.get(&id)?).into_bytes())
            })?;
        }
    }
    if !found_english {
        return Err(io::Error::other(format!(
            "no English texts in {}",
            dir.display()
        )));
    }

    for path in &packs.others {
        changed.logos += rewrite(path, |_, bytes| logos::replacement(bytes).map(Into::into))?;
    }
    Ok(changed)
}

/// Replaces entries of one pack with what `new` returns for them, and returns
/// how many became different.
fn rewrite(path: &Path, new: impl Fn(u16, &[u8]) -> Option<Vec<u8>>) -> io::Result<usize> {
    let mut pak = read(path)?;
    let mut changed = 0;
    for (id, bytes) in &mut pak.entries {
        if let Some(new) = new(*id, bytes).filter(|new| new != bytes) {
            *bytes = new;
            changed += 1;
        }
    }
    if changed > 0 {
        fs::write(path, pak.write())?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &str) -> String {
        rename(text, rule(text))
    }

    #[test]
    fn names_the_browser() {
        assert_eq!(all("Relaunch Chromium?"), "Relaunch Oxbow?");
        assert_eq!(all("Remove from Chrome"), "Remove from Oxbow");
        assert_eq!(all("Chromium’s limit"), "Oxbow’s limit");
        assert_eq!(all("Chromiumを再起動"), "Oxbowを再起動");
        assert_eq!(all("$1Chromium can"), "$1Oxbow can");
    }

    #[test]
    fn keeps_other_products_and_credits() {
        for text in [
            "Go to the Chrome Web Store",
            "Import from Google Chrome",
            "Chromebook and ChromeOS",
            "Copyright 2026 The Chromium Authors. All rights reserved.",
            "chrome://settings",
        ] {
            assert_eq!(all(text), text);
        }
        assert_eq!(
            all(
                r#"Chromium is made possible by the <a href="$1">Chromium</a> open source project"#
            ),
            r#"Oxbow is made possible by the <a href="$1">Chromium</a> open source project"#
        );
        // The renamed text has to stay as it is when the tool runs again.
        let credit = "Chrome is made possible by the Chromium open source project";
        let renamed = "Oxbow is made possible by the Chromium open source project";
        assert_eq!(all(credit), renamed);
        assert_eq!(all(renamed), renamed);
    }

    #[test]
    fn knows_logos_by_content() {
        // Our own pictures are not Chromium's, so a second run finds nothing.
        assert_eq!(
            logos::replacement(include_bytes!("../logos/icon-32.png")),
            None
        );
        assert_eq!(logos::replacement(b"\x89PNG"), None);
    }

    #[test]
    fn writes_what_it_read() {
        let pak = Pak {
            encoding: [1, 0, 0, 0],
            entries: vec![(7, b"About Chromium".to_vec()), (9, b"".to_vec())],
            aliases: vec![8, 0, 0, 0],
        };
        let bytes = pak.write();
        assert_eq!(Pak::parse(&bytes).unwrap().write(), bytes);
        assert!(Pak::parse(&bytes[..bytes.len() - 1]).is_none());
    }
}
