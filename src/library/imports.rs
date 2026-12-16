use serde_json::{from_str, json};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use url::Url;

use super::Library;
use super::classify::{describe, looks_like_installer};
use super::database;
use super::entry::{Entry, Staged, save_entries, unique_id, write_desktop_entry};
use super::icon::{extract_icon, shortcut_icon};
use super::paths::{app_dir, desktop_file, scan_dir, staging_dir};
use super::prefix::{ShortcutInfo, looks_like_a_prefix, shortcut_targets, suite_name};
use super::recipes;
use crate::recipe::looks_like_script;

pub(crate) fn prepare(library: &mut Library, file: String) {
    let Some(source) = local_path(&file) else {
        library.append_log(&format!("not a local file: {file}"));
        return;
    };
    if looks_like_script(&source) {
        recipes::stage(library, &source);
        return;
    }
    let (Some(file_name), Some(stem)) = (source.file_name(), source.file_stem()) else {
        library.append_log(&format!("not a file: {}", source.display()));
        return;
    };

    let staging = staging_dir();
    let _ = fs::remove_dir_all(&staging);
    let local = staging.join(file_name);
    if let Err(e) = fs::create_dir_all(&staging).and_then(|_| fs::copy(&source, &local)) {
        library.append_log(&format!(
            "could not copy {} to {}: {e}",
            source.display(),
            staging.display()
        ));
        return;
    }

    let (name, description) = describe(&local);
    let mut staged = Staged {
        name: name.unwrap_or_else(|| stem.to_string_lossy().to_string()),
        description: description.unwrap_or_default(),
        source: local.to_string_lossy().to_string(),
        kind: if looks_like_installer(&local) {
            "installer"
        } else {
            "portable"
        }
        .to_string(),
        icon: extract_icon(&local, &staging).unwrap_or_default(),
        ..Default::default()
    };
    if let Some(hit) = database::lookup(&staged.name) {
        staged.store = hit.store;
        staged.umu_id = hit.umu_id;
    }
    library.set_staged(Some(staged));
}

pub(crate) fn commit_portable(
    library: &mut Library,
    name: String,
    description: String,
    categories: String,
    umu_id: String,
    store: String,
    shortcut: bool,
) {
    let root = library.prefix_root.clone();
    let details = Entry {
        name,
        description,
        categories,
        umu_id,
        store,
        ..Default::default()
    };
    let Some(mut entry) = library.adopt_staged(details, &root) else {
        return;
    };
    entry.exe = entry.installer.clone();
    entry.kind = "portable".to_string();
    let name = entry.name.clone();
    library.register(entry, shortcut);
    library.append_log(&format!("{name} added as a standalone program"));
    discard_staged(library);
}

pub(crate) fn commit_installer(
    library: &mut Library,
    name: String,
    root: String,
    description: String,
    categories: String,
    umu_id: String,
    store: String,
    shortcut: bool,
) {
    let root = if root.is_empty() {
        library.prefix_root.clone()
    } else {
        root
    };
    let details = Entry {
        name,
        description,
        categories,
        umu_id,
        store,
        ..Default::default()
    };
    let Some(entry) = library.adopt_staged(details, &root) else {
        return;
    };
    library.pending_shortcut = shortcut;
    library.set_staged(Some(Staged::from(&entry)));
    library.start_installer(entry);
}

pub(crate) fn discard_staged(library: &mut Library) {
    library.installers.clear();
    let _ = fs::remove_dir_all(staging_dir());
    library.set_staged(None);
}

pub(crate) fn import_prefix(
    library: &mut Library,
    prefix: String,
    picked: String,
    group: String,
    shortcut: bool,
) {
    let prefix = PathBuf::from(prefix);
    let picked: Vec<Entry> = from_str(&picked).unwrap_or_default();
    let programs = shortcut_targets(&prefix)
        .into_iter()
        .filter(|program| picked.iter().any(|e| e.launches(program)))
        .collect();
    let template = Entry {
        prefix: prefix.to_string_lossy().to_string(),
        group: group.trim().to_string(),
        kind: "imported".to_string(),
        ..Default::default()
    };
    library.add_programs(&template, programs, shortcut);
}

