use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread;

use anyhow::Result;
use dirs::cache_dir;
use qtbridge::{QThreadHandle, QmlObject};
use serde_json::{Map, Value, json};
use shlex::try_join;

use super::Library;
use super::entry::{Entry, Staged, unique_id};
use super::icon::extract_icon;
use super::paths::app_dir;
use super::prefix::{program_description, shortcut_targets};
use super::process::{command_line, run_monitored};
use super::runner::{default_proton, env_for};
use crate::proton::{download, install_root, latest_release};
use crate::recipe::launch::split_arguments;
use crate::recipe::{
    Context, Env, Host, Installed, InstalledProgram, Installer, Prompt, Run, Status, install,
    read_installers,
};

struct GuiHost {
    thread: Arc<QThreadHandle<Library>>,
    answers: Mutex<Receiver<Option<String>>>,
    cancelled: Arc<AtomicBool>,
    pgid: Arc<AtomicI32>,
}

fn prompt_json(prompt: &Prompt) -> String {
    match prompt {
        Prompt::File { title, id, url } => json!({ "kind": "file", "title": title, "id": id, "url": url }),
        Prompt::Menu { description, options, preselect } => json!({
            "kind": "menu",
            "description": description,
            "options": options.iter().map(|(value, label)| json!({ "value": value, "label": label })).collect::<Vec<_>>(),
            "preselect": preselect,
        }),
        Prompt::Disc { message, requires } => json!({ "kind": "disc", "message": message, "requires": requires }),
        Prompt::ExternalPath { path, dir } => json!({ "kind": "path", "path": path, "dir": dir }),
    }
    .to_string()
}

impl Host for GuiHost {
    fn status(&self, status: Status) {
        let status = String::from(status);
        self.thread
            .invoke_mut(move |library| library.set_status(status));
    }

    fn log(&self, line: String) {
        self.thread
            .invoke_mut(move |library| library.append_log(&line));
    }

    fn progress(&self, fraction: f64) {
        self.thread
            .invoke_mut(move |library| library.set_progress(fraction));
    }

    fn ask(&self, prompt: Prompt) -> Option<String> {
        let json = prompt_json(&prompt);
        self.thread
            .invoke_mut(move |library| library.set_recipe_prompt(json));
        let answer = self.answers.lock().ok()?.recv().ok().flatten();
        self.thread
            .invoke_mut(|library| library.set_recipe_prompt("null".to_string()));
        answer
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn run(&self, run: Run) -> Result<i32> {
        self.log(command_line(&run.program, &run.args, &run.env));
        Ok(run_monitored(run, &self.pgid, &self.thread)?)
    }
}

fn ensure_default_proton(host: &GuiHost) -> Result<()> {
    if !default_proton().is_empty() {
        return Ok(());
    }
    let release = latest_release()?;
    download(
        &release,
        &install_root(),
        &|status: Status, fraction: f64| {
            host.status(status);
            host.progress(fraction);
        },
        &|| host.cancelled(),
    )?;
    host.progress(-1.0);
    Ok(())
}

pub(crate) fn stage(library: &mut Library, source: &Path) {
    let installers = match read_installers(source) {
        Ok(installers) if !installers.is_empty() => installers,
        Ok(_) => {
            library.append_log(&format!(
                "{}: no installer in this script",
                source.display()
            ));
            return;
        }
        Err(e) => {
            library.append_log(&format!("{}: {e:#}", source.display()));
            return;
        }
    };
    let staged = Staged {
        name: installers[0].name.clone(),
        description: installers[0].description.clone(),
        source: source.to_string_lossy().to_string(),
        kind: "recipe".to_string(),
        versions: installers
            .iter()
            .map(|installer| installer.version.clone())
            .collect(),
        ..Default::default()
    };
    library.installers = installers;
    library.set_staged(Some(staged));
}

pub(crate) fn commit_recipe(
    library: &mut Library,
    index: i32,
    root: String,
    shortcut: bool,
    width: i32,
    height: i32,
) {
    let Some(installer) = usize::try_from(index)
        .ok()
        .and_then(|index| library.installers.get(index))
        .cloned()
    else {
        return;
    };
    if library.busy {
        library.append_log("busy: another run is still in progress");
        return;
    }
    let root = if root.is_empty() {
        library.prefix_root.clone()
    } else {
        root
    };
    let id = unique_id(&installer.name, &library.entries);
    let template = Entry {
        id: id.clone(),
        name: installer.name.clone(),
        prefix: PathBuf::from(&root).join(&id).to_string_lossy().to_string(),
        installer: library
            .staged
            .as_ref()
            .map(|staged| staged.source.clone())
            .unwrap_or_default(),
        ..Default::default()
    };
    let installed = library
        .entries
        .iter()
        .filter(|entry| !entry.directory.is_empty())
        .map(|entry| InstalledProgram {
            program_slug: entry.program_slug.clone(),
            installer_slug: entry.installer_slug.clone(),
            directory: entry.directory.clone(),
            program: [
                ("exe", entry.exe.clone()),
                (
                    "args",
                    try_join(entry.args.iter().map(String::as_str)).unwrap_or_default(),
                ),
                ("working_dir", entry.working_dir.clone()),
                ("prefix", entry.prefix.clone()),
            ]
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(key, value)| (key.to_string(), Value::String(value)))
            .collect(),
            system: entry.system.clone(),
            runner: entry.runner.clone(),
        })
        .collect();
    let overrides = library.overrides();
    let resolution = (width.max(0) as u32, height.max(0) as u32);

