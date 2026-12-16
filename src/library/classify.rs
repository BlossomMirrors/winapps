use inno::Inno;
use msi::{Select, Value, open};
use nsis::NsisInstaller;
use nsis::addressmap::PeOverlay;
use nsis::header::scan_for_first_header;
use pelite::{FileMap, PeFile};
use std::path::Path;

pub(crate) fn is_msi(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("msi"))
}

pub(crate) fn mentions_setup(text: &str) -> bool {
    ["setup", "install", "_inst", "updater"]
        .iter()
        .any(|needle| text.contains(needle))
}

fn is_nsis_installer(bytes: &[u8]) -> bool {
    PeOverlay::from_bytes(bytes)
        .and_then(|pe| scan_for_first_header(pe.overlay()))
        .is_ok_and(|(_, header)| !header.is_uninstaller())
}

fn setup_info(path: &Path, bytes: &[u8]) -> (Option<String>, Option<String>) {
    let (name, comments) = match Inno::open(path) {
        Ok(setup) => (
            setup.header().app_name().map(str::to_string),
            setup.header().app_comments().map(str::to_string),
        ),
        Err(_) => (nsis_app_name(bytes), None),
    };
    let clean = |text: Option<String>| {
        text.map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty() && !text.contains('$'))
    };
    (clean(name), clean(comments))
}

fn nsis_app_name(bytes: &[u8]) -> Option<String> {
    let setup = NsisInstaller::from_bytes(bytes).ok()?;
    let tables: Vec<_> = setup.lang_tables().filter_map(Result::ok).collect();
    let table = tables
        .iter()
        .find(|table| table.lang_id() == 1033)
        .or(tables.first())?;
    Some(setup.lang_string(table, 2).ok()?.to_string())
}

fn version_strings(bytes: &[u8]) -> Vec<(String, String)> {
    let mut strings: Vec<(String, String)> = Vec::new();
    let Some(info) = PeFile::from_bytes(bytes)
        .ok()
        .and_then(|pe| pe.resources().ok()?.version_info().ok())
    else {
        return strings;
    };
    for lang in info.translation() {
        info.strings(*lang, |key, value| {
            let value = value.trim();
            if !value.is_empty() && !strings.iter().any(|(known, _)| known == key) {
                strings.push((key.to_string(), value.to_string()));
            }
        });
    }
    strings
}

pub(crate) fn looks_like_installer(path: &Path) -> bool {
    if is_msi(path) || Inno::open(path).is_ok() {
        return true;
    }

    if let Ok(map) = FileMap::open(path) {
        if is_nsis_installer(map.as_ref()) {
            return true;
        }
        if let Ok(pe) = PeFile::from_bytes(map.as_ref())
            && let Some(manifest) = pe.resources().ok().and_then(|r| r.manifest().ok())
            && manifest.contains("requireAdministrator")
        {
            return true;
        }
        if version_strings(map.as_ref()).iter().any(|(key, value)| {
            matches!(
                key.as_str(),
                "FileDescription" | "OriginalFilename" | "InternalName" | "ProductName"
            ) && mentions_setup(&value.to_lowercase())
        }) {
            return true;
        }
    }

    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    mentions_setup(&name)
}

pub(crate) fn describe(path: &Path) -> (Option<String>, Option<String>) {
    if is_msi(path) {
        let name = msi_property(path, "ProductName");
        let description = msi_property(path, "ARPCOMMENTS")
            .filter(|text| distinct(text, name.as_deref().unwrap_or_default()));
        return (name, description);
    }
    let Ok(map) = FileMap::open(path) else {
        return (None, None);
    };
    let (setup_name, setup_comments) = setup_info(path, map.as_ref());
    let strings = version_strings(map.as_ref());
    let text = |wanted: &str| {
        strings
            .iter()
            .find(|(key, _)| key == wanted)
            .map(|(_, value)| value.clone())
    };
    let (file_description, product) = (text("FileDescription"), text("ProductName"));

    let name = setup_name.or_else(|| file_description.clone().or(product));
    let label = name.clone().unwrap_or_default();
    let description = setup_comments
        .into_iter()
        .chain(
            [text("Comments"), file_description]
                .into_iter()
                .flatten()
                .filter(|text| !mentions_setup(&text.to_lowercase())),
        )
        .find(|text| distinct(text, &label));
    (name, description)
}

pub(crate) fn description_for(path: &Path, name: &str) -> Option<String> {
    let (own_name, description) = describe(path);
    let own_name = own_name.filter(|own| !own.to_lowercase().contains(&name.to_lowercase()));
    description
        .into_iter()
        .chain(own_name)
        .find(|text| distinct(text, name))
}

pub(crate) fn distinct(text: &str, name: &str) -> bool {
    !text.trim().is_empty() && !name.to_lowercase().contains(&text.trim().to_lowercase())
}

fn msi_property(path: &Path, wanted: &str) -> Option<String> {
    let mut package = open(path).ok()?;
    if !package.has_table("Property") {
        return None;
    }
    let rows = package.select_rows(Select::table("Property")).ok()?;
    for row in rows {
        let (Value::Str(key), Value::Str(value)) = (&row[0], &row[1]) else {
            continue;
        };
        if key == wanted && !value.trim().is_empty() {
            return Some(value.trim().to_string());
        }
    }
    None
}
