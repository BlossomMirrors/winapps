use std::env;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context as _, Result, anyhow};
use fs_err::os::unix::fs::symlink;
use fs_err::{self as fs, File};
use glob::{MatchOptions, Pattern};
use hex::decode;
use pelite::{PeFile, Wrap};
use regashii::{Format, Key, KeyName, Registry, Value as RegValue, ValueName};
use regex::{Captures, Regex};
use roxmltree::{Document, Node};
use serde_json::{Map, Value};
use tempfile::Builder;

use super::{Wine, option};
use crate::recipe::Env;
use crate::recipe::archive::extract_cab;
use crate::recipe::yaml::{text, truthy};
use crate::wine::registry::{edit_user_reg, remove_value, set_value};

const MANIFEST_NAMESPACE: &str = "urn:schemas-microsoft-com:asm.v3";

static RUNTIME_VARIABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\$\(runtime\.(\w+)\)").unwrap());

pub(crate) fn apply_registry(prefix: &Path, runner: &Map<String, Value>) -> Result<()> {
    if !prefix.join("user.reg").is_file() {
        return Ok(());
    }
    create_user_symlinks(prefix);
    edit_user_reg(prefix, |registry| {
        for key in ["Audio", "Graphics"] {
            match option(runner, key)
                .map(text)
                .filter(|v| !v.is_empty() && v != "auto")
            {
                Some(value) if !(key == "Graphics" && value == "wayland") => {
                    set_value(registry, r"Software\Wine\Drivers", key, RegValue::Sz(value))
                }
                Some(_) => {}
                None => remove_value(registry, r"Software\Wine\Drivers", key),
            }
        }
        let warp = option(runner, "MouseWarpOverride")
            .map(text)
            .unwrap_or_else(|| "enable".to_string());
        set_value(
            registry,
            r"Software\Wine\DirectInput",
            "MouseWarpOverride",
            RegValue::Sz(warp),
        );
        let crash = u32::from(option(runner, "ShowCrashDialog").is_some_and(truthy));
        set_value(
            registry,
            r"Software\Wine\WineDbg",
            "ShowCrashDialog",
            RegValue::Dword(crash),
        );
        if option(runner, "Dpi").is_some_and(truthy) {
            let dpi = option(runner, "ExplicitDpi")
                .map(text)
                .and_then(|d| d.parse().ok())
                .unwrap_or(96);
            set_value(
                registry,
                r"Software\Wine\Fonts",
                "LogPixels",
                RegValue::Dword(dpi),
            );
            set_value(
                registry,
                r"Control Panel\Desktop",
                "LogPixels",
                RegValue::Dword(dpi),
            );
        }
    })
}

pub(crate) fn create_user_symlinks(prefix: &Path) {
    let Ok(name) = env::var("USER") else {
        return;
    };
    let users = prefix.join("drive_c/users");
    let user = users.join(name);
    let steam = users.join("steamuser");
    let link = |target: &Path, place: &Path| {
        if place.symlink_metadata().is_ok() {
            let _ = fs::remove_file(place);
        }
        let _ = symlink(target, place);
    };
    if user.exists() && !steam.exists() {
        link(&user, &steam);
    } else if steam.exists() && !user.exists() {
        link(&steam, &user);
    }
}

pub(crate) fn detect_prefix_arch(prefix: &Path) -> &'static str {
    fs::read_to_string(prefix.join("system.reg"))
        .ok()
        .and_then(|content| {
            content.lines().take(5).find_map(|line| {
                ["win64", "win32"]
                    .into_iter()
                    .find(|arch| line.contains(arch))
            })
        })
        .unwrap_or("win64")
}

