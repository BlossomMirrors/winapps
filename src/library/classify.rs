use std::path::PathBuf;

pub(crate) fn is_msi(path: &PathBuf) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("msi"))
}

pub(crate) fn mentions_setup(text: &str) -> bool {
    ["setup", "install", "_inst", "updater"]
        .iter()
        .any(|needle| text.contains(needle))
}

fn is_nsis_installer(bytes: &[u8]) -> bool {
    nsis::addressmap::PeOverlay::from_bytes(bytes)
        .and_then(|pe| nsis::header::scan_for_first_header(pe.overlay()))
        .is_ok_and(|(_, header)| !header.is_uninstaller())
}

fn setup_app_name(path: &PathBuf, bytes: &[u8]) -> Option<String> {
    let name = match inno::Inno::open(path) {
        Ok(setup) => setup.header().app_name()?.to_string(),
        Err(_) => {
            let setup = nsis::NsisInstaller::from_bytes(bytes).ok()?;
            let tables: Vec<_> = setup.lang_tables().filter_map(Result::ok).collect();
            let table = tables
                .iter()
                .find(|table| table.lang_id() == 1033)
                .or(tables.first())?;
            setup.lang_string(table, 2).ok()?.to_string()
        }
    };
    let name = name.trim();
    (!name.is_empty() && !name.contains('$')).then(|| name.to_string())
}

pub(crate) fn looks_like_installer(path: &PathBuf) -> bool {
    if is_msi(path) || inno::Inno::open(path).is_ok() {
        return true;
    }

    if let Ok(map) = pelite::FileMap::open(path) {
        if is_nsis_installer(map.as_ref()) {
            return true;
        }
        if let Ok(pe) = pelite::PeFile::from_bytes(map.as_ref()) {
            if let Ok(resources) = pe.resources() {
                if let Ok(manifest) = resources.manifest() {
                    if manifest.contains("requireAdministrator") {
                        return true;
                    }
                }
                if let Ok(info) = resources.version_info() {
                    let mut hit = false;
                    for lang in info.translation() {
                        info.strings(*lang, |key, value| {
                            if matches!(
                                key,
                                "FileDescription"
                                    | "OriginalFilename"
                                    | "InternalName"
                                    | "ProductName"
                            ) && mentions_setup(&value.to_lowercase())
                            {
                                hit = true;
                            }
                        });
                    }
                    if hit {
                        return true;
                    }
                }
            }
        }
    }

    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    mentions_setup(&name)
}

pub(crate) fn describe(path: &PathBuf) -> Option<String> {
    if is_msi(path) {
        return msi_property(path, "ProductName");
    }
    let map = pelite::FileMap::open(path).ok()?;
    if let Some(name) = setup_app_name(path, map.as_ref()) {
        return Some(name);
    }
    let pe = pelite::PeFile::from_bytes(map.as_ref()).ok()?;
    let info = pe.resources().ok()?.version_info().ok()?;

    let mut description = None;
    let mut product = None;
    for lang in info.translation() {
        info.strings(*lang, |key, value| {
            let value = value.trim().to_string();
            if value.is_empty() {
                return;
            }
            match key {
                "FileDescription" if description.is_none() => description = Some(value),
                "ProductName" if product.is_none() => product = Some(value),
                _ => {}
            }
        });
    }
    description.or(product)
}

fn msi_property(path: &PathBuf, wanted: &str) -> Option<String> {
    let mut package = msi::open(path).ok()?;
    if !package.has_table("Property") {
        return None;
    }
    let rows = package.select_rows(msi::Select::table("Property")).ok()?;
    for row in rows {
        let (msi::Value::Str(key), msi::Value::Str(value)) = (&row[0], &row[1]) else {
            continue;
        };
        if key == wanted && !value.trim().is_empty() {
            return Some(value.trim().to_string());
        }
    }
    None
}
