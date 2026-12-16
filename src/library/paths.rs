use atomic_write_file::AtomicWriteFile;
use dirs::{config_dir, data_dir as user_data_dir, home_dir};
use serde::Serialize;
use serde_json::{Value, from_str, json, to_vec_pretty};
use std::env::var_os;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

use super::runner::sandboxed;

fn host_dir(variable: &str, fallback: &str, own: fn() -> Option<PathBuf>) -> PathBuf {
    match var_os(variable) {
        Some(dir) => PathBuf::from(dir),
        None if sandboxed() => home_dir().unwrap_or_default().join(fallback),
        None => own().unwrap_or_default(),
    }
}

pub(crate) fn host_data_home() -> PathBuf {
    host_dir("HOST_XDG_DATA_HOME", ".local/share", user_data_dir)
}

pub(crate) fn host_config_home() -> PathBuf {
    host_dir("HOST_XDG_CONFIG_HOME", ".config", config_dir)
}

pub(crate) fn data_dir() -> PathBuf {
    user_data_dir().unwrap_or_default().join("winapps")
}

pub(crate) fn library_file() -> PathBuf {
    data_dir().join("library.json")
}

pub(crate) fn app_dir(id: &str) -> PathBuf {
    data_dir().join("apps").join(id)
}

pub(crate) fn staging_dir() -> PathBuf {
    data_dir().join("staging")
}

pub(crate) fn scan_dir() -> PathBuf {
    data_dir().join("scan")
}

pub(crate) fn applications_dir() -> PathBuf {
    host_data_home().join("applications")
}

pub(crate) fn desktop_file(id: &str) -> PathBuf {
    applications_dir().join(format!("winapps-{id}.desktop"))
}

pub(crate) fn settings_file() -> PathBuf {
    data_dir().join("settings.json")
}

pub(crate) fn read_settings() -> Value {
    fs::read_to_string(settings_file())
        .ok()
        .and_then(|s| from_str(&s).ok())
        .unwrap_or_else(|| json!({}))
}

pub(crate) fn read_setting(key: &str) -> Option<String> {
    read_settings()
        .get(key)?
        .as_str()
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

pub(crate) fn read_flag(key: &str, fallback: bool) -> bool {
    read_settings()
        .get(key)
        .and_then(|v| v.as_bool())
        .unwrap_or(fallback)
}

pub(crate) fn save_setting(key: &str, value: impl Into<Value>) {
    let mut settings = read_settings();
    settings[key] = value.into();
    save_json(settings_file(), &settings);
}

pub(crate) fn save_json(path: PathBuf, value: &impl Serialize) {
    let _ = fs::create_dir_all(data_dir());
    let Ok(text) = to_vec_pretty(value) else {
        return;
    };
    if let Ok(mut file) = AtomicWriteFile::open(path)
        && file.write_all(&text).is_ok()
    {
        let _ = file.commit();
    }
}

pub(crate) fn default_prefix_root() -> String {
    read_setting("prefix_root")
        .unwrap_or_else(|| data_dir().join("prefixes").to_string_lossy().to_string())
}
