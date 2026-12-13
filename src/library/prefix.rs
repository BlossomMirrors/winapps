use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use super::classify::{description_for, distinct};

pub(crate) fn find_exes(root: &PathBuf) -> Vec<String> {
    WalkDir::new(root)
        .max_depth(9)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            !(e.file_type().is_dir()
                && matches!(name.as_str(), "windows" | "winsxs" | "dosdevices"))
        })
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            e.file_type().is_file() && name.ends_with(".exe") && !name.contains("unins")
        })
        .take(500)
        .map(|e| e.path().to_string_lossy().to_string())
        .collect()
}

pub(crate) fn looks_like_a_prefix(path: &PathBuf) -> bool {
    path.is_dir()
        && path.components().count() > 3
        && (path.join("drive_c").is_dir() || path.join("pfx").exists())
}

pub(crate) fn find_links(root: &PathBuf) -> Vec<PathBuf> {
    WalkDir::new(root)
        .max_depth(7)
        .into_iter()
        .flatten()
        .filter(|e| {
            e.file_type().is_file()
                && e.file_name()
                    .to_string_lossy()
                    .to_lowercase()
                    .ends_with(".lnk")
        })
        .take(200)
        .map(|e| e.into_path())
        .collect()
}

pub(crate) fn windows_to_prefix(prefix: &PathBuf, windows: &str) -> Option<PathBuf> {
    let path = windows.replace('\\', "/");
    let (drive, rest) = path.split_once(":/")?;
    if !drive.eq_ignore_ascii_case("c") {
        return None;
    }
    for base in [prefix.join("drive_c"), prefix.join("pfx").join("drive_c")] {
        let Some(candidate) = find_ignoring_case(&base, rest) else {
            continue;
        };
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn find_ignoring_case(base: &Path, rest: &str) -> Option<PathBuf> {
    let mut path = base.to_path_buf();
    for part in rest.split('/').filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." {
            return None;
        }
        let exact = path.join(part);
        if exact.exists() {
            path = exact;
            continue;
        }
        let wanted = part.to_lowercase();
        path = std::fs::read_dir(&path)
            .ok()?
            .flatten()
            .find(|e| e.file_name().to_string_lossy().to_lowercase() == wanted)?
            .path();
    }
    Some(path)
}

pub(crate) fn prefix_to_windows(prefix: &Path, exe: &Path) -> Option<String> {
    let real_prefix = prefix.canonicalize().ok()?;
    let real_exe = exe.canonicalize().ok()?;
    let inside = real_exe.strip_prefix(&real_prefix).ok()?;
    let inside = inside
        .strip_prefix("pfx")
        .or_else(|_| inside.strip_prefix("."))
        .unwrap_or(inside);
    let rest = inside.strip_prefix("drive_c").ok()?;
    let parts: Vec<String> = rest
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    Some(format!("C:\\{}", parts.join("\\")))
}

#[derive(Debug)]
pub(crate) struct ShortcutInfo {
    pub(crate) name: String,
    pub(crate) exe: String,
    pub(crate) args: Vec<String>,
    pub(crate) description: String,
    pub(crate) icon: Option<(PathBuf, i32)>,
}

fn lnk_text(text: &Option<String>) -> String {
    text.as_deref()
        .unwrap_or("")
        .trim_matches(['\0', ' '])
        .to_string()
}

pub(crate) fn shortcut_targets(prefix: &PathBuf) -> Vec<ShortcutInfo> {
    let mut links = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    for root in [prefix.join("drive_c"), prefix.join("pfx").join("drive_c")] {
        let Ok(base) = root.canonicalize() else {
            continue;
        };
        if seen.contains(&base) {
            continue;
        }
        seen.push(base.clone());

        let mut dirs = vec![base.join("ProgramData/Microsoft/Windows/Start Menu/Programs")];
        for user in std::fs::read_dir(base.join("users"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if user.file_type().is_ok_and(|t| t.is_symlink()) {
                continue;
            }
            dirs.push(
                user.path()
                    .join("AppData/Roaming/Microsoft/Windows/Start Menu/Programs"),
            );
            dirs.push(user.path().join("Desktop"));
        }
        for dir in dirs {
            if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
                links.extend(find_links(&dir));
            }
        }
    }

    let mut targets: Vec<ShortcutInfo> = Vec::new();
    for link in links {
        let Ok(shell) = lnk::ShellLink::open(&link, lnk::encoding::WINDOWS_1252) else {
            continue;
        };
        let Some(target) = shell.link_target() else {
            continue;
        };
        let target_lower = target.to_lowercase();
        let file_name = target_lower.rsplit('\\').next().unwrap_or_default();
        if !file_name.ends_with(".exe") {
            continue;
        }
        if file_name.contains("unins") || target_lower.starts_with("c:\\windows\\") {
            continue;
        }
        let Some(resolved) = windows_to_prefix(prefix, &target) else {
            continue;
        };
        let name = link
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let data = shell.string_data();
        let description = Some(lnk_text(data.name_string()))
            .filter(|text| distinct(text, &name))
            .unwrap_or_default();
        let args = split_args(&lnk_text(data.command_line_arguments()));
        let icon = windows_to_prefix(prefix, &lnk_text(data.icon_location()))
            .map(|file| (file, *shell.header().icon_index()));
        let exe = resolved.to_string_lossy().to_string();
        if !targets.iter().any(|t| t.exe == exe && t.args == args) {
            targets.push(ShortcutInfo {
                name,
                exe,
                args,
                description,
                icon,
            });
        }
    }
    targets.sort_by_key(|t| t.name.to_lowercase());
    let mut uninstall = None;
    for target in targets.iter_mut().filter(|t| t.description.is_empty()) {
        target.description = find_description(prefix, &target.exe, &target.name, &mut uninstall);
    }
    targets
}

