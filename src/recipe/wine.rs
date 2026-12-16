mod env;
mod registry;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Result, bail};
use fs_err as fs;
use serde::Deserialize;
use serde_json::{Map, Value};
use tempfile::Builder;

use super::launch::split_arguments;
use super::yaml::{Flag, Text, Words};
use super::{Env, Host, Run, Status};

pub(crate) use env::{Proton, overrides_env, requested_proton, runner_env};
pub(crate) use registry::{apply_registry, create_user_symlinks};

const REGEDIT_32: &str = r"C:\windows\syswow64\regedit.exe";

pub(crate) struct Wine<'a> {
    pub(crate) host: &'a dyn Host,
    pub(crate) env: Env,
    pub(crate) temp: PathBuf,
    pub(crate) wow64: bool,
}

#[derive(Default)]
pub(crate) struct Exec {
    pub(crate) executable: String,
    pub(crate) args: String,
    pub(crate) working_dir: Option<PathBuf>,
    pub(crate) env: Env,
    pub(crate) overrides: Option<Map<String, Value>>,
    pub(crate) verb: Option<&'static str>,
    pub(crate) include: Vec<String>,
    pub(crate) exclude: Vec<String>,
}

#[derive(Deserialize)]
#[serde(tag = "name", rename_all = "snake_case")]
pub(crate) enum Task {
    CreatePrefix {
        #[serde(default)]
        overrides: Map<String, Value>,
        install_gecko: Option<Flag>,
        install_mono: Option<Flag>,
    },
    Wineexec {
        executable: Text,
        #[serde(default)]
        args: Text,
        working_dir: Option<Text>,
        overrides: Option<Map<String, Value>>,
        #[serde(default)]
        include_processes: Words,
        #[serde(default)]
        exclude_processes: Words,
    },
    Winetricks {
        app: Option<Text>,
    },
    Winecfg {},
    Winekill {},
    EjectDisc {},
    SetRegedit {
        path: Text,
        key: Text,
        value: Option<Text>,
        #[serde(rename = "type")]
        kind: Option<Text>,
    },
    SetRegeditFile {
        filename: Text,
        #[serde(default)]
        use_32_bit_regedit: Flag,
    },
    DeleteRegistryKey {
        key: Text,
    },
    InstallCabComponent {
        cabfile: Text,
        component: Text,
    },
}

pub(crate) fn is_prefix_directory(prefix: &Path) -> bool {
    prefix.is_dir() && prefix.join("system.reg").is_file()
}

pub(crate) fn real_executable(
    executable: &str,
    working_dir: Option<PathBuf>,
) -> (String, Vec<String>, Option<PathBuf>) {
    let path = Path::new(executable);
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "msi" => (
            "msiexec".to_string(),
            vec!["/i".to_string(), executable.to_string()],
            working_dir,
        ),
        "bat" => {
            let directory = path.parent().map(Path::to_path_buf);
            let working_dir = match working_dir {
                None => directory,
                Some(dir) if Some(&dir) == directory.as_ref() => directory,
                other => other,
            };
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            ("cmd".to_string(), vec!["/C".to_string(), name], working_dir)
        }
        "lnk" => (
            "start".to_string(),
            vec!["/unix".to_string(), executable.to_string()],
            working_dir,
        ),
        _ => (executable.to_string(), Vec::new(), working_dir),
    }
}

pub(crate) fn normalize_return_code(code: &str) -> String {
    match code.trim().parse::<i64>() {
        Ok(number) if number != 0 && number % 256 == 0 => (number / 256).to_string(),
        Ok(number) => number.to_string(),
        Err(_) => code.to_string(),
    }
}

fn option<'a>(runner: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    runner.get(key).filter(|v| !v.is_null())
}

fn words<const N: usize>(words: [&str; N]) -> Vec<String> {
    words.iter().map(|word| word.to_string()).collect()
}

fn with_verb(mut env: Env, verb: &str) -> Env {
    env.insert("PROTON_VERB".to_string(), verb.to_string());
    env
}

