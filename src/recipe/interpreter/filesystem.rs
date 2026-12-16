use std::fs::Permissions;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use fs_err::{self as fs, OpenOptions};
use ini::{EscapePolicy, Ini, LineSeparator, ParseOption, WriteOption};
use serde_json::{Map, Value, from_str, to_string_pretty};

use super::Interpreter;
use crate::recipe::archive::{copy_file, merge_folders, move_path};
use crate::recipe::command::{SubstituteVars, Transfer, WriteConfig, WriteFile, WriteJson};

impl Interpreter<'_> {
    pub(super) fn chmodx(&mut self, path: &str) -> Result<()> {
        let filename = self.absolute(&self.substitute(path));
        self.check_path(&filename, "chmodx", false)?;
        if filename.symlink_metadata().is_err() {
            bail!(
                "Invalid file '{}'. Can't make it executable",
                filename.display()
            );
        }
        make_executable(&filename)
    }

    pub(super) fn mkdir(&mut self, path: &str) -> Result<()> {
        let directory = self.absolute(&self.substitute(path));
        self.check_path(&directory, "mkdir", true)?;
        let _ = fs::create_dir_all(&directory);
        Ok(())
    }

    fn transfer_paths(
        &mut self,
        params: &Transfer,
        command: &str,
        dst_is_directory: bool,
    ) -> Result<(PathBuf, PathBuf)> {
        let source = self.file_path(&params.src.0);
        if source.is_empty() {
            bail!("Wrong value for 'src' param");
        }
        let destination = self.substitute(&params.dst.0);
        if destination.is_empty() {
            bail!("Wrong value for 'dst' param");
        }
        let source = self.absolute(source.trim_end_matches('/'));
        let destination = self.absolute(destination.trim_end_matches('/'));
        self.check_path(&destination, command, dst_is_directory)?;
        Ok((source, destination))
    }

    pub(super) fn merge(&mut self, params: Transfer) -> Result<()> {
        let (source, destination) = self.transfer_paths(&params, "merge", true)?;
        if !source.exists() {
            if params.optional.0 {
                self.host
                    .log(format!("Optional path {} not present", source.display()));
                return Ok(());
            }
            bail!("Source does not exist: {}", source.display());
        }
        fs::create_dir_all(&destination)?;
        if source.is_file() {
            if source.parent() != Some(destination.as_path()) {
                copy_file(&source, &destination)?;
            }
            if let Some(entry) = self
                .resolved_files
                .iter_mut()
                .find(|(id, _)| *id == params.src.0)
            {
                entry.1 = destination
                    .join(source.file_name().unwrap_or_default())
                    .to_string_lossy()
                    .to_string();
            }
            return Ok(());
        }
        merge_folders(&source, &destination)?;
        if params.remove_source.0 && source.is_dir() {
            fs::remove_dir_all(&source)?;
        }
        Ok(())
    }

    pub(super) fn move_files(&mut self, params: Transfer) -> Result<()> {
        let (source, destination) = self.transfer_paths(&params, "move", false)?;
        if !source.exists() {
            if params.optional.0 {
                self.host
                    .log(format!("Optional path {} not present", source.display()));
                return Ok(());
            }
            bail!("Invalid source for 'move' operation: {}", source.display());
        }
        if source.is_file() {
            if source.parent() == Some(destination.as_path()) {
                self.host
                    .log("Source file is the same as destination, skipping".to_string());
                return Ok(());
            }
            if destination
                .join(source.file_name().unwrap_or_default())
                .exists()
            {
                self.host
                    .log("Destination file exists, skipping".to_string());
                return Ok(());
            }
        }
        move_path(&source, &destination).with_context(|| {
            format!(
                "Can't move {} \nto destination {}",
                source.display(),
                destination.display()
            )
        })
    }

    pub(super) fn rename(&mut self, params: Transfer) -> Result<()> {
        let (source, destination) = self.transfer_paths(&params, "rename", false)?;
        if !source.exists() {
            bail!(
                "Rename error, source path does not exist: {}",
                source.display()
            );
        }
        if destination.is_dir() {
            let _ = fs::remove_dir(&destination);
        }
        if destination.exists() {
            bail!(
                "Rename error, destination already exists: {}",
                destination.display()
            );
        }
        fs::create_dir_all(destination.parent().unwrap_or(Path::new("/")))?;
        move_path(&source, &destination)
    }

    pub(super) fn substitute_vars(&mut self, params: SubstituteVars) -> Result<()> {
        let filename = self.absolute(&self.substitute(&params.file.0));
        self.check_path(&filename, "substitute_vars", false)?;
        let content = fs::read_to_string(&filename)?;
        let replaced: String = content
            .split_inclusive('\n')
            .map(|line| self.substitute(line))
            .collect();
        let mut temp = filename.clone().into_os_string();
        temp.push(".tmp");
        fs::write(&temp, replaced)?;
        fs::rename(&temp, &filename)?;
        Ok(())
    }

    fn writable(&mut self, file: &str, command: &str) -> Result<PathBuf> {
        let path = self.absolute(&self.file_path(file));
        self.check_path(&path, command, false)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        Ok(path)
    }

    pub(super) fn write_file(&mut self, params: WriteFile) -> Result<()> {
        let path = self.writable(&params.file.0, "write_file")?;
        let mode = params
            .mode
            .map(|mode| mode.0)
            .unwrap_or_else(|| "w".to_string());
        if !mode.starts_with('a') && !mode.starts_with('w') {
            bail!("Wrong value for write_file mode: '{mode}'");
        }
        let content = self.substitute(&params.content.0);
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .append(mode.starts_with('a'))
            .truncate(mode.starts_with('w'))
            .open(&path)?;
        file.write_all(content.as_bytes())?;
        Ok(())
    }

    pub(super) fn write_json(&mut self, params: WriteJson) -> Result<()> {
        let path = self.writable(&params.file.0, "write_json")?;
        let existing = match params.merge.is_none_or(|merge| merge.0) {
            true => fs::read_to_string(&path).ok().and_then(|content| {
                from_str(&content)
                    .inspect_err(|_| {
                        self.host
                            .log(format!("Failed to parse JSON from file {}", path.display()))
                    })
                    .ok()
            }),
            false => None,
        };
        let merged = selective_merge(existing.unwrap_or(Value::Object(Map::new())), params.data);
        fs::write(&path, to_string_pretty(&merged)?)?;
        Ok(())
    }

    pub(super) fn write_config(&mut self, params: WriteConfig) -> Result<()> {
        let data = match params.data.filter(|data| !data.is_empty()) {
            Some(data) => data,
            None => {
                let missing = |name: &str| {
                    format!("The {name} parameter is mandatory for the write_config command")
                };
                let section = params.section.with_context(|| missing("section"))?;
                let key = params.key.with_context(|| missing("key"))?;
                let value = params.value.with_context(|| missing("value"))?;
                let mut keys = Map::new();
                keys.insert(key.0, value);
                let mut sections = Map::new();
                sections.insert(section.0, Value::Object(keys));
                sections
            }
        };
        let path = self.writable(&params.file.0, "write_config")?;
        let parse = ParseOption {
            enabled_quote: false,
            enabled_escape: false,
            ..Default::default()
        };
        let mut config = if params.merge.is_none_or(|merge| merge.0) && path.is_file() {
            Ini::load_from_file_opt(&path, parse).with_context(|| path.display().to_string())?
        } else {
            Ini::new()
        };
        for (section, keys) in &data {
            if section == "DEFAULT" {
                bail!("Invalid section name: 'DEFAULT'");
            }
            for (key, value) in keys.as_object().into_iter().flatten() {
                let value = self.substitute_value(value);
                config
                    .with_section(Some(section.as_str()))
                    .set(key.as_str(), value);
            }
        }
        config.delete(Some("DEFAULT"));
        let write = WriteOption {
            escape_policy: EscapePolicy::Nothing,
            line_separator: LineSeparator::CR,
            kv_separator: "=",
        };
        config
            .write_to_file_opt(&path, write)
            .with_context(|| path.display().to_string())
    }
}

pub(super) fn make_executable(path: &Path) -> Result<()> {
    let mode = fs::metadata(path)?.permissions().mode();
    fs::set_permissions(path, Permissions::from_mode(mode | 0o100))?;
    Ok(())
}

fn selective_merge(base: Value, delta: Value) -> Value {
    match (base, delta) {
        (Value::Object(mut base), Value::Object(delta)) => {
            for (key, value) in delta {
                match base.get_mut(&key) {
                    Some(existing) => *existing = selective_merge(existing.take(), value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
            Value::Object(base)
        }
        (_, delta) => delta,
    }
}