pub(crate) fn program_description(prefix: &PathBuf, exe: &str, name: &str) -> String {
    find_description(prefix, exe, name, &mut None)
}

fn find_description(
    prefix: &PathBuf,
    exe: &str,
    name: &str,
    uninstall: &mut Option<Vec<(String, String)>>,
) -> String {
    description_for(&PathBuf::from(exe), name)
        .or_else(|| {
            let windows = prefix_to_windows(prefix, Path::new(exe))?.to_lowercase();
            uninstall
                .get_or_insert_with(|| uninstall_comments(prefix))
                .iter()
                .find(|(place, _)| windows == *place || windows.starts_with(&format!("{place}\\")))
                .map(|(_, comment)| comment.clone())
                .filter(|comment| distinct(comment, name))
        })
        .unwrap_or_default()
}

fn uninstall_comments(prefix: &PathBuf) -> Vec<(String, String)> {
    let Some(base) = [prefix.join("pfx"), prefix.clone()]
        .into_iter()
        .find(|base| base.join("system.reg").is_file())
    else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for file in ["system.reg", "user.reg"] {
        let Ok(registry) = regashii::Registry::deserialize_file(base.join(file)) else {
            continue;
        };
        for (key_name, key) in registry.keys() {
            if !key_name
                .raw()
                .to_lowercase()
                .contains("\\currentversion\\uninstall\\")
            {
                continue;
            }
            let text = |value: &str| match key.get(&value.into()) {
                Some(regashii::Value::Sz(text) | regashii::Value::ExpandSz(text)) => {
                    text.trim().to_string()
                }
                _ => String::new(),
            };
            let comment = text("Comments");
            if comment.is_empty() {
                continue;
            }
            let location = text("InstallLocation");
            let icon = text("DisplayIcon");
            let icon = icon
                .rsplit_once(',')
                .filter(|(_, index)| index.trim().parse::<i32>().is_ok())
                .map_or(icon.as_str(), |(path, _)| path);
            for place in [location.as_str(), icon] {
                let place = place
                    .trim_matches('"')
                    .trim_end_matches('\\')
                    .to_lowercase();
                if place.matches('\\').count() >= 2 {
                    found.push((place, comment.clone()));
                }
            }
        }
    }
    found
}

pub(crate) fn suite_name(prefix: &PathBuf, programs: &[ShortcutInfo]) -> Option<String> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for program in programs {
        let Ok(inside) = Path::new(&program.exe).strip_prefix(prefix) else {
            continue;
        };
        let parts: Vec<String> = inside
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect();
        let Some(drive) = parts.iter().position(|p| p == "drive_c") else {
            continue;
        };
        let (Some(top), Some(folder)) = (parts.get(drive + 1), parts.get(drive + 2)) else {
            continue;
        };
        if !top.to_lowercase().starts_with("program files") || parts.len() <= drive + 3 {
            continue;
        }
        match counts.iter_mut().find(|(name, _)| name == folder) {
            Some((_, count)) => *count += 1,
            None => counts.push((folder.clone(), 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1));
    counts.into_iter().next().map(|(name, _)| name)
}

pub(crate) fn split_args(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current: Option<String> = None;
    let mut quoted = false;
    let mut backslashes = 0;
    for c in line.chars() {
        if c == '\\' {
            backslashes += 1;
            continue;
        }
        if c == '"' {
            let arg = current.get_or_insert_with(String::new);
            arg.push_str(&"\\".repeat(backslashes / 2));
            if backslashes % 2 == 1 {
                arg.push('"');
            } else {
                quoted = !quoted;
            }
            backslashes = 0;
            continue;
        }
        if backslashes > 0 {
            current
                .get_or_insert_with(String::new)
                .push_str(&"\\".repeat(backslashes));
            backslashes = 0;
        }
        if (c == ' ' || c == '\t') && !quoted {
            args.extend(current.take());
        } else {
            current.get_or_insert_with(String::new).push(c);
        }
    }
    if backslashes > 0 {
        current
            .get_or_insert_with(String::new)
            .push_str(&"\\".repeat(backslashes));
    }
    args.extend(current);
    args
}

pub(crate) fn prefix_exes(prefix: &PathBuf) -> Vec<String> {
    let mut found = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    for root in [prefix.join("drive_c"), prefix.join("pfx").join("drive_c")] {
        let Ok(real) = root.canonicalize() else {
            continue;
        };
        if !real.is_dir() || seen.contains(&real) {
            continue;
        }
        seen.push(real.clone());
        found.extend(find_exes(&real));
    }
    found.sort();
    found.dedup();
    found
}
