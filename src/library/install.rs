use notify::event::CreateKind;
use notify::{Config, Error, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use qtbridge::QmlObject;
use std::fs;
use std::mem::take;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::spawn;
use std::time::{Duration, Instant};

use super::Library;
use super::classify::is_msi;
use super::entry::{Entry, slugify};
use super::icon::{extract_icon, shortcut_icon};
use super::paths::{app_dir, read_flag};
use super::prefix::{prefix_exes, program_description, shortcut_targets, suite_name};
use super::runner::{chosen_proton, env_for};
use crate::proton::installed_tag;
use crate::recipe::Status;

const SETTLE: Duration = Duration::from_secs(6);
const WATCH_LIMIT: Duration = Duration::from_secs(60 * 60);

pub(crate) fn run_installer(library: &mut Library, id: String) {
    let Some(entry) = library.entry(&id).cloned() else {
        library.append_log(&format!("unknown app: {id}"));
        return;
    };
    library.pending_shortcut = entry.shortcut;
    library.pending_prefix_created = false;
    library.start_installer(entry);
}

impl Library {
    pub(crate) fn start_installer(&mut self, entry: Entry) {
        self.cancelled.store(false, Ordering::SeqCst);
        self.pending = Some(entry.clone());
        if self.prepare_proton_for_install() {
            return;
        }
        self.run_installer_now(entry);
    }

    fn prepare_proton_for_install(&mut self) -> bool {
        if chosen_proton().is_some() {
            return false;
        }
        if installed_tag().is_some() && !read_flag("proton_auto_update", true) {
            return false;
        }
        self.resume_installer = true;
        self.prepare_proton(None)
    }

    pub(crate) fn run_installer_now(&mut self, entry: Entry) {
        let prefix = PathBuf::from(&entry.prefix);
        let env = env_for(&entry, &self.overrides());
        let args = if is_msi(Path::new(&entry.installer)) {
            vec![
                "msiexec".to_string(),
                "/i".to_string(),
                entry.installer.clone(),
            ]
        } else {
            vec![entry.installer.clone()]
        };
        let status = Status::Installing {
            name: entry.name.clone(),
        };

        self.pending_before = prefix_exes(&prefix);
        self.pending = Some(entry);
        self.spawn("umu-run".to_string(), args, env, status);
        self.watch_for_shortcut(prefix);
    }

    fn watch_for_shortcut(&mut self, prefix: PathBuf) {
        let watching = Arc::clone(&self.watching);
        if watching.swap(true, Ordering::SeqCst) {
            return;
        }
        let thread = self.get_thread_handle();

        spawn(move || {
            let (sender, events) = mpsc::channel();
            let watcher =
                RecommendedWatcher::new(sender, Config::default().with_follow_symlinks(false))
                    .and_then(|mut watcher| {
                        watcher.watch(&prefix, RecursiveMode::Recursive)?;
                        Ok(watcher)
                    });
            match watcher {
                Ok(_watcher) => {
                    if wait_for_shortcut(&prefix, &events, &watching) {
                        thread.invoke_mut(|library| {
                            library.append_log(
                                "the installer created a shortcut, treating the install as finished",
                            );
                            library.finish_install(0);
                        });
                    }
                }
                Err(e) => {
                    let message =
                        format!("could not watch {} for shortcuts: {e}", prefix.display());
                    thread.invoke_mut(move |library| library.append_log(&message));
                }
            }
            watching.store(false, Ordering::SeqCst);
        });
    }

    pub(crate) fn finish_install(&mut self, code: i32) {
        let Some(mut entry) = self.pending.take() else {
            return;
        };
        let cancelled = self.cancelled.swap(false, Ordering::SeqCst);
        if cancelled {
            if self.pending_prefix_created {
                let _ = fs::remove_dir_all(&entry.prefix);
            }
            if self.entry(&entry.id).is_none() {
                let _ = fs::remove_dir_all(app_dir(&entry.id));
            }
            self.set_staged(None);
        }
        self.set_busy(false);
        self.set_status(String::new());
        self.watching.store(false, Ordering::SeqCst);
        let before = take(&mut self.pending_before);
        let shortcut = self.pending_shortcut;

        if cancelled {
            return;
        }
        if code != 0 {
            self.append_log(&format!(
                "{}: the installer exited with {code}, nothing was added",
                entry.name
            ));
            return;
        }

        let prefix = PathBuf::from(&entry.prefix);
        let mut programs = shortcut_targets(&prefix);
        if programs.len() > 1 {
            if entry.group.is_empty() {
                entry.group = suite_name(&prefix, &programs).unwrap_or(entry.name.clone());
            }
            self.add_programs(&entry, programs, shortcut);
            self.set_staged(None);
            return;
        }

        let found = programs.pop();
        let fresh: Vec<String> = prefix_exes(&prefix)
            .into_iter()
            .filter(|exe| !before.contains(exe))
            .collect();
        let Some(exe) = found
            .as_ref()
            .map(|program| program.exe.clone())
            .or_else(|| main_exe(&fresh, &entry.name))
        else {
            self.append_log(&format!(
                "{}: the installer left nothing behind, nothing was added",
                entry.name
            ));
            return;
        };
        self.append_log(&format!("{}: launching {exe}", entry.name));

        let icon = match &found {
            Some(program) => shortcut_icon(program, &app_dir(&entry.id)),
            None => extract_icon(Path::new(&exe), &app_dir(&entry.id)),
        };
        if let Some(icon) = icon {
            entry.icon = icon;
        }
        if let Some(program) = found {
            if !program.name.is_empty() {
                entry.name = program.name;
            }
            if entry.description.is_empty() {
                entry.description = program.description;
            }
            entry.args = program.args;
        } else if entry.description.is_empty() {
            entry.description = program_description(&prefix, &exe, &entry.name);
        }
        entry.exe = exe;
        self.register(entry, shortcut);
        self.set_staged(None);
    }
}

fn wait_for_shortcut(
    prefix: &Path,
    events: &Receiver<Result<Event, Error>>,
    watching: &AtomicBool,
) -> bool {
    let deadline = Instant::now() + WATCH_LIMIT;
    let mut settled_at: Option<Instant> = None;
    while watching.load(Ordering::SeqCst) && Instant::now() < deadline {
        let wait = settled_at.map_or(SETTLE, |at| at.saturating_duration_since(Instant::now()));
        match events.recv_timeout(wait) {
            Ok(event) if touches_shortcuts(&event) => settled_at = Some(Instant::now() + SETTLE),
            Err(RecvTimeoutError::Disconnected) => return false,
            _ => {}
        }
        if settled_at.is_some_and(|at| Instant::now() >= at) {
            settled_at = None;
            if !shortcut_targets(prefix).is_empty() {
                return true;
            }
        }
    }
    false
}

fn touches_shortcuts(event: &Result<Event, Error>) -> bool {
    let Ok(event) = event else {
        return true;
    };
    matches!(
        event.kind,
        EventKind::Create(CreateKind::Folder) | EventKind::Other
    ) || event.paths.iter().any(|path| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
    })
}

fn main_exe(fresh: &[String], name: &str) -> Option<String> {
    let wanted = slugify(name).replace('-', "");
    let stem = |exe: &String| {
        Path::new(exe).file_stem().map(|s| {
            s.to_string_lossy()
                .to_lowercase()
                .replace(['-', '_', ' '], "")
        })
    };
    fresh
        .iter()
        .find(|exe| stem(exe).is_some_and(|s| s == wanted))
        .or_else(|| {
            fresh
                .iter()
                .max_by_key(|exe| fs::metadata(exe).map(|m| m.len()).unwrap_or(0))
        })
        .cloned()
}
