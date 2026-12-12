mod library;
mod proton;
mod wine;

use qtbridge::{QApp, include_bytes_qml, qobject};

use library::Library;

use std::env;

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
    let args: Vec<String> = env::args().collect();
    if let Some(index) = args.iter().position(|a| a == "--launch") {
        let Some(id) = args.get(index + 1) else {
            eprintln!("winapps: --launch needs an app id");
            std::process::exit(2);
        };
        std::process::exit(library::launch_headless(id));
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
