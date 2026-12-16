use qtbridge::QmlObject;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::spawn;

use super::database::search;
use super::entry::{Entry, save_entries, write_desktop_entry};
use super::icon::extract_icon;
use super::paths::{app_dir, data_dir, desktop_file, read_flag};
use super::prefix::{looks_like_a_prefix, prefix_exes};
use super::runner::{self, chosen_proton, env_for, installed_build, sync_theme};
use super::{Library, json_list};
use crate::proton::{
    DISPLAY_NAME, download, install_root, install_runtime, installed_tag, latest_release, tools,
};
use crate::recipe::Status;

pub(crate) fn launch(library: &mut Library, id: String) {
    let Some(entry) = library.entry(&id).cloned() else {
        library.append_log(&format!("unknown app: {id}"));
        return;
    };
    if entry.exe.is_empty() {
        library.append_log(&format!("{}: no executable picked yet", entry.name));
        return;
    }
    if chosen_proton().is_none() && installed_tag().is_some() {
        library.run_now(&entry);
        library.prepare_proton(None);
        return;
    }
    if library.prepare_proton(Some(id)) {
        return;
    }
    library.run_now(&entry);
}

pub(crate) fn winetricks(library: &mut Library, id: String) {
    let Some(entry) = library.entry(&id).cloned() else {
        return;
    };
    sync_theme(&entry);
    let env = env_for(&entry, &library.overrides());
    let status = Status::Winetricks {
        name: entry.name.clone(),
    };
    library.spawn(
        "umu-run".to_string(),
        vec!["winetricks".to_string(), "--gui".to_string()],
        env,
        status,
    );
}

pub(crate) fn open_prefix(library: &mut Library, id: String) {
    let Some(entry) = library.entry(&id).cloned() else {
        return;
    };
    match Command::new("xdg-open").arg(&entry.prefix).spawn() {
        Ok(_) => library.append_log(&format!("opened {}", entry.prefix)),
        Err(e) => library.append_log(&format!("xdg-open failed: {e}")),
    }
}

pub(crate) fn set_exe(library: &mut Library, id: String, exe: String) {
    let needs_icon = library.entry(&id).is_some_and(|e| e.icon.is_empty());
    let icon = if needs_icon {
        extract_icon(Path::new(&exe), &app_dir(&id)).unwrap_or_default()
    } else {
        String::new()
    };
    library.update_entry(&id, |entry| {
        entry.exe = exe;
        entry.args.clear();
        if !icon.is_empty() {
            entry.icon = icon;
        }
    });
}

pub(crate) fn set_details(
    library: &mut Library,
    id: String,
    description: String,
    categories: String,
) {
    library.update_entry(&id, |entry| {
        entry.description = description;
        entry.categories = categories;
    });
}

pub(crate) fn set_shortcut(library: &mut Library, id: String, wanted: bool) {
    let Some(entry) = library.entry(&id).cloned() else {
        return;
    };
    if wanted {
        if let Err(e) = write_desktop_entry(&entry) {
            library.append_log(&format!("could not write the desktop entry: {e}"));
            return;
        }
    } else {
        let _ = fs::remove_file(desktop_file(&id));
    }
    if let Some(stored) = library.entries.iter_mut().find(|e| e.id == id) {
        stored.shortcut = wanted;
    }
    save_entries(&library.entries);
    library.sync_entries();
}

pub(crate) fn uninstall(library: &mut Library, id: String) {
    let Some(entry) = library.entry(&id).cloned() else {
        return;
    };

    let _ = fs::remove_file(desktop_file(&id));
    let _ = fs::remove_dir_all(app_dir(&id));

    let prefix = PathBuf::from(&entry.prefix);
    let sharing: Vec<String> = library
        .entries
        .iter()
        .filter(|e| e.id != id && e.prefix == entry.prefix)
        .map(|e| e.name.clone())
        .collect();
    if !sharing.is_empty() {
        library.append_log(&format!(
            "kept {} because it is still used by {}",
            prefix.display(),
            sharing.join(", ")
        ));
    } else if entry.kind == "imported" {
        library.append_log(&format!(
            "kept {} because it was imported and not made by winapps",
            prefix.display()
        ));
    } else if looks_like_a_prefix(&prefix) {
        match fs::remove_dir_all(&prefix) {
            Ok(()) => library.append_log(&format!("removed {}", prefix.display())),
            Err(e) => library.append_log(&format!("could not remove {}: {e}", prefix.display())),
        }
        let apps = data_dir().join("apps");
        if let Some(folder) = Path::new(&entry.installer).parent() {
            if folder.parent() == Some(apps.as_path()) {
                let _ = fs::remove_dir_all(folder);
            }
        }
    } else {
        library.append_log(&format!(
            "{} does not look like a prefix, leaving it alone",
            prefix.display()
        ));
    }

    library.entries.retain(|e| e.id != id);
    save_entries(&library.entries);
    library.sync_entries();
    library.append_log(&format!("uninstalled {}", entry.name));
}

