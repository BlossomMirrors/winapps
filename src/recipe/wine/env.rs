use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::option;
use crate::proton::tools;
use crate::recipe::Env;
use crate::recipe::yaml::{text, truthy};

static GE_VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:GE-Proton|wine-ge-)(\d+)-(\d+)").unwrap());

pub(crate) enum Proton {
    Default,
    Path(PathBuf),
    Download(String),
    Unknown(String),
}

fn enabled(runner: &Map<String, Value>, key: &str, default: bool) -> bool {
    option(runner, key).map(truthy).unwrap_or(default)
}

fn filled(runner: &Map<String, Value>, key: &str) -> Option<String> {
    option(runner, key)
        .map(text)
        .filter(|value| !value.is_empty())
}

fn installed_tool(name: &str) -> Option<PathBuf> {
    tools()
        .into_iter()
        .find(|tool| tool.label == name && Path::new(&tool.value).is_absolute())
        .map(|tool| PathBuf::from(tool.value))
}

pub(crate) fn requested_proton(runner: &Map<String, Value>) -> Proton {
    let custom = filled(runner, "custom_wine_path");
    if let Some(path) = &custom
        && let Some(dir) = Path::new(path)
            .ancestors()
            .find(|dir| dir.join("proton").is_file())
    {
        return Proton::Path(dir.to_path_buf());
    }
    let Some(version) = filled(runner, "version") else {
        return custom.map(Proton::Unknown).unwrap_or(Proton::Default);
    };
    if let Some(path) = installed_tool(&version) {
        return Proton::Path(path);
    }
    let Some(caps) = GE_VERSION.captures(&version) else {
        return Proton::Unknown(version);
    };
    let tag = format!("GE-Proton{}-{}", &caps[1], &caps[2]);
    installed_tool(&tag)
        .map(Proton::Path)
        .unwrap_or(Proton::Download(tag))
}

pub(crate) fn overrides_env(overrides: &Map<String, Value>) -> String {
    overrides
        .iter()
        .filter(|(dll, _)| *dll != "winemenubuilder")
        .map(|(dll, value)| {
            let value = text(value)
                .replace(' ', "")
                .replace("builtin", "b")
                .replace("native", "n")
                .replace("disabled", "");
            (dll, value)
        })
        .filter(|(_, value)| matches!(value.as_str(), "n,b" | "b,n" | "b" | "n" | "d" | ""))
        .map(|(dll, value)| format!("{dll}={value}"))
        .chain(["winemenubuilder=".to_string()])
        .collect::<Vec<_>>()
        .join(";")
}

pub(crate) fn runner_env(runner: &Map<String, Value>) -> Env {
    let mut env = Env::new();
    let mut set = |key: &str, value: &str| {
        env.insert(key.to_string(), value.to_string());
    };
    let show_debug = option(runner, "show_debug")
        .map(text)
        .unwrap_or_else(|| "-all".to_string());
    if show_debug != "inherit" {
        let (dxvk, umu) = match show_debug.as_str() {
            "" => ("info", "warning"),
            "+all" => ("debug", "debug"),
            _ => ("error", "1"),
        };
        set("WINEDEBUG", &show_debug);
        set("DXVK_LOG_LEVEL", dxvk);
        set("UMU_LOG", umu);
    }
    if !enabled(runner, "esync", true) {
        set("PROTON_NO_ESYNC", "1");
    }
    if !enabled(runner, "fsync", true) {
        set("PROTON_NO_FSYNC", "1");
    }
    if enabled(runner, "fsr", true) {
        set("WINE_FULLSCREEN_FSR", "1");
    }
    if enabled(runner, "dxvk_nvapi", true) {
        set("DXVK_NVAPIHACK", "0");
        set("DXVK_ENABLE_NVAPI", "1");
    }
    let dxvk = enabled(runner, "dxvk", true);
    if !dxvk {
        set("PROTON_USE_WINED3D", "1");
    }
    set("PROTON_DXVK_D3D8", if dxvk { "1" } else { "0" });
    match filled(runner, "Graphics").as_deref() {
        Some("wayland") => {
            set("PROTON_ENABLE_WAYLAND", "1");
            if enabled(runner, "proton_hdr", false) {
                set("PROTON_ENABLE_HDR", "1");
            }
        }
        Some("x11") => set("PROTON_ENABLE_WAYLAND", ""),
        _ => {}
    }
    let overrides = option(runner, "overrides")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    set("WINEDLLOVERRIDES", &overrides_env(&overrides));
    env
}
