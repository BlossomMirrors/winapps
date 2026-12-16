mod execution;
mod filesystem;
mod prompts;

use std::env;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context as _, Error, Result, bail};
use dirs::home_dir;
use fs_err as fs;
use serde_json::{Map, Value};
use which::which;

use super::command::{Command, parse};
use super::files::{InstallerFile, Resolved, download_all};
use super::finder::{
    AUTO_WIN32_EXE, find_windows_executable, fix_path_case, gog_config, wow64_path,
};
use super::script::{Installer, unpack_dependencies};
use super::template::Variables;
use super::wine::{Proton, Wine, requested_proton, runner_env};
use super::yaml::{field_text, text};
use super::{Env, Host, Status};
use crate::download::Download;
use crate::proton::{compat_root, download, ge_release, install_runtime};

#[derive(Clone, Default)]
pub(crate) struct InstalledProgram {
    pub(crate) program_slug: String,
    pub(crate) installer_slug: String,
    pub(crate) directory: String,
    pub(crate) program: Map<String, Value>,
    pub(crate) system: Map<String, Value>,
    pub(crate) runner: Map<String, Value>,
}

pub(crate) struct Context {
    pub(crate) target: PathBuf,
    pub(crate) cache_root: PathBuf,
    pub(crate) env: Env,
    pub(crate) overrides: Env,
    pub(crate) resolution: (u32, u32),
    pub(crate) installed: Vec<InstalledProgram>,
}

pub(crate) struct Installed {
    pub(crate) directory: Option<PathBuf>,
    pub(crate) prefix: PathBuf,
    pub(crate) program: Map<String, Value>,
    pub(crate) system: Map<String, Value>,
    pub(crate) runner: Map<String, Value>,
    pub(crate) message: String,
    pub(crate) extends: bool,
}

struct Interpreter<'a> {
    host: &'a dyn Host,
    installer: Installer,
    context: Context,
    target: Option<PathBuf>,
    base: InstalledProgram,
    cache: PathBuf,
    created_target: bool,
    resolved_files: Vec<(String, String)>,
    user_inputs: Vec<(Option<String>, String)>,
    disc: Option<String>,
    allowed: Vec<PathBuf>,
    gog_config: bool,
    proton: Option<PathBuf>,
    win32: bool,
}

pub(crate) fn install(
    host: &dyn Host,
    installer: Installer,
    context: Context,
) -> Result<Installed> {
    let cache = context.cache_root.join(&installer.program_slug);
    let win32 = installer.arch().as_deref() == Some("win32");
    let mut interpreter = Interpreter {
        host,
        installer,
        context,
        target: None,
        base: InstalledProgram::default(),
        cache,
        created_target: false,
        resolved_files: Vec::new(),
        user_inputs: Vec::new(),
        disc: None,
        allowed: Vec::new(),
        gog_config: false,
        proton: None,
        win32,
    };
    let result = interpreter.run();
    match &result {
        Ok(_) => {
            let _ = fs::remove_dir_all(&interpreter.cache);
        }
        Err(_) => {
            interpreter.revert();
            if host.cancelled() {
                let _ = fs::remove_dir_all(&interpreter.cache);
            }
        }
    }
    result
}

