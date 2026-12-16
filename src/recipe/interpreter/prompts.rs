use std::path::{Path, PathBuf, absolute};

use anyhow::{Context as _, Result, bail};
use path_clean::PathClean;
use procfs::mounts;
use shellexpand::tilde;
use soft_canonicalize::soft_canonicalize;

use super::Interpreter;
use crate::recipe::Prompt;
use crate::recipe::command::{InputMenu, InsertDisc};
use crate::recipe::finder::fix_path_case;
use crate::recipe::yaml::text;

impl Interpreter<'_> {
    pub(super) fn check_path(
        &mut self,
        path: &Path,
        command: &str,
        is_directory: bool,
    ) -> Result<()> {
        let Some(target) = &self.target else {
            self.host.log(format!(
                "No target path set, cannot validate path for '{command}': {}",
                path.display()
            ));
            return Ok(());
        };
        if [target, &self.cache].iter().any(|t| path_contains(t, path)) {
            return Ok(());
        }
        let resolved = soft_canonicalize(path).unwrap_or_else(|_| path.clean());
        if self.allowed.iter().any(|a| path_contains(a, &resolved)) {
            return Ok(());
        }
        let answer = self.host.ask(Prompt::ExternalPath {
            path: path.to_string_lossy().to_string(),
            dir: target.to_string_lossy().to_string(),
        });
        if answer.as_deref() != Some("allow") {
            bail!(
                "The {command} command was denied access to a path outside the directory: {}",
                path.display()
            );
        }
        let allowed = match is_directory || resolved.is_dir() {
            true => resolved,
            false => resolved.parent().map(Path::to_path_buf).unwrap_or(resolved),
        };
        self.allowed.push(allowed);
        Ok(())
    }

    pub(super) fn input_menu(
        &mut self,
        params: InputMenu,
        description: Option<String>,
    ) -> Result<()> {
        let alias = params
            .id
            .filter(|id| !id.0.is_empty())
            .map(|id| format!("INPUT_{}", id.0));
        let options = params
            .options
            .iter()
            .filter_map(|option| match option.as_object() {
                Some(map) => map.iter().next().map(|(k, v)| (k.clone(), text(v))),
                None => Some((text(option), text(option))),
            })
            .collect();
        let chosen = self
            .host
            .ask(Prompt::Menu {
                description: description.unwrap_or_default(),
                options,
                preselect: self.substitute(&params.preselect.0),
            })
            .filter(|choice| !choice.is_empty())
            .context(
                "A required input option was not selected, so the installation can't continue.",
            )?;
        self.user_inputs.push((alias, chosen));
        Ok(())
    }

    pub(super) fn insert_disc(&mut self, params: InsertDisc) -> Result<()> {
        let requires = params.requires.0;
        let found = |drive: &str| {
            let path = fix_path_case(&Path::new(drive).join(&requires).to_string_lossy());
            Path::new(&path).symlink_metadata().is_ok()
        };
        if let Some(drive) = mounted_discs().into_iter().find(|d| found(d)) {
            self.disc = Some(drive);
            return Ok(());
        }
        let message = params.message.map(|m| m.0).unwrap_or_default();
        loop {
            let drive = self
                .host
                .ask(Prompt::Disc {
                    message: message.clone(),
                    requires: requires.clone(),
                })
                .with_context(|| format!("The required file '{requires}' could not be located."))?;
            let candidates = match drive.is_empty() {
                true => mounted_discs(),
                false => vec![drive],
            };
            if let Some(drive) = candidates.into_iter().find(|d| found(d)) {
                self.disc = Some(drive);
                return Ok(());
            }
            self.host.log(format!(
                "The required file '{requires}' could not be located."
            ));
        }
    }
}

fn path_contains(parent: &Path, child: &Path) -> bool {
    let normalize = |p: &Path| {
        let expanded = PathBuf::from(tilde(&p.to_string_lossy()).into_owned());
        absolute(&expanded).unwrap_or(expanded).clean()
    };
    normalize(child).starts_with(normalize(parent))
}

fn mounted_discs() -> Vec<String> {
    mounts()
        .unwrap_or_default()
        .into_iter()
        .filter(|mount| mount.fs_spec.contains("/dev/sr") || mount.fs_spec.contains("/dev/loop"))
        .map(|mount| mount.fs_file)
        .collect()
}
