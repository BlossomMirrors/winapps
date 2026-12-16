// app library / main page
mod classify;
mod database;
mod entry;
mod icon;
mod imports;
mod install;
mod ops;
pub(crate) mod paths;
mod prefix;
mod process;
mod recipes;
pub(crate) mod runner;

use qtbridge::qobject;
use serde::Serialize;
use serde_json::to_string;
use std::sync::atomic::{AtomicBool, AtomicI32};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};

use crate::recipe::{Env, Installer};
use entry::{Entry, Staged, load_entries, write_desktop_entry};
use paths::{default_prefix_root, read_flag, read_setting, save_setting};
use runner::installed_build;

pub use runner::launch_headless;

pub(crate) static STARTUP_FILE: OnceLock<String> = OnceLock::new();

macro_rules! qml_object {
    (
        #[$($attribute:tt)*]
        impl $object:ident {
            properties {
                $($name:tt => $field:ident: $type:tt, $signal:ident $(, $setter:ident)?;)*
            }
            settings {
                $($setting_name:tt => $setting_field:ident: $setting_type:tt, $setting_signal:ident, $setting_setter:ident, $key:tt;)*
            }
            slots {
                $($module:ident::$slot:ident($($arg:ident: $arg_type:tt),*);)*
            }
            read_slots {
                $($read_module:ident::$read_slot:ident($($read_arg:ident: $read_arg_type:tt),*) $(-> $output:tt)?;)*
            }
        }
    ) => {
        #[$($attribute)*]
        impl $object {
            $(qproperty!($name, Member = $field, Notify = $signal);)*
            $(qproperty!($setting_name, Member = $setting_field, Write = $setting_setter, Notify = $setting_signal);)*

            $(#[qsignal] fn $signal(&mut self);)*
            $(#[qsignal] fn $setting_signal(&mut self);)*

            $($(
                fn $setter(&mut self, value: $type) {
                    if self.$field != value {
                        self.$field = value;
                        self.$signal();
                    }
                }
            )?)*

            $(
                fn $setting_setter(&mut self, value: $setting_type) {
                    if self.$setting_field != value {
                        save_setting($key, value.clone());
                        self.$setting_field = value;
                        self.$setting_signal();
                    }
                }
            )*

            $(
                #[qslot]
                fn $slot(&mut self $(, $arg: $arg_type)*) {
                    $module::$slot(self $(, $arg)*)
                }
            )*

            $(
                #[qslot]
                fn $read_slot(&self $(, $read_arg: $read_arg_type)*) $(-> $output)? {
                    $read_module::$read_slot(self $(, $read_arg)*)
                }
            )*
        }
    };
}

pub struct Library {
    entries_json: String,
    staged_json: String,
    log: String,
    status: String,
    busy: bool,
    preparing: bool,
    progress: f64,
    received: f64,
    rate: f64,
    status_before_download: Option<String>,
    proton_build: String,
    umu_log: String,
    proton_verb: String,
    proton_path: String,
    no_runtime: bool,
    skip_runtime_update: bool,
    no_proton: bool,
    prefix_root: String,
    proton_tool: String,
    auto_update: bool,
    wayland: bool,
    follow_theme: bool,
    entries: Vec<Entry>,
    staged: Option<Staged>,
    pending: Option<Entry>,
    pending_before: Vec<String>,
    pending_shortcut: bool,
    pending_prefix_created: bool,
    resume_installer: bool,
    running_pgid: Arc<AtomicI32>,
    watching: Arc<AtomicBool>,
    recipe_prompt: String,
    installers: Vec<Installer>,
    prompt_answers: Option<Sender<Option<String>>>,
    cancelled: Arc<AtomicBool>,
    startup_file: String,
}

impl Default for Library {
    fn default() -> Self {
        let entries = load_entries();
        for entry in entries.iter().filter(|entry| entry.shortcut) {
            let _ = write_desktop_entry(entry);
        }
        Self {
            entries_json: json_list(&entries),
            staged_json: "null".to_string(),
            log: String::new(),
            status: String::new(),
            busy: false,
            preparing: false,
            progress: -1.0,
            received: 0.0,
            rate: 0.0,
            status_before_download: None,
            proton_build: installed_build(),
            umu_log: String::new(),
            proton_verb: "waitforexitandrun".to_string(),
            proton_path: String::new(),
            no_runtime: false,
            skip_runtime_update: false,
            no_proton: false,
            prefix_root: default_prefix_root(),
            proton_tool: read_setting("proton_tool").unwrap_or_default(),
            auto_update: read_flag("proton_auto_update", true),
            wayland: read_flag("proton_wayland", true),
            follow_theme: read_flag("follow_system_theme", true),
            entries,
            staged: None,
            pending: None,
            pending_before: Vec::new(),
            pending_shortcut: false,
            pending_prefix_created: false,
            resume_installer: false,
            running_pgid: Arc::new(AtomicI32::new(0)),
            watching: Arc::new(AtomicBool::new(false)),
            recipe_prompt: "null".to_string(),
            installers: Vec::new(),
            prompt_answers: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            startup_file: STARTUP_FILE.get().cloned().unwrap_or_default(),
        }
    }
}

qml_object! {
    #[qobject(Singleton, ConvertToCamelCase)]
    impl Library {
        properties {
            "entriesJson" => entries_json: String, entries_json_changed, set_entries_json;
            "stagedJson" => staged_json: String, staged_json_changed, set_staged_json;
            "log" => log: String, log_changed, set_log;
            "status" => status: String, status_changed, set_status;
            "busy" => busy: bool, busy_changed, set_busy;
            "preparing" => preparing: bool, preparing_changed, set_preparing;
            "progress" => progress: f64, progress_changed, set_progress;
            "received" => received: f64, received_changed, set_received;
            "rate" => rate: f64, rate_changed, set_rate;
            "protonBuild" => proton_build: String, proton_build_changed, set_proton_build;
            "umuLog" => umu_log: String, umu_log_changed;
            "protonVerb" => proton_verb: String, proton_verb_changed;
            "protonPath" => proton_path: String, proton_path_changed;
            "noRuntime" => no_runtime: bool, no_runtime_changed;
            "skipRuntimeUpdate" => skip_runtime_update: bool, skip_runtime_update_changed;
            "noProton" => no_proton: bool, no_proton_changed;
            "recipePrompt" => recipe_prompt: String, recipe_prompt_changed, set_recipe_prompt;
            "startupFile" => startup_file: String, startup_file_changed;
        }
        settings {
            "prefixRoot" => prefix_root: String, prefix_root_changed, set_prefix_root, "prefix_root";
            "protonTool" => proton_tool: String, proton_tool_changed, set_proton_tool, "proton_tool";
            "autoUpdate" => auto_update: bool, auto_update_changed, set_auto_update, "proton_auto_update";
            "wayland" => wayland: bool, wayland_changed, set_wayland, "proton_wayland";
            "followTheme" => follow_theme: bool, follow_theme_changed, set_follow_theme, "follow_system_theme";
        }
        slots {
            imports::prepare(file: String);
            imports::commit_portable(name: String, description: String, categories: String, umu_id: String, store: String, shortcut: bool);
            imports::commit_installer(name: String, root: String, description: String, categories: String, umu_id: String, store: String, shortcut: bool);
            imports::discard_staged();
            imports::import_prefix(prefix: String, picked: String, group: String, shortcut: bool);
            install::run_installer(id: String);
            recipes::commit_recipe(index: i32, root: String, shortcut: bool, width: i32, height: i32);
            recipes::answer_prompt(answer: String, accepted: bool);
            process::cancel();
            ops::launch(id: String);
            ops::winetricks(id: String);
            ops::open_prefix(id: String);
            ops::set_exe(id: String, exe: String);
            ops::set_details(id: String, description: String, categories: String);
            ops::set_shortcut(id: String, wanted: bool);
            ops::uninstall(id: String);
            ops::clear_log();
            ops::ensure_proton();
        }
        read_slots {
            imports::scan_prefix(folder: String) -> String;
            imports::discard_scan();
            ops::candidates(id: String) -> String;
            ops::search_database(needle: String) -> String;
            ops::default_proton() -> String;
            ops::proton_tools() -> String;
            ops::env_preview() -> String;
        }
    }
}

impl Library {
    fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    fn overrides(&self) -> Env {
        let mut env = Env::new();
        let mut set = |key: &str, value: &str, wanted: bool| {
            if wanted {
                env.insert(key.to_string(), value.to_string());
            }
        };
        set("UMU_LOG", &self.umu_log, !self.umu_log.is_empty());
        set(
            "PROTON_VERB",
            &self.proton_verb,
            !self.proton_verb.is_empty(),
        );
        set(
            "PROTONPATH",
            &self.proton_path,
            !self.proton_path.is_empty(),
        );
        set("UMU_NO_RUNTIME", "1", self.no_runtime);
        set("UMU_RUNTIME_UPDATE", "0", self.skip_runtime_update);
        set("UMU_NO_PROTON", "1", self.no_proton);
        env
    }

    fn sync_entries(&mut self) {
        let json = json_list(&self.entries);
        self.set_entries_json(json);
    }

    fn set_staged(&mut self, staged: Option<Staged>) {
        let json = staged
            .as_ref()
            .and_then(|s| to_string(s).ok())
            .unwrap_or_else(|| "null".to_string());
        self.staged = staged;
        self.set_staged_json(json);
    }

    fn append_log(&mut self, line: &str) {
        let mut text = self.log.clone();
        text.push_str(line);
        text.push('\n');
        if text.len() > 200_000 {
            let cut = text.len() - 150_000;
            text = text[cut..].to_string();
        }
        self.set_log(text);
    }
}

fn json_list(list: &impl Serialize) -> String {
    to_string(list).unwrap_or_else(|_| "[]".to_string())
}