pub(crate) fn scan_prefix(library: &Library, folder: String) -> String {
    let Some(folder) = local_path(&folder) else {
        return "null".to_string();
    };
    let prefix = folder.canonicalize().unwrap_or(folder);
    if !looks_like_a_prefix(&prefix) {
        return "null".to_string();
    }

    let prefix_text = prefix.to_string_lossy().to_string();
    let programs = shortcut_targets(&prefix);
    let group = library
        .entries
        .iter()
        .find(|e| e.prefix == prefix_text && !e.group.is_empty())
        .map(|e| e.group.clone())
        .or_else(|| suite_name(&prefix, &programs))
        .or_else(|| {
            prefix
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
        })
        .unwrap_or_default();

    let scan = scan_dir();
    let _ = fs::remove_dir_all(&scan);
    let mut known = 0;
    let mut apps = Vec::new();
    for (index, program) in programs.into_iter().enumerate() {
        if library.entries.iter().any(|e| e.launches(&program)) {
            known += 1;
            continue;
        }
        let icon = shortcut_icon(&program, &scan.join(index.to_string())).unwrap_or_default();
        apps.push(Entry {
            name: program.name,
            exe: program.exe,
            args: program.args,
            description: program.description,
            icon,
            ..Default::default()
        });
    }
    json!({
        "prefix": prefix_text,
        "group": group,
        "apps": apps,
        "known": known,
    })
    .to_string()
}

pub(crate) fn discard_scan(_library: &Library) {
    let _ = fs::remove_dir_all(scan_dir());
}

impl Library {
    fn adopt_staged(&mut self, details: Entry, prefix_root: &str) -> Option<Entry> {
        let staged = self.staged.clone()?;
        let id = unique_id(&details.name, &self.entries);
        let dir = app_dir(&id);
        let prefix = PathBuf::from(prefix_root).join(&id);
        self.pending_prefix_created = !prefix.exists();
        if let Err(e) = fs::create_dir_all(&dir).and_then(|_| fs::create_dir_all(&prefix)) {
            self.append_log(&format!("could not create {}: {e}", prefix.display()));
            return None;
        }

        let source = PathBuf::from(&staged.source);
        let local = dir.join(source.file_name()?);
        if let Err(e) = move_file(&source, &local) {
            self.append_log(&format!("could not move {}: {e}", source.display()));
            return None;
        }

        let icon = dir.join("icon.png");
        let icon = if !staged.icon.is_empty() && move_file(Path::new(&staged.icon), &icon).is_ok() {
            icon.to_string_lossy().to_string()
        } else {
            String::new()
        };

        Some(Entry {
            id,
            installer: local.to_string_lossy().to_string(),
            prefix: prefix.to_string_lossy().to_string(),
            icon,
            kind: staged.kind,
            description: if details.description.is_empty() {
                staged.description
            } else {
                details.description
            },
            ..details
        })
    }

    pub(crate) fn register(&mut self, mut entry: Entry, shortcut: bool) {
        if shortcut {
            match write_desktop_entry(&entry) {
                Ok(()) => {
                    entry.shortcut = true;
                    self.append_log(&format!(
                        "desktop entry written to {}",
                        desktop_file(&entry.id).display()
                    ));
                }
                Err(e) => self.append_log(&format!("could not write the desktop entry: {e}")),
            }
        }
        self.entries.retain(|e| e.id != entry.id);
        self.entries.push(entry);
        save_entries(&self.entries);
        self.sync_entries();
    }

    pub(crate) fn add_programs(
        &mut self,
        template: &Entry,
        programs: Vec<ShortcutInfo>,
        shortcut: bool,
    ) {
        for program in programs {
            if self.entries.iter().any(|e| e.launches(&program)) {
                continue;
            }
            let id = unique_id(&program.name, &self.entries);
            let icon = shortcut_icon(&program, &app_dir(&id)).unwrap_or_default();
            let entry = Entry {
                id,
                name: program.name,
                exe: program.exe,
                args: program.args,
                description: program.description,
                icon,
                shortcut: false,
                ..template.clone()
            };
            self.append_log(&format!("added {} from {}", entry.name, entry.prefix));
            self.register(entry, shortcut);
        }
    }
}

fn local_path(url: &str) -> Option<PathBuf> {
    Url::parse(url).ok()?.to_file_path().ok()
}

fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to).or_else(|_| fs::copy(from, to).map(|_| ()))
}
