use atomic_write_file::AtomicWriteFile;
use serde::Serialize;
use std::io::Write;
use std::path::PathBuf;

pub(crate) fn data_dir() -> PathBuf {
    dirs::data_dir().unwrap_or_default().join("winapps")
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
    dirs::data_dir().unwrap_or_default().join("applications")
}

pub(crate) fn desktop_file(id: &str) -> PathBuf {
    applications_dir().join(format!("winapps-{id}.desktop"))
}

pub(crate) fn settings_file() -> PathBuf {
    data_dir().join("settings.json")
}

pub(crate) fn read_settings() -> serde_json::Value {
    std::fs::read_to_string(settings_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| serde_json::json!({}))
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

pub(crate) fn save_setting(key: &str, value: impl Into<serde_json::Value>) {
    let mut settings = read_settings();
    settings[key] = value.into();
    save_json(settings_file(), &settings);
}

pub(crate) fn save_json(path: PathBuf, value: &impl Serialize) {
    let _ = std::fs::create_dir_all(data_dir());
    let Ok(text) = serde_json::to_vec_pretty(value) else {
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