    library.set_busy(true);
    library.set_status(
        Status::Installing {
            name: installer.name.clone(),
        }
        .into(),
    );
    library.cancelled.store(false, Ordering::SeqCst);
    let (sender, receiver) = channel();
    library.prompt_answers = Some(sender);
    let host = GuiHost {
        thread: Arc::new(library.get_thread_handle()),
        answers: Mutex::new(receiver),
        cancelled: Arc::clone(&library.cancelled),
        pgid: Arc::clone(&library.running_pgid),
    };
    thread::spawn(move || {
        let result = ensure_default_proton(&host).and_then(|_| {
            let mut env = env_for(&template, &Env::new());
            env.shift_remove("WINEPREFIX");
            let context = Context {
                target: PathBuf::from(&template.prefix),
                cache_root: cache_dir()
                    .unwrap_or_default()
                    .join("winapps")
                    .join("installer"),
                env,
                overrides,
                resolution,
                installed,
            };
            install(&host, installer.clone(), context)
        });
        let result = result.map_err(|e| format!("{e:#}"));
        host.thread.invoke_mut(move |library| {
            library.finish_recipe(installer, template, result, shortcut)
        });
    });
}

pub(crate) fn answer_prompt(library: &mut Library, answer: String, accepted: bool) {
    if let Some(sender) = &library.prompt_answers {
        let _ = sender.send(accepted.then_some(answer));
    }
}

fn text_of(map: &Map<String, Value>, key: &str) -> String {
    map.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

impl Library {
    fn finish_recipe(
        &mut self,
        installer: Installer,
        template: Entry,
        result: Result<Installed, String>,
        shortcut: bool,
    ) {
        self.prompt_answers = None;
        self.set_recipe_prompt("null".to_string());
        let cancelled = self.cancelled.swap(false, Ordering::SeqCst);
        if cancelled {
            self.installers.clear();
            self.set_staged(None);
        }
        self.set_busy(false);
        self.set_status(String::new());
        self.set_progress(-1.0);
        let installed = match result {
            Ok(installed) => installed,
            Err(_) if cancelled => return,
            Err(message) => {
                self.append_log(&message);
                return;
            }
        };
        self.append_log(&installed.message);
        let directory = installed.directory.clone().unwrap_or_default();
        if installed.extends {
            self.append_log(&format!(
                "{} was installed into {}",
                installer.name,
                directory.display()
            ));
            self.installers.clear();
            self.set_staged(None);
            return;
        }
        let resolve = |path: String| match path.is_empty() || Path::new(&path).is_absolute() {
            true => path,
            false => directory.join(path).to_string_lossy().to_string(),
        };
        let program = &installed.program;
        let launch_configs: Vec<Map<String, Value>> = program
            .get("launch_configs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|config| config.as_object().cloned())
            .collect();
        let prefix = installed.prefix.to_string_lossy().to_string();
        let mut main = Entry {
            exe: resolve(text_of(program, "exe")),
            args: split_arguments(&text_of(program, "args")),
            working_dir: resolve(text_of(program, "working_dir")),
            prefix: prefix.clone(),
            group: if launch_configs.is_empty() {
                String::new()
            } else {
                installer.name.clone()
            },
            kind: "recipe".to_string(),
            description: installer.description.clone(),
            program_slug: installer.program_slug.clone(),
            installer_slug: installer.slug.clone(),
            directory: directory.to_string_lossy().to_string(),
            system: installed.system.clone(),
            runner: installed.runner.clone(),
            ..template
        };
        if !launch_configs.is_empty()
            && let Some(shortcut) = shortcut_targets(Path::new(&prefix))
                .into_iter()
                .find(|shortcut| main.launches(shortcut))
        {
            main.id = String::new();
            main.name = shortcut.name;
        }
        let mut entries = vec![main.clone()];
        for (index, config) in launch_configs.iter().enumerate() {
            let name = Some(text_of(config, "name"))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| format!("{} {}", installer.name, index + 2));
            entries.push(Entry {
                id: String::new(),
                name,
                exe: resolve(text_of(config, "exe")),
                args: split_arguments(&text_of(config, "args")),
                working_dir: resolve(text_of(config, "working_dir")),
                ..main.clone()
            });
        }
        for mut entry in entries {
            let exe = PathBuf::from(&entry.exe);
            if !exe.is_file() {
                self.append_log(&format!(
                    "{} was not installed, {} is missing",
                    entry.name, entry.exe
                ));
                continue;
            }
            if entry.id.is_empty() {
                entry.id = unique_id(&entry.name, &self.entries);
            }
            if let Some(icon) = extract_icon(&exe, &app_dir(&entry.id)) {
                entry.icon = icon;
            }
            if entry.description.is_empty() {
                entry.description =
                    program_description(Path::new(&prefix), &entry.exe, &entry.name);
            }
            self.append_log(&format!("added {} from {}", entry.name, installer.name));
            self.register(entry, shortcut);
        }
        self.installers.clear();
        self.set_staged(None);
    }
}
