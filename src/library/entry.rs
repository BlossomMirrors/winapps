use freedesktop_desktop_entry::DesktopEntry;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, from_str};
use slug::slugify as plain_slug;
use std::env;
use std::fs;
use std::io::Result as IoResult;
use std::time::{SystemTime, UNIX_EPOCH};

use super::paths::{app_dir, applications_dir, desktop_file, library_file, save_json};
use super::prefix::ShortcutInfo;
use super::runner::sandboxed;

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
    #[serde(alias = "gameid")]
    pub(crate) umu_id: String,
    pub(crate) icon: String,
    pub(crate) kind: String,
    pub(crate) description: String,
    pub(crate) store: String,
    pub(crate) categories: String,
    pub(crate) shortcut: bool,
    pub(crate) program_slug: String,
    pub(crate) installer_slug: String,
    pub(crate) directory: String,
    pub(crate) working_dir: String,
    pub(crate) system: Map<String, Value>,
    pub(crate) runner: Map<String, Value>,
}

#[derive(Serialize, Clone, Default)]
pub(crate) struct Staged {
    pub(crate) name: String,
    pub(crate) source: String,
    pub(crate) kind: String,
    pub(crate) icon: String,
    pub(crate) description: String,
    pub(crate) store: String,
    pub(crate) umu_id: String,
    pub(crate) versions: Vec<String>,
}

impl Entry {
    pub(crate) fn umu_id_or_default(&self) -> String {
        if self.umu_id.is_empty() {
            format!("umu-{}", self.id.replace('-', "_"))
        } else {
            self.umu_id.clone()
        }
    }

    // umu turns a GAMEID matching ^umu-\w+$ into SteamAppId, anything else into 0, and
    // Proton names every window of the process tree steam_app_<SteamAppId>.
    pub(crate) fn window_class(&self) -> String {
        let umu_id = self.umu_id_or_default();
        let appid = umu_id
            .strip_prefix("umu-")
            .filter(|appid| {
                !appid.is_empty() && appid.chars().all(|c| c.is_alphanumeric() || c == '_')
            })
            .unwrap_or("0");
        format!("steam_app_{appid}")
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
            umu_id: entry.umu_id.clone(),
            versions: Vec::new(),
        }
    }
}

pub(crate) fn load_entries() -> Vec<Entry> {
    fs::read_to_string(library_file())
        .ok()
        .and_then(|s| from_str(&s).ok())
        .unwrap_or_default()
}

pub(crate) fn save_entries(entries: &[Entry]) {
    save_json(library_file(), &entries);
}

pub(crate) fn slugify(name: &str) -> String {
    let s = plain_slug(name);
    if s.is_empty() {
        format!(
            "app-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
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

fn launch_exec(id: &str) -> String {
    match sandboxed() {
        true => {
            let app =
                env::var("FLATPAK_ID").unwrap_or_else(|_| "org.blossomos.winapps".to_string());
            format!("flatpak run --command=winapps {app} --launch {id}")
        }
        false => format!("winapps --launch {id}"),
    }
}

pub(crate) fn write_desktop_entry(entry: &Entry) -> IoResult<()> {
    fs::create_dir_all(applications_dir())?;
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
    let exec = launch_exec(&entry.id);
    let window_class = entry.window_class();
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
        ("StartupWMClass", window_class.as_str()),
        ("X-WinApps-Id", entry.id.as_str()),
    ] {
        if !value.is_empty() {
            desktop.add_desktop_entry(key.to_string(), value.to_string());
        }
    }
    let path = desktop_file(&entry.id);
    let content = desktop.to_string();
    if fs::read_to_string(&path).is_ok_and(|existing| existing == content) {
        return Ok(());
    }
    fs::write(path, content)
}
