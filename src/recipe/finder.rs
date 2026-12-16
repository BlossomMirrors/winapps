use std::cmp::Reverse;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use fs_err::{self as fs, File};
use lnk::ShellLink;
use lnk::encoding::WINDOWS_1252;
use pelite::image::{
    IMAGE_FILE_DLL, IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_I386, IMAGE_SUBSYSTEM_WINDOWS_GUI,
};
use pelite::{PeFile, Wrap};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value, from_str};
use typed_path::{Utf8WindowsComponent, Utf8WindowsPath};
use walkdir::WalkDir;

pub(crate) const AUTO_WIN32_EXE: &str = "_xXx_AUTO_WIN32_xXx_";

const EXCLUDED_DIRS: [&str; 8] = [
    "Internet Explorer",
    "Windows NT",
    "Common Files",
    "Windows Media Player",
    "windows",
    "ProgramData",
    "users",
    "GameSpy Arcade",
];
const EXCLUDED_EXES: [&str; 8] = [
    "unins000",
    "uninstal",
    "update",
    "setup",
    "config.exe",
    "gsarcade.exe",
    "dosbox.exe",
    "unitycrashhandler",
];

static PROGRAM_FILES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?P<root>.*/drive_c/)program files/(?P<rest>[^/]+.*)$").unwrap()
});
static SYSTEM32: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?P<root>.*/drive_c/windows/)system32(?P<rest>/.*)?$").unwrap()
});

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GogInfo {
    #[serde(default)]
    play_tasks: Vec<PlayTask>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlayTask {
    path: Option<String>,
    working_dir: Option<String>,
    arguments: Option<String>,
    name: Option<String>,
    #[serde(default)]
    is_primary: bool,
}

pub(crate) fn windows_relative(path: &str) -> PathBuf {
    Utf8WindowsPath::new(path)
        .components()
        .filter_map(|component| match component {
            Utf8WindowsComponent::Normal(name) => Some(name),
            _ => None,
        })
        .collect()
}

pub(crate) fn fix_path_case(path: &str) -> String {
    if path.is_empty() || Path::new(path).exists() || !path.starts_with('/') {
        return path.to_string();
    }
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let mut current = PathBuf::from("/");
    for part in &parts {
        let exact = current.join(part);
        if !exact.exists() && current.is_dir() {
            let wanted = part.to_lowercase();
            let found = fs::read_dir(&current)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .find(|name| name.to_lowercase() == wanted);
            current.push(found.unwrap_or_else(|| part.to_string()));
        } else {
            current = exact;
        }
    }
    match current.components().count() == parts.len() + 1 {
        true => current.to_string_lossy().to_string(),
        false => path.to_string(),
    }
}

// Proton prefixes are always 64-bit, so 32-bit programs install to "Program Files (x86)" and their
// system DLLs live in syswow64. Scripts written for 32-bit Wine prefixes use the plain names.
pub(crate) fn wow64_path(path: &Path, win32: bool) -> PathBuf {
    let text = path.to_string_lossy();
    if win32 && let Some(caps) = SYSTEM32.captures(&text) {
        let rest = caps.name("rest").map_or("", |m| m.as_str());
        return PathBuf::from(format!("{}syswow64{rest}", &caps["root"]));
    }
    if !path.exists()
        && let Some(caps) = PROGRAM_FILES.captures(&text)
    {
        let root = Path::new(&caps["root"]);
        let rest = &caps["rest"];
        let top = rest.split('/').next().unwrap_or_default();
        let x86 = root.join("Program Files (x86)");
        if !root.join("Program Files").join(top).exists() && x86.join(top).exists() {
            return x86.join(rest);
        }
    }
    path.to_path_buf()
}

pub(crate) fn gog_config(target: &Path) -> Option<Map<String, Value>> {
    let gog = target.join("drive_c/GOG Games");
    let install_dir = fs::read_dir(&gog)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .next()?;
    let info = fs::read_dir(&install_dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with("goggame-") && name.ends_with(".info")
        })?;
    let info: GogInfo = from_str(&fs::read_to_string(info).ok()?).ok()?;
    let resolve = |path: &str| {
        let direct = fix_path_case(&install_dir.join(path).to_string_lossy());
        if Path::new(&direct).exists() {
            return direct;
        }
        let resolved = fix_path_case(&install_dir.join(windows_relative(path)).to_string_lossy());
        if Path::new(&resolved).exists() {
            resolved
        } else {
            path.to_string()
        }
    };
    let mut config = Map::new();
    let mut launch_configs = Vec::new();
    for task in info.play_tasks {
        let Some(path) = task.path else {
            continue;
        };
        let mut entry = Map::new();
        entry.insert("exe".to_string(), Value::String(resolve(&path)));
        if let Some(dir) = task.working_dir.filter(|d| !d.is_empty()) {
            entry.insert("working_dir".to_string(), Value::String(resolve(&dir)));
        }
        if let Some(args) = task.arguments.filter(|a| !a.is_empty()) {
            entry.insert("args".to_string(), Value::String(args));
        }
        if let Some(name) = task.name.filter(|n| !n.is_empty()) {
            entry.insert("name".to_string(), Value::String(name));
        }
        if task.is_primary {
            config.extend(entry);
        } else {
            launch_configs.push(Value::Object(entry));
        }
    }
    config.insert("launch_configs".to_string(), Value::Array(launch_configs));
    Some(config)
}