impl Wine<'_> {
    pub(super) fn install_cab_component(
        &self,
        prefix: &Path,
        cabfile: &Path,
        component: &str,
        env: Env,
    ) -> Result<()> {
        fs::create_dir_all(&self.temp)?;
        let temp = Builder::new().prefix("cab-").tempdir_in(&self.temp)?;
        let pattern = Pattern::new(&format!("*{component}*"))?;
        let options = MatchOptions {
            case_sensitive: false,
            ..Default::default()
        };
        let file = File::open(cabfile)?;
        let extracted = extract_cab(file, cabfile, temp.path(), |name| {
            pattern.matches_with(name, options)
        })?;

        let prefix_arch = detect_prefix_arch(prefix);
        let mut registry_files = Vec::new();
        for file in &extracted {
            let name = file.to_string_lossy();
            if name.ends_with(".manifest") {
                let (registry, wow64) = manifest_registry(&fs::read_to_string(file)?, prefix_arch)?;
                if !registry.keys().is_empty() {
                    let reg = PathBuf::from(format!("{name}.reg"));
                    registry
                        .serialize_file(&reg)
                        .map_err(|e| anyhow!("{}: {e:?}", reg.display()))?;
                    registry_files.push((reg, wow64));
                }
            }
            if name.ends_with(".dll") {
                let bytes = fs::read(file)?;
                let is_64 = matches!(PeFile::from_bytes(&bytes), Ok(Wrap::T64(_)));
                let folder = if !is_64 && prefix_arch == "win64" {
                    "syswow64"
                } else {
                    "system32"
                };
                let target = prefix
                    .join("drive_c/windows")
                    .join(folder)
                    .join(file.file_name().unwrap_or_default());
                if target
                    .symlink_metadata()
                    .is_ok_and(|m| m.file_type().is_symlink())
                {
                    let _ = fs::remove_file(&target);
                }
                fs::copy(file, &target)?;
            }
        }
        for (reg, wow64) in registry_files {
            self.regedit_file(prefix, &reg, wow64, env.clone())?;
        }
        Ok(())
    }
}

fn children<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Vec<Node<'a, 'input>> {
    node.children()
        .filter(|c| {
            c.is_element()
                && c.tag_name().namespace() == Some(MANIFEST_NAMESPACE)
                && c.tag_name().name() == name
        })
        .collect()
}

fn manifest_registry(content: &str, prefix_arch: &str) -> Result<(Registry, bool)> {
    let document = Document::parse(content)?;
    let root = document.root_element();
    let arch = children(root, "assemblyIdentity")
        .first()
        .and_then(|n| n.attribute("processorArchitecture"))
        .context("the manifest has no processor architecture")?;
    let wow64 = prefix_arch == "win64" && matches!(arch, "x86" | "wow64");
    let (system32, program_files) = match wow64 {
        true => (r"C:\windows\syswow64", r"C:\Program Files (x86)"),
        false => (r"C:\windows\system32", r"C:\Program Files"),
    };
    let program_files_x86 = match prefix_arch {
        "win64" => r"C:\Program Files (x86)",
        _ => r"C:\Program Files",
    };
    let runtime = |value: &str| {
        RUNTIME_VARIABLE
            .replace_all(value, |caps: &Captures| {
                match caps[1].to_lowercase().as_str() {
                    "windows" => r"C:\windows".to_string(),
                    "help" => r"C:\windows\help".to_string(),
                    "inf" => r"C:\windows\inf".to_string(),
                    "system32" => system32.to_string(),
                    "drivers" => r"C:\windows\system32\drivers".to_string(),
                    "wbem" => format!(r"{system32}\wbem"),
                    "programfiles" => program_files.to_string(),
                    "programfilesx86" => program_files_x86.to_string(),
                    _ => caps[0].to_string(),
                }
            })
            .into_owned()
    };
    let mut registry = Registry::new(Format::Regedit5);
    if let Some(keys) = children(root, "registryKeys").first() {
        for key in keys.children().filter(|c| c.is_element()) {
            let name = key
                .attribute("keyName")
                .unwrap_or_default()
                .trim_matches('\\')
                .replace("HKEY_CLASSES_ROOT", r"HKEY_LOCAL_MACHINE\Software\Classes");
            let mut values = Key::new();
            for value in children(key, "registryValue") {
                let value_name = match value.attribute("name").unwrap_or_default() {
                    raw if raw.trim().is_empty() => ValueName::Default,
                    raw => ValueName::named(runtime(raw)),
                };
                let data = runtime(value.attribute("value").unwrap_or_default());
                let parsed = match value.attribute("valueType").unwrap_or_default() {
                    "REG_BINARY" => decode(&data).ok().map(RegValue::Binary),
                    "REG_DWORD" => u32::from_str_radix(&data.replace("0x", ""), 16)
                        .ok()
                        .map(RegValue::Dword),
                    "REG_QWORD" => u64::from_str_radix(&data.replace("0x", ""), 16)
                        .ok()
                        .map(RegValue::Qword),
                    "REG_NONE" => None,
                    "REG_EXPAND_SZ" => Some(RegValue::ExpandSz(data)),
                    _ => Some(RegValue::Sz(data)),
                };
                if let Some(parsed) = parsed {
                    values.insert(value_name, parsed);
                }
            }
            registry.insert(KeyName::new(name), values);
        }
    }
    Ok((registry, wow64))
}