pub(crate) fn clear_log(library: &mut Library) {
    library.set_log(String::new());
}

pub(crate) fn ensure_proton(library: &mut Library) {
    library.prepare_proton(None);
}

pub(crate) fn candidates(library: &Library, id: String) -> String {
    let Some(entry) = library.entry(&id) else {
        return "[]".to_string();
    };
    json_list(&prefix_exes(Path::new(&entry.prefix)))
}

pub(crate) fn search_database(_library: &Library, needle: String) -> String {
    json_list(&search(&needle, 12))
}

pub(crate) fn default_proton(_library: &Library) -> String {
    runner::default_proton()
}

pub(crate) fn proton_tools(_library: &Library) -> String {
    json_list(&tools())
}

pub(crate) fn env_preview(library: &Library) -> String {
    let sample = Entry {
        prefix: "<prefix>".to_string(),
        umu_id: "<id>".to_string(),
        ..Default::default()
    };
    let lines: Vec<String> = env_for(&sample, &library.overrides())
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    lines.join("\n")
}

impl Library {
    fn update_entry(&mut self, id: &str, change: impl FnOnce(&mut Entry)) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) {
            change(entry);
            if entry.shortcut {
                let _ = write_desktop_entry(entry);
            }
        }
        save_entries(&self.entries);
        self.sync_entries();
    }

    pub(crate) fn run_now(&mut self, entry: &Entry) {
        self.spawn_detached(entry);
    }

    pub(crate) fn prepare_proton(&mut self, launch_after: Option<String>) -> bool {
        if self.busy || self.preparing {
            return true;
        }

        let installed = installed_tag();
        let forced = launch_after.is_none() && !self.resume_installer;
        if !forced && chosen_proton().is_some() {
            return false;
        }
        if installed.is_some() && !forced && !read_flag("proton_auto_update", true) {
            return false;
        }

        self.set_preparing(true);
        self.set_status(
            Status::Checking {
                name: DISPLAY_NAME.to_string(),
            }
            .into(),
        );
        let overrides = self.overrides();
        let thread = Arc::new(self.get_thread_handle());
        let cancel = Arc::clone(&self.cancelled);

        spawn(move || {
            let cancelled = || cancel.load(Ordering::SeqCst);
            let report = |status: Status, fraction: f64| {
                let status = String::from(status);
                thread.invoke_mut(move |library| {
                    library.set_status(status);
                    library.set_progress(fraction);
                });
            };
            let release = latest_release();
            let up_to_date = match (&release, &installed) {
                (Ok(release), Some(tag)) => &release.tag == tag,
                _ => installed.is_some(),
            };

            if !up_to_date {
                let outcome = release
                    .and_then(|release| download(&release, &install_root(), &report, &cancelled));
                let message = match outcome {
                    Ok(path) => Some(format!("compatibility tool ready: {}", path.display())),
                    Err(_) if cancelled() => None,
                    Err(e) => Some(format!("could not fetch the compatibility tool: {e:#}")),
                };
                thread.invoke_mut(move |library| {
                    if let Some(message) = message {
                        library.append_log(&message);
                    }
                    library.set_proton_build(installed_build());
                });
            }

            if !cancelled()
                && let Err(e) =
                    install_runtime(&env_for(&Entry::default(), &overrides), &report, &cancelled)
                && !cancelled()
            {
                let message = format!("could not install the Steam runtime: {e:#}");
                thread.invoke_mut(move |library| library.append_log(&message));
            }
            thread.invoke_mut(move |library| {
                library.set_status(String::new());
                library.set_progress(-1.0);
                library.resume(launch_after);
                library.set_preparing(false);
            });
        });

        true
    }

    pub(crate) fn resume(&mut self, id: Option<String>) {
        if self.resume_installer {
            self.resume_installer = false;
            if let Some(entry) = self.pending.clone() {
                if self.cancelled.load(Ordering::SeqCst) {
                    self.finish_install(-1);
                } else {
                    self.run_installer_now(entry);
                }
                return;
            }
        }
        let Some(id) = id else {
            return;
        };
        let Some(entry) = self.entry(&id).cloned() else {
            return;
        };
        self.run_now(&entry);
    }
}