fn normalize_name(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .collect()
}

enum Candidate {
    Link,
    X64,
    X86,
}

fn classify(path: &Path) -> Option<Candidate> {
    if ShellLink::open(path, WINDOWS_1252).is_ok() {
        return Some(Candidate::Link);
    }
    let mut head = Vec::new();
    File::open(path)
        .ok()?
        .take(1 << 16)
        .read_to_end(&mut head)
        .ok()?;
    let pe = PeFile::from_bytes(&head).ok()?;
    let header = pe.file_header();
    let subsystem = match pe.optional_header() {
        Wrap::T32(optional) => optional.Subsystem,
        Wrap::T64(optional) => optional.Subsystem,
    };
    if header.Characteristics & IMAGE_FILE_DLL != 0 || subsystem != IMAGE_SUBSYSTEM_WINDOWS_GUI {
        return None;
    }
    match (pe, header.Machine) {
        (Wrap::T64(_), IMAGE_FILE_MACHINE_AMD64) => Some(Candidate::X64),
        (Wrap::T32(_), IMAGE_FILE_MACHINE_I386) => Some(Candidate::X86),
        _ => None,
    }
}

pub(crate) fn find_windows_executable(path: &Path) -> String {
    let folder_name = normalize_name(&path.file_name().unwrap_or_default().to_string_lossy());
    let rank = |p: &PathBuf| {
        let stem = p
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let normalized = normalize_name(&stem);
        let rank = if folder_name.is_empty() || normalized.is_empty() {
            2
        } else if normalized == folder_name {
            0
        } else if normalized.starts_with(&folder_name) || folder_name.starts_with(&normalized) {
            1
        } else {
            2
        };
        let basename = p
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        (rank, Reverse(stem.len()), basename)
    };
    let directories = WalkDir::new(path)
        .follow_links(false)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_dir());
    for dir in directories {
        let relative = dir.path().strip_prefix(path).unwrap_or(dir.path());
        if relative
            .components()
            .any(|c| EXCLUDED_DIRS.contains(&c.as_os_str().to_string_lossy().as_ref()))
        {
            continue;
        }
        let (mut links, mut x64, mut x86) = (Vec::new(), Vec::new(), Vec::new());
        for file in fs::read_dir(dir.path()).into_iter().flatten().flatten() {
            let name = file.file_name().to_string_lossy().to_lowercase();
            let file_path = file.path();
            if EXCLUDED_EXES.iter().any(|e| name.contains(e))
                || file_path.is_symlink()
                || !file_path.is_file()
            {
                continue;
            }
            match classify(&file_path) {
                Some(Candidate::Link) => links.push(file_path),
                Some(Candidate::X64) => x64.push(file_path),
                Some(Candidate::X86) => x86.push(file_path),
                None => {}
            }
        }
        let best = [links, x64, x86]
            .into_iter()
            .find(|found| !found.is_empty());
        if let Some(found) = best.and_then(|best| best.into_iter().min_by_key(|p| rank(p))) {
            return found.to_string_lossy().to_string();
        }
    }
    String::new()
}
