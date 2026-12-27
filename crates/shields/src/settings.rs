use std::{collections::BTreeSet, fs, io, path::Path};

use serde::{Deserialize, Serialize};

const FILE: &str = "shields.json";

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    disabled_sites: BTreeSet<String>,
    pub blocked_total: u64,
}

impl Settings {
    pub fn load(dir: &Path) -> Self {
        fs::read(dir.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let tmp = dir.join(format!("{FILE}.tmp"));
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(tmp, dir.join(FILE))
    }

    pub fn is_disabled(&self, host: &str) -> bool {
        self.disabled_sites.contains(host)
    }

    pub fn set_disabled(&mut self, host: String, disabled: bool) {
        if disabled {
            self.disabled_sites.insert(host);
        } else {
            self.disabled_sites.remove(&host);
        }
    }
}
