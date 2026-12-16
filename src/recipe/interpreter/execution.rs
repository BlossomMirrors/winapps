use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use fs_err::{self as fs, File};
use glob::glob;
use inno::Inno;
use memchr::memmem;
use serde_json::{Map, Value, from_value};
use shlex::split;
use which::which;

use super::Interpreter;
use super::filesystem::make_executable;
use crate::recipe::archive::extract_archive;
use crate::recipe::command::{
    Execute, ExecuteParams, Extract, ExtractOrRun, GogSetup, Task, Transfer, command_name,
};
use crate::recipe::wine::{Task as WineTask, normalize_return_code};
use crate::recipe::yaml::{Flag, Text, text, truthy};
use crate::recipe::{Run, Status};

impl Interpreter<'_> {
    pub(super) fn execute(&mut self, execute: Execute) -> Result<()> {
        let (params, detailed) = match execute {
            Execute::Command(command) => (
                ExecuteParams {
                    command: Some(command),
                    ..Default::default()
                },
                false,
            ),
            Execute::Detailed(params) => (params, true),
        };
        let mut include = params.include_processes.0;
        let mut env = self.base_env();
        if let Some(prefix) = Some(self.prefix()).filter(|p| p.is_dir()) {
            env.insert(
                "WINEPREFIX".to_string(),
                prefix.to_string_lossy().to_string(),
            );
        }
        let mut args = Vec::new();
        if detailed {
            match (&params.file, &params.command) {
                (None, None) => {
                    bail!("One of file or command parameter is mandatory for the execute command")
                }
                (Some(_), Some(_)) => {
                    bail!(
                        "Parameters file and command can't be used at the same time for the execute command"
                    )
                }
                _ => {}
            }
            let words = split(&params.args.0).context("No closing quotation")?;
            args.extend(words.iter().map(|arg| self.substitute(arg)));
            if params.terminal.0 {
                self.host
                    .log("running in a terminal is not supported, running directly".to_string());
            }
            env.extend(self.script_env());
            for (key, value) in &params.env {
                env.insert(key.clone(), self.substitute_value(value));
            }
        }
        let program = match params.command.filter(|command| !command.is_empty()) {
            Some(command) => {
                args = vec!["-c".to_string(), self.file_path(command.trim())];
                include.push("bash".to_string());
                "bash".to_string()
            }
            None => {
                let path = self.file_path(&params.file.map(|f| f.0).unwrap_or_default());
                let executable = match path.contains('/') {
                    true => self.absolute(&path),
                    false => PathBuf::from(&path),
                };
                if executable.exists()
                    && fs::metadata(&executable)?.permissions().mode() & 0o111 == 0
                {
                    self.host
                        .log(format!("Making {} executable", executable.display()));
                    make_executable(&executable)?;
                }
                which(&executable)
                    .with_context(|| format!("Unable to find executable {path}"))?
                    .to_string_lossy()
                    .to_string()
            }
        };
        let cwd = params
            .working_dir
            .map(|dir| self.absolute(&self.substitute(&dir.0)))
            .filter(|dir| dir.is_dir())
            .or_else(|| self.target.clone().filter(|target| target.is_dir()));
        let code = self.host.run(Run {
            program,
            args,
            env,
            cwd,
            include,
            exclude: params.exclude_processes.0,
        })?;
        check_return_code(
            code,
            &params
                .return_code
                .map(|c| c.0)
                .unwrap_or_else(|| "0".to_string()),
        )
    }

    pub(super) fn task(&mut self, task: Task) -> Result<()> {
        let full_name = task.name.0;
        let (runner, name) = match full_name.split_once('.') {
            Some((runner, name)) => (runner.to_string(), name.to_string()),
            None => (self.installer.runner.clone(), full_name.clone()),
        };
        let name = command_name(&name);
        if !runner.starts_with("wine") {
            bail!("Task '{name}' is not defined for runner '{runner}'");
        }
        let program = self.installer.program();
        let mut params = task.params;
        for key in ["prefix", "arch"] {
            if !params.get(key).is_some_and(truthy)
                && let Some(value) = program.get(key).filter(|v| truthy(v))
            {
                params.insert(key.to_string(), value.clone());
            }
        }
        let mut params: Map<String, Value> = params
            .into_iter()
            .map(|(key, value)| {
                let value = match value {
                    Value::Null if name == "set_regedit" => Value::Null,
                    Value::Object(map) => Value::Object(
                        map.iter()
                            .map(|(k, v)| (k.clone(), Value::String(self.substitute_value(v))))
                            .collect(),
                    ),
                    Value::Array(items) => Value::Array(
                        items
                            .iter()
                            .map(|i| Value::String(self.substitute_value(i)))
                            .collect(),
                    ),
                    other => Value::String(self.substitute_value(&other)),
                };
                (key, value)
            })
            .collect();
        let prefix = params
            .shift_remove("prefix")
            .map(|prefix| text(&prefix))
            .unwrap_or_else(|| self.substitute("$DIR"));
        let prefix = self.absolute(&prefix);
        let wow64 = params
            .shift_remove("arch")
            .is_some_and(|arch| text(&arch) == "win32");
        let mut env = self.script_env();
        if let Some(Value::Object(local)) = params.shift_remove("env") {
            env.extend(local.iter().map(|(k, v)| (k.clone(), text(v))));
        }
        if let Some(Value::String(executable)) = params.get_mut("executable")
            && executable.contains('/')
        {
            *executable = self.absolute(executable).to_string_lossy().to_string();
        }
        params.insert("name".to_string(), Value::String(name.clone()));
        let wine_task: WineTask = from_value(Value::Object(params))
            .with_context(|| format!("Invalid parameters for the '{name}' task"))?;
        if let Some(code) = self.wine(wow64).task(&prefix, env, wine_task)? {
            check_return_code(
                code,
                &task
                    .return_code
                    .map(|c| c.0)
                    .unwrap_or_else(|| "0".to_string()),
            )?;
        }
        Ok(())
    }

    fn wineexec(
        &mut self,
        executable: &str,
        args: Option<String>,
        prefix: Option<&str>,
    ) -> Result<()> {
        let mut params = Map::new();
        params.insert(
            "executable".to_string(),
            Value::String(executable.to_string()),
        );
        if let Some(args) = args {
            params.insert("args".to_string(), Value::String(args));
        }
        if let Some(prefix) = prefix {
            params.insert("prefix".to_string(), Value::String(prefix.to_string()));
        }
        self.task(Task {
            name: Text("wineexec".to_string()),
            return_code: None,
            params,
        })
    }

    pub(super) fn extract(&mut self, params: Extract) -> Result<()> {
        let source = params
            .file
            .filter(|file| !file.0.is_empty())
            .or(params.src)
            .context("One of file or src parameter is mandatory for the extract command")?;
        let filespec = self.absolute(&self.file_path(&source.0));
        let filenames: Vec<PathBuf> = match filespec.exists() {
            true => vec![filespec.clone()],
            false => glob(&filespec.to_string_lossy())
                .map(|paths| paths.flatten().collect())
                .unwrap_or_default(),
        };
        if filenames.is_empty() {
            bail!("{} does not exist", filespec.display());
        }
        let destination = match params.dst {
            Some(dst) => {
                let dst = self.absolute(&self.substitute(&dst.0));
                self.check_path(&dst, "extract", true)?;
                dst
            }
            None => self
                .target
                .clone()
                .context("No destination for the extract command")?,
        };
        let format = params.format.map(|f| f.0).filter(|f| !f.is_empty());
        for filename in filenames {
            let name = filename
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            self.host.status(Status::Extracting { name });
            extract_archive(
                &filename,
                &destination,
                params.nomerge.is_none(),
                format.as_deref(),
                params.nested.0,
            )?;
        }
        Ok(())
    }

    pub(super) fn install_or_extract(&mut self, file: &str) -> Result<()> {
        if self.file_path(file).ends_with(".exe") {
            return self.wineexec(file, None, None);
        }
        let destination = format!("$DIR/drive_c/{}", self.installer.program_slug);
        self.extract(Extract {
            file: Some(Text(file.to_string())),
            src: None,
            dst: Some(Text(destination)),
            format: None,
            nomerge: None,
            nested: Flag(false),
        })
    }

    pub(super) fn extract_or_run(&mut self, params: ExtractOrRun) -> Result<()> {
        let destination = params
            .dst
            .as_ref()
            .map(|d| d.0.clone())
            .unwrap_or_else(|| "$CACHE".to_string());
        let destination = self.absolute(&self.substitute(&destination));
        let file_path = self.absolute(&self.file_path(&params.file.0));
        extract_archive(&file_path, &destination, true, None, true)?;
        for entry in fs::read_dir(&destination)?.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name.ends_with(".exe") && path.is_file() && is_installer_exe(&path) {
                self.host
                    .log(format!("Detected installer exe: {name}, running with Wine"));
                return self.wineexec(&path.to_string_lossy(), None, None);
            }
        }
        let merge_destination = params
            .merge_dst
            .or(params.dst)
            .map(|d| d.0)
            .unwrap_or_else(|| "$DIR".to_string());
        let merge_destination = self.substitute(&merge_destination);
        if self.absolute(&merge_destination) == destination {
            return Ok(());
        }
        self.merge(Transfer {
            src: Text(destination.to_string_lossy().to_string()),
            dst: Text(merge_destination),
            optional: Flag(false),
            remove_source: Flag(false),
        })
    }

    pub(super) fn autosetup_gog(&mut self, params: GogSetup, gog: bool) -> Result<()> {
        let (file_id, silent) = match params {
            GogSetup::File(file) => (file.0, false),
            GogSetup::Detailed { file_id, silent } => (file_id.0, silent.0),
        };
        let path = self
            .resolved_file(&file_id)
            .with_context(|| format!("'{file_id}'"))?;
        let mut setup = Inno::open(&path).with_context(|| path.clone())?;
        let names: Vec<String> = setup
            .files()
            .flatten()
            .filter_map(|(entry, _)| entry.file().destination().map(str::to_lowercase))
            .collect();
        let dosbox = names.iter().any(|n| n.contains("dosbox.exe"));
        let scummvm = names.iter().any(|n| n.contains("scummvm.exe"));
        let windows_override = gog && names.iter().any(|n| n.contains("_some_windows.exe"));
        if (dosbox && !windows_override) || scummvm {
            bail!(
                "This program runs in {}, WinApps only installs Windows programs",
                if dosbox { "DOSBox" } else { "ScummVM" }
            );
        }
        let mut args = "/SP- /NOCANCEL".to_string();
        if silent {
            args.push_str(" /SUPPRESSMSGBOXES /VERYSILENT /NOGUI");
        }
        self.gog_config |= gog;
        self.wineexec(&file_id, Some(args), Some("$DIR"))
    }
}

fn check_return_code(code: i32, accepted: &str) -> Result<()> {
    let code = code.to_string();
    if code != "0" && code != normalize_return_code(accepted) {
        bail!("Command exited with code {code}");
    }
    Ok(())
}

fn is_installer_exe(path: &Path) -> bool {
    let mut header = Vec::new();
    File::open(path)
        .and_then(|f| f.take(512 * 1024).read_to_end(&mut header))
        .is_ok()
        && [b"NullsoftInst".as_slice(), b"Inno Setup"]
            .iter()
            .any(|magic| memmem::find(&header, magic).is_some())
}
