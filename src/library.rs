// app library / main page
mod classify;
mod database;
mod entry;
mod icon;
mod imports;
mod install;
mod ops;
mod paths;
mod prefix;
mod process;
mod runner;

use qtbridge::qobject;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32};

use entry::{Entry, Staged, load_entries};
use paths::{default_prefix_root, read_flag, read_setting, save_setting};
use runner::installed_build;

pub use runner::launch_headless;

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
    resume_installer: bool,
    running_pgid: Arc<AtomicI32>,
    watching: Arc<AtomicBool>,
}

impl Default for Library {
    fn default() -> Self {
        let entries = load_entries();
        Self {
            entries_json: serde_json::to_string(&entries).unwrap_or_else(|_| "[]".to_string()),
            staged_json: "null".to_string(),
            log: String::new(),
            status: String::new(),
            busy: false,
            preparing: false,
            progress: -1.0,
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
            resume_installer: false,
            running_pgid: Arc::new(AtomicI32::new(0)),
            watching: Arc::new(AtomicBool::new(false)),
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
            "protonBuild" => proton_build: String, proton_build_changed, set_proton_build;
            "umuLog" => umu_log: String, umu_log_changed;
            "protonVerb" => proton_verb: String, proton_verb_changed;
            "protonPath" => proton_path: String, proton_path_changed;
            "noRuntime" => no_runtime: bool, no_runtime_changed;
            "skipRuntimeUpdate" => skip_runtime_update: bool, skip_runtime_update_changed;
            "noProton" => no_proton: bool, no_proton_changed;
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
            imports::commit_portable(name: String, description: String, categories: String, gameid: String, store: String, shortcut: bool);
            imports::commit_installer(name: String, root: String, description: String, categories: String, gameid: String, store: String, shortcut: bool);
            imports::discard_staged();
            imports::import_prefix(prefix: String, picked: String, group: String, shortcut: bool);
            install::run_installer(id: String);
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

    fn overrides(&self) -> Vec<(String, String)> {
        let mut env = Vec::new();
        if !self.umu_log.is_empty() {
            env.push(("UMU_LOG".to_string(), self.umu_log.clone()));
        }
        if !self.proton_verb.is_empty() {
            env.push(("PROTON_VERB".to_string(), self.proton_verb.clone()));
        }
        if !self.proton_path.is_empty() {
            env.push(("PROTONPATH".to_string(), self.proton_path.clone()));
        }
        if self.no_runtime {
            env.push(("UMU_NO_RUNTIME".to_string(), "1".to_string()));
        }
        if self.skip_runtime_update {
            env.push(("UMU_RUNTIME_UPDATE".to_string(), "0".to_string()));
        }
        if self.no_proton {
            env.push(("UMU_NO_PROTON".to_string(), "1".to_string()));
        }
        env
    }

    fn sync_entries(&mut self) {
        let json = serde_json::to_string(&self.entries).unwrap_or_else(|_| "[]".to_string());
        self.set_entries_json(json);
    }

    fn set_staged(&mut self, staged: Option<Staged>) {
        let json = staged
            .as_ref()
            .and_then(|s| serde_json::to_string(s).ok())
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