impl Interpreter<'_> {
    fn variables(&self) -> Variables {
        let mut vars: Vec<(String, String)> = Vec::new();
        let mut push = |key: &str, value: String| vars.push((key.to_string(), value));
        if let Some(target) = &self.target {
            push("DIR", target.to_string_lossy().to_string());
            push("GAMEDIR", target.to_string_lossy().to_string());
        }
        push("SCRIPTDIR", self.installer.scriptdir.clone());
        push("CACHE", self.cache.to_string_lossy().to_string());
        push(
            "HOME",
            home_dir().unwrap_or_default().to_string_lossy().to_string(),
        );
        if let Some(disc) = &self.disc {
            push("DISC", disc.clone());
        }
        if let Ok(user) = env::var("USER") {
            push("USER", user);
        }
        push(
            "INPUT",
            self.user_inputs
                .last()
                .map(|(_, v)| v.clone())
                .unwrap_or_default(),
        );
        push("VERSION", self.installer.version.clone());
        let (width, height) = self.context.resolution;
        push("RESOLUTION", format!("{width}x{height}"));
        push("RESOLUTION_WIDTH", width.to_string());
        push("RESOLUTION_HEIGHT", height.to_string());
        push("RESOLUTION_WIDTH_HEX", format!("{width:#x}"));
        push("RESOLUTION_HEIGHT_HEX", format!("{height:#x}"));
        if let Ok(umu) = which("umu-run") {
            push("WINEBIN", umu.to_string_lossy().to_string());
        }
        vars.extend(self.installer.variables());
        for (alias, value) in &self.user_inputs {
            if let Some(alias) = alias {
                vars.push((alias.clone(), value.clone()));
            }
        }
        vars.extend(self.resolved_files.iter().cloned());
        Variables(vars)
    }

    fn substitute(&self, template: &str) -> String {
        let dashed = template.replace('-', "_");
        let template = if self.resolved_files.iter().any(|(id, _)| *id == dashed) {
            dashed.as_str()
        } else {
            template
        };
        self.variables().substitute(template)
    }

    fn substitute_value(&self, value: &Value) -> String {
        self.substitute(&text(value))
    }

    fn resolved_file(&self, id: &str) -> Option<String> {
        self.resolved_files
            .iter()
            .rev()
            .find(|(key, _)| key == id)
            .map(|(_, path)| path.clone())
            .filter(|p| !p.is_empty())
    }

    fn file_path(&self, id: &str) -> String {
        self.resolved_file(id)
            .unwrap_or_else(|| self.substitute(id))
    }

    fn absolute(&self, path: &str) -> PathBuf {
        let path = PathBuf::from(path);
        let path = match &self.target {
            Some(target) if path.is_relative() && target.exists() => target.join(path),
            _ => path,
        };
        wow64_path(&path, self.win32)
    }

    fn script_env(&self) -> Env {
        self.installer
            .section("system")
            .get("env")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.clone(), self.substitute_value(v)))
            .collect()
    }

    fn base_env(&self) -> Env {
        let mut env = self.context.env.clone();
        if let Some(proton) = &self.proton {
            env.insert(
                "PROTONPATH".to_string(),
                proton.to_string_lossy().to_string(),
            );
        }
        env
    }

    fn wine(&self, wow64: bool) -> Wine<'_> {
        let mut env = self.base_env();
        env.extend(runner_env(
            &self.substitute_config(self.installer.section("wine")),
        ));
        env.extend(self.context.overrides.clone());
        Wine {
            host: self.host,
            env,
            temp: self.cache.join(".winapps"),
            wow64: wow64 || self.win32,
        }
    }

    fn ensure_running(&self) -> Result<()> {
        if self.host.cancelled() {
            bail!("the installation was cancelled");
        }
        Ok(())
    }

    fn run(&mut self) -> Result<Installed> {
        let errors = self.installer.errors();
        if !errors.is_empty() {
            bail!("Invalid script: \n{}", errors.join("\n"));
        }
        if self.installer.runner != "wine" {
            bail!(
                "WinApps only installs Windows programs, the '{}' runner is not supported",
                self.installer.runner
            );
        }
        self.check_binaries()?;
        self.check_dependency()?;
        if self.installer.creates_dir() {
            self.created_target = self.context.target.symlink_metadata().is_err();
            self.target = Some(self.context.target.clone());
        }
        self.prepare_proton()?;
        self.prepare_files()?;
        self.create_dir()?;
        fs::create_dir_all(&self.cache)?;

        for command in self.installer.commands() {
            self.ensure_running()?;
            let (name, description, parsed) = parse(&command);
            if let Some(text) = &description {
                self.host.status(Status::Script { text: text.clone() });
            }
            self.host.log(format!("installer command: {name}"));
            parsed
                .map_err(Error::from)
                .and_then(|command| self.dispatch(command, description))
                .with_context(|| format!("Error in the '{name}' installer command"))?;
        }
        self.finish()
    }

    fn dispatch(&mut self, command: Command, description: Option<String>) -> Result<()> {
        match command {
            Command::Chmodx(path) => self.chmodx(&path.0),
            Command::Execute(params) => self.execute(params),
            Command::Extract(params) => self.extract(params),
            Command::InputMenu(params) => self.input_menu(params, description),
            Command::InsertDisc(params) => self.insert_disc(params),
            Command::Mkdir(path) => self.mkdir(&path.0),
            Command::Merge(params) => self.merge(params),
            Command::Move(params) => self.move_files(params),
            Command::Rename(params) => self.rename(params),
            Command::SubstituteVars(params) => self.substitute_vars(params),
            Command::Task(task) => self.task(task),
            Command::WriteFile(params) => self.write_file(params),
            Command::WriteJson(params) => self.write_json(params),
            Command::WriteConfig(params) => self.write_config(params),
            Command::InstallOrExtract(file) => self.install_or_extract(&file.0),
            Command::ExtractOrRun(params) => self.extract_or_run(params),
            Command::AutosetupGogGame(params) => self.autosetup_gog(params, true),
            Command::AutosetupZoomPlatform(params) => self.autosetup_gog(params, false),
            Command::GogdlSetup(_) | Command::AutosetupAmazon(_) => {
                bail!("This command downloads from a store account, which WinApps doesn't support")
            }
        }
    }

    fn check_binaries(&self) -> Result<()> {
        let Some(binaries) = field_text(&self.installer.script, "require-binaries") else {
            return Ok(());
        };
        for options in unpack_dependencies(&binaries) {
            if !options.iter().any(|b| which(b).is_ok()) {
                bail!(
                    "This installer requires {} on your system",
                    options.join(" or ")
                );
            }
        }
        Ok(())
    }

    fn check_dependency(&mut self) -> Result<()> {
        let dependencies = match (self.installer.extends(), self.installer.requires()) {
            (Some(extends), _) => vec![vec![extends]],
            (None, Some(requires)) => unpack_dependencies(&requires),
            (None, None) => return Ok(()),
        };
        for (index, options) in dependencies.iter().enumerate() {
            let found = options.iter().find_map(|dependency| {
                self.context
                    .installed
                    .iter()
                    .find(|g| g.installer_slug == *dependency)
                    .or_else(|| {
                        self.context
                            .installed
                            .iter()
                            .find(|g| g.program_slug == *dependency)
                    })
                    .filter(|g| !g.directory.is_empty())
                    .cloned()
            });
            let Some(program) = found else {
                bail!("You need to install {} before", options.join(" or "));
            };
            if index == 0 {
                self.target = Some(PathBuf::from(&program.directory));
                if self.installer.extends().is_none()
                    && let Some(script) = self.installer.script.as_object_mut()
                {
                    script.insert(
                        "requires".to_string(),
                        Value::String(program.installer_slug.clone()),
                    );
                    self.base = program;
                }
            }
        }
        Ok(())
    }

    fn prepare_proton(&mut self) -> Result<()> {
        match requested_proton(&self.substitute_config(self.installer.section("wine"))) {
            Proton::Default => {}
            Proton::Path(path) => self.proton = Some(path),
            Proton::Download(tag) => {
                self.host.status(Status::Downloading { name: tag.clone() });
                let release = ge_release(&tag)?;
                let host = self.host;
                let path = download(
                    &release,
                    &compat_root(),
                    &|status: Status, fraction: f64| {
                        host.status(status);
                        host.progress(fraction);
                    },
                    &|| host.cancelled(),
                )?;
                host.progress(-1.0);
                self.proton = Some(path);
            }
            Proton::Unknown(version) => self.host.log(format!(
                "The Wine version '{version}' has no matching Proton build, using the default one"
            )),
        }
        let host = self.host;
        let installed = install_runtime(
            &self.wine(false).env,
            &|status: Status, fraction: f64| {
                host.status(status);
                host.progress(fraction);
            },
            &|| host.cancelled(),
        );
        match installed {
            Ok(()) => {
                self.context
                    .env
                    .insert("UMU_RUNTIME_UPDATE".to_string(), "0".to_string());
            }
            Err(e) => host.log(format!("could not install the Steam runtime: {e:#}")),
        }
        host.progress(-1.0);
        Ok(())
    }

    fn prepare_files(&mut self) -> Result<()> {
        let mut downloads: Vec<Download> = Vec::new();
        for (id, meta) in self.installer.files() {
            let mut file = InstallerFile::new(id.clone(), &meta)?;
            file.url = self.substitute(&file.url);
            self.ensure_running()?;
            let path = match file.resolve(self.host, &self.cache)? {
                Resolved::Ready(path) => path,
                Resolved::Pending(download) => {
                    let path = download.destination.clone();
                    if !downloads.iter().any(|pending| pending.destination == path) {
                        downloads.push(download);
                    }
                    path
                }
            };
            self.resolved_files
                .push((id, path.to_string_lossy().to_string()));
        }
        download_all(self.host, &downloads)
    }

    fn create_dir(&mut self) -> Result<()> {
        let Some(target) = &self.target else {
            return Ok(());
        };
        if (!self.installer.files().is_empty() || self.installer.uses_dir_variable())
            && target.symlink_metadata().is_err()
            && self.installer.creates_dir()
        {
            fs::create_dir_all(target).context("Unable to create the directory")?;
            self.created_target = true;
        }
        Ok(())
    }

    fn revert(&mut self) {
        let prefix = self.prefix();
        if prefix.join("drive_c").is_dir() && prefix.join("user.reg").exists() {
            let _ = self.wine(false).winekill(&prefix);
        }
        if self.created_target
            && let Some(target) = &self.target
        {
            for _ in 0..20 {
                if fs::remove_dir_all(target).is_ok() || target.symlink_metadata().is_err() {
                    break;
                }
                sleep(Duration::from_millis(500));
            }
        }
    }

    fn prefix(&self) -> PathBuf {
        let raw =
            field_text(self.installer.program(), "prefix").unwrap_or_else(|| "$DIR".to_string());
        self.absolute(&self.substitute(&raw))
    }

    fn substitute_config(&self, config: &Value) -> Map<String, Value> {
        let substitute_all = |map: &Map<String, Value>| {
            map.iter()
                .map(|(k, v)| (k.clone(), Value::String(self.substitute_value(v))))
                .collect()
        };
        let mut out = Map::new();
        for (key, value) in config.as_object().into_iter().flatten() {
            let value = match text(value).to_lowercase().as_str() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                _ => value.clone(),
            };
            let substituted = match value {
                Value::Array(items) if key == "launch_configs" => Value::Array(
                    items
                        .iter()
                        .map(|conf| {
                            Value::Object(conf.as_object().map(substitute_all).unwrap_or_default())
                        })
                        .collect(),
                ),
                Value::Array(items) => Value::Array(
                    items
                        .iter()
                        .map(|i| Value::String(self.substitute_value(i)))
                        .collect(),
                ),
                Value::Object(map) => Value::Object(substitute_all(&map)),
                Value::Bool(flag) => Value::Bool(flag),
                other => Value::String(self.substitute_value(&other)),
            };
            out.insert(key.clone(), substituted);
        }
        out
    }

    fn finish(&mut self) -> Result<Installed> {
        if self.gog_config
            && let Some(target) = &self.target
            && let Some(config) = gog_config(target)
            && let Some(program) = self
                .installer
                .script
                .get_mut("game")
                .and_then(Value::as_object_mut)
        {
            program.extend(config);
        }
        let section = |key: &str, base: &Map<String, Value>| match self.installer.script.get(key) {
            Some(config) => self.substitute_config(config),
            None => base.clone(),
        };
        let system = section("system", &self.base.system);
        let runner = section("wine", &self.base.runner);
        let mut program = self
            .installer
            .program()
            .as_object()
            .cloned()
            .unwrap_or_default();
        if let Some(exe) = self.installer.script.get("exe")
            && !program.contains_key("exe")
        {
            program.insert("exe".to_string(), exe.clone());
        }
        let mut program = self.substitute_config(&Value::Object(program));
        for (key, value) in &self.base.program {
            program.entry(key.clone()).or_insert_with(|| value.clone());
        }
        if program
            .get("exe")
            .map(text)
            .is_some_and(|exe| exe.contains(AUTO_WIN32_EXE))
            && let Some(target) = &self.target
        {
            program.insert(
                "exe".to_string(),
                Value::String(find_windows_executable(target)),
            );
        }
        for key in ["exe", "working_dir"] {
            if let Some(Value::String(entry)) = program.get_mut(key) {
                *entry = wow64_path(Path::new(&fix_path_case(entry)), self.win32)
                    .to_string_lossy()
                    .to_string();
            }
        }
        let exe = program.get("exe").map(text).unwrap_or_default();
        let exe_path = match &self.target {
            Some(target) if !exe.is_empty() && Path::new(&exe).is_relative() => target.join(&exe),
            _ => PathBuf::from(&exe),
        };
        let message = if !exe.is_empty() && !exe_path.is_file() {
            format!(
                "The executable at path {} can't be found, please check the destination folder.\nSome parts of the installation process may have not completed successfully.",
                exe_path.display()
            )
        } else {
            field_text(&self.installer.script, "install_complete_text")
                .unwrap_or_else(|| "Installation completed!".to_string())
        };
        let prefix = match program.get("prefix").map(text) {
            Some(prefix) if !prefix.is_empty() => self.absolute(&prefix),
            _ => self.prefix(),
        };
        Ok(Installed {
            directory: self.target.clone(),
            prefix,
            program,
            system,
            runner,
            message,
            extends: self.installer.extends().is_some(),
        })
    }
}
