use std::env;
use std::path::{Path, PathBuf};

use fs_err as fs;
use serde_json::Value;
use shellexpand::{env_with_context_no_errors, tilde};
use shlex::split;

use super::Env;
use super::yaml::{field, field_text, text};

pub(crate) struct Launch {
    pub(crate) argv: Vec<String>,
    pub(crate) env: Env,
    pub(crate) prelaunch: Option<(Vec<String>, bool)>,
    pub(crate) postexit: Option<Vec<String>>,
    pub(crate) us_layout: bool,
}

pub(crate) fn split_arguments(text: &str) -> Vec<String> {
    if let Some(words) = split(text) {
        return words;
    }
    if text.ends_with('\\') {
        return Vec::new();
    }
    ["'", "\""]
        .iter()
        .find_map(|quote| split(&format!("{text}{quote}")))
        .unwrap_or_default()
}

fn expand_vars(text: &str) -> String {
    env_with_context_no_errors(text, |name| env::var(name).ok()).into_owned()
}

fn gpu_env(env: &mut Env, card: &str) {
    let cards: Vec<String> = fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|name| {
            name.strip_prefix("card")
                .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
        })
        .collect();
    if cards.len() < 2 || !cards.iter().any(|c| c == card) {
        return;
    }
    let device = Path::new("/sys/class/drm").join(card).join("device");
    let driver = fs::read_link(device.join("driver"))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_default();
    let mut set = |key: &str, value: String| {
        env.insert(key.to_string(), value);
    };
    if driver == "nvidia" {
        set("DRI_PRIME", "1".to_string());
        set("__NV_PRIME_RENDER_OFFLOAD", "1".to_string());
        set("__GLX_VENDOR_LIBRARY_NAME", "nvidia".to_string());
        set("__VK_LAYER_NV_optimus", "NVIDIA_only".to_string());
    } else {
        let read = |name: &str| {
            fs::read_to_string(device.join(name))
                .map(|s| s.trim().trim_start_matches("0x").to_lowercase())
                .unwrap_or_default()
        };
        set(
            "DRI_PRIME",
            format!("{}:{}", read("vendor"), read("device")),
        );
    }
}

pub(crate) fn plan(system: &Value, target: Vec<String>, env: Env, late_env: Env) -> Launch {
    let mut argv = target;
    if let Some(prefix) = field_text(system, "prefix_command") {
        let mut words = split_arguments(&expand_vars(&prefix));
        words.append(&mut argv);
        argv = words;
    }
    if field(system, "single_cpu").is_some() {
        let count = field_text(system, "limit_cpu_count")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(1)
            .max(1);
        let mut words = vec![
            "taskset".to_string(),
            "-c".to_string(),
            format!("0-{}", count - 1),
        ];
        words.append(&mut argv);
        argv = words;
    }

    let mut launch_env = Env::new();
    if let Some(locale) = field_text(system, "locale") {
        launch_env.insert("LC_ALL".to_string(), locale);
    }
    if let Some(config) = field_text(system, "sdl_gamecontrollerconfig") {
        let path = PathBuf::from(tilde(&config).into_owned());
        let value = fs::read_to_string(&path).unwrap_or(config);
        launch_env.insert("SDL_GAMECONTROLLERCONFIG".to_string(), value);
    }
    if let Some(card) = field_text(system, "gpu") {
        gpu_env(&mut launch_env, &card);
    }
    if field(system, "pulse_latency").is_some() {
        launch_env.insert("PULSE_LATENCY_MSEC".to_string(), "60".to_string());
    }
    for (key, value) in system
        .get("env")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        if !key.is_empty() && !key.contains('=') && !value.is_null() {
            launch_env.insert(key.clone(), text(value));
        }
    }
    launch_env.extend(env);
    launch_env.extend(late_env);

    let command = |key: &str| {
        field_text(system, key)
            .map(|c| split_arguments(&c))
            .filter(|argv| argv.first().is_some_and(|p| Path::new(p).exists()))
    };
    Launch {
        argv,
        env: launch_env,
        prelaunch: command("prelaunch_command")
            .map(|c| (c, field(system, "prelaunch_wait").is_some())),
        postexit: command("postexit_command"),
        us_layout: field(system, "use_us_layout").is_some(),
    }
}