impl Wine<'_> {
    fn umu(&self, prefix: &Path, run: Run) -> Result<i32> {
        let mut env = self.env.clone();
        env.insert(
            "WINEPREFIX".to_string(),
            prefix.to_string_lossy().to_string(),
        );
        env.extend(run.env);
        self.host.run(Run {
            program: "umu-run".to_string(),
            env,
            ..run
        })
    }

    fn regedit(&self, use_32_bit: bool) -> String {
        match use_32_bit || self.wow64 {
            true => REGEDIT_32.to_string(),
            false => "regedit".to_string(),
        }
    }

    pub(crate) fn create_prefix(
        &self,
        prefix: &Path,
        overrides: &Map<String, Value>,
        skip: [(bool, &str); 2],
        env: Env,
    ) -> Result<()> {
        let prefix = match fs::read_link(prefix) {
            Ok(target) if target.is_relative() => {
                prefix.parent().unwrap_or(Path::new("/")).join(target)
            }
            _ => prefix.to_path_buf(),
        };
        let parent = prefix.parent().unwrap_or(Path::new("/"));
        if !parent.is_dir() {
            bail!(
                "The parent directory of the Wine prefix doesn't exist: {}",
                parent.display()
            );
        }
        if self.wow64 {
            self.host.log(
                "Proton prefixes are always 64-bit, 32-bit programs run through WoW64".to_string(),
            );
        }
        self.host.status(Status::CreatingPrefix);
        let mut env = with_verb(env, "run");
        env.insert("WINEDLLOVERRIDES".to_string(), overrides_env(overrides));
        for (skipped, variable) in skip {
            if skipped {
                env.insert(variable.to_string(), "1".to_string());
            }
        }
        self.umu(
            &prefix,
            Run {
                args: words(["wineboot", "-u"]),
                env,
                ..Default::default()
            },
        )?;
        for _ in 0..1000 {
            if ["user.reg", "userdef.reg", "system.reg"]
                .iter()
                .all(|f| prefix.join(f).is_file())
            {
                break;
            }
            if self.host.cancelled() {
                bail!("the installation was cancelled");
            }
            sleep(Duration::from_millis(500));
        }
        if !prefix.join("user.reg").is_file() {
            bail!(
                "No user.reg found after prefix creation. Prefix might not be valid: {}",
                prefix.display()
            );
        }
        create_user_symlinks(&prefix);
        self.regedit_text(
            &prefix,
            "Windows Registry Editor Version 5.00\n\n[HKEY_CURRENT_USER\\Software\\Wine\\DllOverrides]\n\"winemenubuilder\"=\"\"\n",
            false,
            Env::new(),
        )
    }

    pub(crate) fn wineexec(&self, prefix: &Path, exec: Exec) -> Result<i32> {
        let working_dir = exec.working_dir.or_else(|| {
            let path = Path::new(&exec.executable);
            path.is_file()
                .then(|| path.parent().map(Path::to_path_buf))
                .flatten()
        });
        let (program, real_args, working_dir) = real_executable(&exec.executable, working_dir);
        let args = match real_args.as_slice() {
            [first, second] => format!("{first} \"{second}\" {}", exec.args),
            _ => exec.args,
        };
        if !is_prefix_directory(prefix) {
            self.create_prefix(prefix, &Map::new(), [(false, ""); 2], exec.env.clone())?;
        }
        create_user_symlinks(prefix);
        let mut env = exec.env;
        if let Some(overrides) = &exec.overrides {
            env.insert("WINEDLLOVERRIDES".to_string(), overrides_env(overrides));
        }
        if let Some(verb) = exec.verb {
            env.insert("PROTON_VERB".to_string(), verb.to_string());
        }
        let mut argv = vec![program];
        argv.extend(split_arguments(&args));
        self.umu(
            prefix,
            Run {
                args: argv,
                env,
                cwd: working_dir,
                include: exec.include,
                exclude: exec.exclude,
                ..Default::default()
            },
        )
    }

    pub(crate) fn winekill(&self, prefix: &Path) -> Result<i32> {
        self.umu(
            prefix,
            Run {
                args: words(["wineboot", "-k"]),
                env: with_verb(Env::new(), "runinprefix"),
                ..Default::default()
            },
        )
    }

    fn regedit_text(&self, prefix: &Path, content: &str, use_32_bit: bool, env: Env) -> Result<()> {
        fs::create_dir_all(&self.temp)?;
        let mut file = Builder::new()
            .prefix("winekeys-")
            .suffix(".reg")
            .tempfile_in(&self.temp)?;
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(content.encode_utf16().flat_map(u16::to_le_bytes));
        file.write_all(&bytes)?;
        self.regedit_file(prefix, file.path(), use_32_bit, env)
    }

    fn regedit_file(&self, prefix: &Path, file: &Path, use_32_bit: bool, env: Env) -> Result<()> {
        self.wineexec(
            prefix,
            Exec {
                executable: self.regedit(use_32_bit),
                args: format!("/S '{}'", file.display()),
                env,
                verb: Some("run"),
                ..Default::default()
            },
        )?;
        Ok(())
    }

    pub(crate) fn task(&self, prefix: &Path, env: Env, task: Task) -> Result<Option<i32>> {
        let filled = |value: Option<Text>| value.map(|text| text.0).filter(|text| !text.is_empty());
        match task {
            Task::CreatePrefix {
                overrides,
                install_gecko,
                install_mono,
            } => {
                let skipped = |value: Option<Flag>| value.is_some_and(|v| !v.0);
                let skip = [
                    (skipped(install_gecko), "WINE_SKIP_GECKO_INSTALLATION"),
                    (skipped(install_mono), "WINE_SKIP_MONO_INSTALLATION"),
                ];
                self.create_prefix(prefix, &overrides, skip, env)
                    .map(|_| None)
            }
            Task::Wineexec {
                executable,
                args,
                working_dir,
                overrides,
                include_processes,
                exclude_processes,
            } => self
                .wineexec(
                    prefix,
                    Exec {
                        executable: executable.0,
                        args: args.0,
                        working_dir: filled(working_dir).map(PathBuf::from),
                        env,
                        overrides,
                        include: include_processes.0,
                        exclude: exclude_processes.0,
                        ..Default::default()
                    },
                )
                .map(Some),
            Task::Winetricks { app } => self
                .wineexec(
                    prefix,
                    Exec {
                        executable: "winetricks".to_string(),
                        args: filled(app).unwrap_or_else(|| "--gui".to_string()),
                        env,
                        verb: Some("waitforexitandrun"),
                        ..Default::default()
                    },
                )
                .map(Some),
            Task::Winecfg {} => self
                .wineexec(
                    prefix,
                    Exec {
                        executable: "winecfg.exe".to_string(),
                        env,
                        verb: Some("waitforexitandrun"),
                        ..Default::default()
                    },
                )
                .map(Some),
            Task::Winekill {} => self.winekill(prefix).map(|_| None),
            Task::EjectDisc {} => self
                .umu(
                    prefix,
                    Run {
                        args: words(["eject", "-a"]),
                        env: with_verb(env, "run"),
                        ..Default::default()
                    },
                )
                .map(|_| None),
            Task::SetRegedit {
                path,
                key,
                value,
                kind,
            } => {
                let kind = filled(kind).unwrap_or_else(|| "REG_SZ".to_string());
                let formatted = match value.map(|v| v.0) {
                    None => "-".to_string(),
                    Some(value) => match kind.as_str() {
                        "REG_SZ" => format!("\"{value}\""),
                        "REG_DWORD" => format!("dword:{value}"),
                        "REG_BINARY" => format!("hex:{}", value.replace(' ', ",")),
                        "REG_EXPAND_SZ" => format!("hex(2):{value}"),
                        "REG_MULTI_SZ" => format!("hex(7):{value}"),
                        other => bail!("'{other}'"),
                    },
                };
                let content = format!(
                    "Windows Registry Editor Version 5.00\n\n[{}]\n\"{}\"={formatted}\n",
                    path.0, key.0
                );
                self.regedit_text(prefix, &content, false, env)
                    .map(|_| None)
            }
            Task::SetRegeditFile {
                filename,
                use_32_bit_regedit,
            } => self
                .regedit_file(prefix, Path::new(&filename.0), use_32_bit_regedit.0, env)
                .map(|_| None),
            Task::DeleteRegistryKey { key } => self
                .wineexec(
                    prefix,
                    Exec {
                        executable: self.regedit(false),
                        args: format!("/S /D \"{}\"", key.0),
                        env,
                        verb: Some("run"),
                        ..Default::default()
                    },
                )
                .map(|_| None),
            Task::InstallCabComponent { cabfile, component } => self
                .install_cab_component(prefix, Path::new(&cabfile.0), &component.0, env)
                .map(|_| None),
        }
    }
}
