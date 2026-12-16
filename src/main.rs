mod download;
mod library;
mod monitor;
mod proton;
mod recipe;
mod wine;

use clap::Parser;
use qtbridge::{QApp, include_bytes_qml, qobject};
use url::Url;

use library::{Library, STARTUP_FILE};

use std::env;
use std::path::{PathBuf, absolute};
use std::process::{Command, exit};

#[derive(Parser)]
#[command(name = "winapps", ignore_errors = true)]
struct Cli {
    #[arg(long, value_name = "ID")]
    launch: Option<String>,
    #[arg(long)]
    monitor: bool,
    #[arg(long, value_name = "PROCESS")]
    include: Vec<String>,
    #[arg(long, value_name = "PROCESS")]
    exclude: Vec<String>,
    #[arg(value_name = "FILE")]
    file: Option<PathBuf>,
    #[arg(last = true)]
    command: Vec<String>,
}

pub struct LicenseText {
    text: String,
}

impl Default for LicenseText {
    fn default() -> Self {
        Self {
            text: include_str!("../LICENSE").to_string(),
        }
    }
}

#[qobject(Singleton)]
impl LicenseText {
    qproperty!("text", Member = text, Constant);
}

fn main() {
    let cli = Cli::parse();
    if cli.monitor {
        let Some((program, args)) = cli.command.split_first() else {
            eprintln!("winapps: --monitor needs a command after --");
            exit(2);
        };
        let mut command = Command::new(program);
        command.args(args);
        exit(monitor::run(command, &cli.include, &cli.exclude, true));
    }
    if let Some(id) = cli.launch {
        exit(library::launch_headless(&id));
    }
    if let Some(file) = cli
        .file
        .and_then(|file| absolute(file).ok())
        .and_then(|file| Url::from_file_path(file).ok())
    {
        let _ = STARTUP_FILE.set(file.to_string());
    }

    // qt.svg is stupid
    let existing_rules = env::var("QT_LOGGING_RULES").unwrap_or_default();
    unsafe {
        env::set_var(
            "QT_LOGGING_RULES",
            format!("{existing_rules};qt.svg.warning=false;qt.qpa.services.warning=false")
                .trim_start_matches(';'),
        );
        if env::var("QT_QUICK_CONTROLS_STYLE").is_err() {
            env::set_var("QT_QUICK_CONTROLS_STYLE", "org.kde.desktop");
        }
        if env::var("QT_QPA_PLATFORMTHEME").is_err() {
            env::set_var("QT_QPA_PLATFORMTHEME", "xdgdesktopportal");
        }
    }

    include_bytes_qml!("qml");

    QApp::new()
        .application_name("winapps")
        .register::<Library>()
        .register::<LicenseText>()
        .load_qml_from_file("qrc:/qml/Main.qml")
        .run();
}
