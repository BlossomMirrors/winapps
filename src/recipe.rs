mod archive;
mod command;
mod files;
mod finder;
mod interpreter;
pub(crate) mod launch;
mod script;
mod template;
pub(crate) mod wine;
mod yaml;

use std::path::PathBuf;

use anyhow::Result;
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::to_string;

pub(crate) use interpreter::{Context, Installed, InstalledProgram, install};
pub(crate) use script::{Installer, looks_like_script, read_installers};

pub(crate) type Env = IndexMap<String, String>;

pub(crate) enum Prompt {
    File {
        title: String,
        id: String,
        url: String,
    },
    Menu {
        description: String,
        options: Vec<(String, String)>,
        preselect: String,
    },
    Disc {
        message: String,
        requires: String,
    },
    ExternalPath {
        path: String,
        dir: String,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Status {
    Checking { name: String },
    Installing { name: String },
    Winetricks { name: String },
    Downloading { name: String },
    DownloadingPercent { percent: u64 },
    FetchingChecksum,
    Verifying,
    UnpackingPercent { percent: u64 },
    Ready { name: String },
    CreatingPrefix,
    Extracting { name: String },
    Script { text: String },
}

impl From<Status> for String {
    fn from(status: Status) -> Self {
        to_string(&status).unwrap_or_default()
    }
}

#[derive(Default)]
pub(crate) struct Run {
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
    pub(crate) env: Env,
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) include: Vec<String>,
    pub(crate) exclude: Vec<String>,
}

pub(crate) trait Host: Send + Sync {
    fn status(&self, status: Status);
    fn log(&self, line: String);
    fn progress(&self, fraction: f64);
    fn ask(&self, prompt: Prompt) -> Option<String>;
    fn cancelled(&self) -> bool;
    fn run(&self, run: Run) -> Result<i32>;
}
