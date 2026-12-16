use std::env::{current_exe, var};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;
use which::which;

use super::entry::{Entry, load_entries};
use super::paths::{read_flag, read_setting};
use super::prefix::prefix_to_windows;
use crate::monitor;
use crate::proton::{installed, installed_tag};
use crate::recipe::Env;
use crate::recipe::launch::{Launch, plan};
use crate::recipe::wine::{Proton, apply_registry, requested_proton, runner_env};
use crate::wine::theme::{apply, system_scheme};

const OVERRIDE_KEYS: [&str; 6] = [
    "UMU_LOG",
    "PROTON_VERB",
    "PROTONPATH",
    "UMU_NO_RUNTIME",
    "UMU_RUNTIME_UPDATE",
    "UMU_NO_PROTON",
];

pub(crate) fn installed_build() -> String {
    installed_tag().unwrap_or_default()
}

pub(crate) fn chosen_proton() -> Option<String> {
    let tool = read_setting("proton_tool")?;
    if tool.starts_with('/') && !Path::new(&tool).join("proton").is_file() {
        return None;
    }
    Some(tool)
}

pub(crate) fn default_proton() -> String {
    chosen_proton().unwrap_or_else(|| {
        installed()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default()
    })
}

pub(crate) fn sandboxed() -> bool {
    Path::new("/.flatpak-info").exists()
}

pub(crate) fn sync_theme(entry: &Entry) {
    if !read_flag("follow_system_theme", true) {
        return;
    }
    let prefix = PathBuf::from(&entry.prefix);
    if !prefix.join("user.reg").is_file() {
        return;
    }
    let Some(scheme) = system_scheme() else {
        return;
    };
    let stamp = format!(
        "{scheme:?} {}",
        fs::read_to_string(prefix.join("version")).unwrap_or_default()
    );
    let stamp_path = prefix.join("winapps-theme.stamp");
    if fs::read_to_string(&stamp_path).is_ok_and(|s| s == stamp) {
        return;
    }
    if apply(&prefix, &scheme).is_ok() {
        let _ = fs::write(&stamp_path, stamp);
    }
}

pub(crate) fn launch_target(entry: &Entry) -> String {
    prefix_to_windows(Path::new(&entry.prefix), Path::new(&entry.exe))
        .unwrap_or_else(|| entry.exe.clone())
}

pub(crate) fn env_for(entry: &Entry, overrides: &Env) -> Env {
    let mut env = Env::new();
    env.insert("WINEPREFIX".to_string(), entry.prefix.clone());
    env.insert("GAMEID".to_string(), entry.umu_id_or_default());
    let store = if entry.store.is_empty() {
        "none"
    } else {
        &entry.store
    };
    env.insert("STORE".to_string(), store.to_string());
    let wayland = if read_flag("proton_wayland", true) {
        "1"
    } else {
        "0"
    };
    env.insert("PROTON_ENABLE_WAYLAND".to_string(), wayland.to_string());
    let proton = default_proton();
    if !proton.is_empty() {
        env.insert("PROTONPATH".to_string(), proton);
    }
    env.extend(overrides.clone());
    env
}

pub(crate) fn launcher(id: &str) -> Vec<String> {
    let program = match sandboxed() {
        true => "winapps".to_string(),
        false => current_exe()
            .map(|exe| exe.to_string_lossy().to_string())
            .unwrap_or_else(|_| "winapps".to_string()),
    };
    let mut argv = Vec::new();
    if sandboxed() {
        argv.push("flatpak-spawn".to_string());
    }
    argv.extend([program, "--launch".to_string(), id.to_string()]);
    argv
}

pub(crate) fn launch_command(entry: &Entry, overrides: &Env) -> (Launch, Option<PathBuf>) {
    let mut runner_vars = env_for(entry, &Env::new());
    runner_vars.extend(runner_env(&entry.runner));
    match requested_proton(&entry.runner) {
        Proton::Path(path) => {
            runner_vars.insert("PROTONPATH".to_string(), path.to_string_lossy().to_string());
        }
        Proton::Download(version) | Proton::Unknown(version) => {
            eprintln!("winapps: {version} is not installed, using the default Proton build");
        }
        Proton::Default => {}
    }
    let mut target = vec!["umu-run".to_string(), launch_target(entry)];
    target.extend(entry.args.iter().cloned());
    let launch = plan(
        &Value::Object(entry.system.clone()),
        target,
        runner_vars,
        overrides.clone(),
    );
    let cwd = Some(PathBuf::from(&entry.working_dir))
        .filter(|dir| !entry.working_dir.is_empty() && dir.is_dir())
        .or_else(|| Path::new(&entry.exe).parent().map(Path::to_path_buf))
        .filter(|dir| dir.is_dir());
    (launch, cwd)
}

fn run_hook(argv: &[String], wait: bool) {
    let Some((program, args)) = argv.split_first() else {
        return;
    };
    match Command::new(program).args(args).spawn() {
        Ok(mut child) if wait => {
            let _ = child.wait();
        }
        Ok(_) => {}
        Err(e) => eprintln!("winapps: could not run {program}: {e}"),
    }
}

fn keyboard_layout() -> Option<String> {
    let output = Command::new(which("setxkbmap").ok()?)
        .arg("-query")
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("layout:"))
        .map(|layout| layout.trim().to_string())
}

pub fn launch_headless(id: &str) -> i32 {
    let Some(entry) = load_entries().into_iter().find(|e| e.id == id) else {
        eprintln!("winapps: no app with id {id}");
        return 1;
    };
    if entry.exe.is_empty() {
        eprintln!("winapps: {} has no executable set", entry.name);
        return 1;
    }
    sync_theme(&entry);
    if let Err(e) = apply_registry(Path::new(&entry.prefix), &entry.runner) {
        eprintln!("winapps: could not apply the Wine settings: {e:#}");
    }
    let overrides: Env = OVERRIDE_KEYS
        .iter()
        .filter_map(|key| var(key).ok().map(|value| (key.to_string(), value)))
        .collect();
    let (launch, cwd) = launch_command(&entry, &overrides);
    if let Some((argv, wait)) = &launch.prelaunch {
        run_hook(argv, *wait);
    }
    let layout = launch.us_layout.then(keyboard_layout).flatten();
    if launch.us_layout && layout.is_none() {
        eprintln!("winapps: setxkbmap is not available, keeping the current keyboard layout");
    }
    if layout.is_some() {
        run_hook(&["setxkbmap".to_string(), "us".to_string()], true);
    }
    let Some((program, args)) = launch.argv.split_first() else {
        return 1;
    };
    let mut command = Command::new(program);
    command
        .args(args)
        .envs(&launch.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let code = monitor::run(command, &[], &[], false);
    if let Some(layout) = layout {
        run_hook(&["setxkbmap".to_string(), layout], true);
    }
    if let Some(argv) = &launch.postexit {
        run_hook(argv, false);
    }
    code
}
