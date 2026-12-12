use freedesktop_desktop_entry::DesktopEntry;
use serde::{Deserialize, Serialize};

use super::paths::{app_dir, applications_dir, desktop_file, library_file, save_json};
use super::prefix::ShortcutInfo;

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Entry {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) exe: String,
    pub(crate) args: Vec<String>,
    pub(crate) installer: String,
    pub(crate) prefix: String,
    pub(crate) group: String,
    pub(crate) gameid: String,
    pub(crate) icon: String,
    pub(crate) kind: String,
    pub(crate) description: String,
    pub(crate) store: String,
    pub(crate) categories: String,
    pub(crate) shortcut: bool,
}

#[derive(Serialize, Clone, Default)]
pub(crate) struct Staged {
    pub(crate) name: String,
    pub(crate) source: String,
    pub(crate) kind: String,
    pub(crate) icon: String,
    pub(crate) description: String,
    pub(crate) store: String,
    pub(crate) gameid: String,
}

impl Entry {
    pub(crate) fn gameid_or_default(&self) -> String {
        if self.gameid.is_empty() {
            format!("umu-{}", self.id)
        } else {
            self.gameid.clone()
        }
    }

    pub(crate) fn launches(&self, program: &ShortcutInfo) -> bool {
        self.exe == program.exe && self.args == program.args
    }
}

impl From<&Entry> for Staged {
    fn from(entry: &Entry) -> Self {
        Self {
            name: entry.name.clone(),
            source: entry.installer.clone(),
            kind: entry.kind.clone(),
            icon: entry.icon.clone(),
            description: entry.description.clone(),
            store: entry.store.clone(),
            gameid: entry.gameid.clone(),
        }
    }
}

pub(crate) fn load_entries() -> Vec<Entry> {
    std::fs::read_to_string(library_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub(crate) fn save_entries(entries: &[Entry]) {
    save_json(library_file(), &entries);
}

pub(crate) fn slugify(name: &str) -> String {
    let s = slug::slugify(name);
    if s.is_empty() {
        format!(
            "app-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        )
    } else {
        s
    }
}

pub(crate) fn unique_id(name: &str, entries: &[Entry]) -> String {
    let base = slugify(name);
    let mut id = base.clone();
    let mut number = 2;
    while entries.iter().any(|e| e.id == id) || app_dir(&id).exists() {
        id = format!("{base}-{number}");
        number += 1;
    }
    id
}

pub(crate) const DEFAULT_CATEGORIES: &str = "Utility;";

pub(crate) fn write_desktop_entry(entry: &Entry) -> std::io::Result<()> {
    std::fs::create_dir_all(applications_dir())?;
    let icon = if entry.icon.is_empty() {
        "org.blossomos.winapps"
    } else {
        entry.icon.as_str()
    };
    let categories = if entry.categories.is_empty() {
        DEFAULT_CATEGORIES
    } else {
        entry.categories.as_str()
    };
    let exec = format!("winapps --launch {}", entry.id);
    let gameid = entry.gameid_or_default();
    let mut desktop = DesktopEntry::from_appid(format!("winapps-{}", entry.id));
    for (key, value) in [
        ("Type", "Application"),
        ("Name", entry.name.as_str()),
        ("Comment", entry.description.as_str()),
        ("Icon", icon),
        ("Exec", exec.as_str()),
        ("Categories", categories),
        ("Terminal", "false"),
        ("StartupNotify", "true"),
        ("StartupWMClass", gameid.as_str()),
        ("X-WinApps-Id", entry.id.as_str()),
    ] {
        if !value.is_empty() {
            desktop.add_desktop_entry(key.to_string(), value.to_string());
        }
    }
    std::fs::write(desktop_file(&entry.id), desktop.to_string())
}
