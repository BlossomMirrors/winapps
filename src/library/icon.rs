use pelite::resources::Name;
use std::io::Read;
use std::path::PathBuf;

use super::classify::is_msi;
use super::prefix::ShortcutInfo;

pub(crate) fn ico_to_png(bytes: &[u8], dest: &PathBuf) -> Option<String> {
    let dir = ico::IconDir::read(std::io::Cursor::new(bytes)).ok()?;
    let best = dir
        .entries()
        .iter()
        .max_by_key(|e| u32::from(e.width()) * u32::from(e.height()))?;
    let image = best.decode().ok()?;
    let file = std::fs::File::create(dest).ok()?;
    image.write_png(file).ok()?;
    Some(dest.to_string_lossy().to_string())
}

pub(crate) fn icon_from_pe(source: &PathBuf, dest: &PathBuf) -> Option<String> {
    let map = pelite::FileMap::open(source).ok()?;
    icon_from_pe_bytes(map.as_ref(), dest)
}

pub(crate) fn icon_from_pe_bytes(bytes: &[u8], dest: &PathBuf) -> Option<String> {
    let pe = pelite::PeFile::from_bytes(bytes).ok()?;
    let resources = pe.resources().ok()?;
    for entry in resources.icons() {
        let Ok((_, group)) = entry else {
            continue;
        };
        let mut ico = Vec::new();
        if group.write(&mut ico).is_err() {
            continue;
        }
        if let Some(path) = ico_to_png(&ico, dest) {
            return Some(path);
        }
    }
    None
}

pub(crate) fn icon_from_msi(source: &PathBuf, dest: &PathBuf) -> Option<String> {
    let mut package = msi::open(source).ok()?;

    let mut names: Vec<String> = Vec::new();
    if package.has_table("Icon") {
        if let Ok(rows) = package.select_rows(msi::Select::table("Icon")) {
            for row in rows {
                if let msi::Value::Str(name) = &row[0] {
                    names.push(name.clone());
                }
            }
        }
    }
    names.extend(package.streams().map(|s| s.to_string()));

    for name in names {
        let mut bytes = Vec::new();
        let Ok(mut stream) = package.read_stream(&name) else {
            continue;
        };
        if stream.read_to_end(&mut bytes).is_err() {
            continue;
        }
        if let Some(path) = ico_to_png(&bytes, dest) {
            return Some(path);
        }
        if bytes.starts_with(b"MZ") {
            if let Some(path) = icon_from_pe_bytes(&bytes, dest) {
                return Some(path);
            }
        }
    }
    None
}

pub(crate) fn extract_icon(source: &PathBuf, dest_dir: &PathBuf) -> Option<String> {
    let _ = std::fs::create_dir_all(dest_dir);
    let dest = dest_dir.join("icon.png");
    if is_msi(source) {
        icon_from_msi(source, &dest)
    } else {
        icon_from_pe(source, &dest)
    }
}

pub(crate) fn shortcut_icon(shortcut: &ShortcutInfo, dest_dir: &PathBuf) -> Option<String> {
    let _ = std::fs::create_dir_all(dest_dir);
    let dest = dest_dir.join("icon.png");
    shortcut
        .icon
        .as_ref()
        .and_then(|(file, index)| icon_at(file, *index, &dest))
        .or_else(|| icon_from_pe(&PathBuf::from(&shortcut.exe), &dest))
}

fn icon_at(file: &PathBuf, index: i32, dest: &PathBuf) -> Option<String> {
    if file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ico"))
    {
        return ico_to_png(&std::fs::read(file).ok()?, dest);
    }
    let map = pelite::FileMap::open(file).ok()?;
    let pe = pelite::PeFile::from_bytes(map.as_ref()).ok()?;
    let resources = pe.resources().ok()?;
    let found = match usize::try_from(index) {
        Ok(place) => resources.icons().nth(place).and_then(Result::ok),
        Err(_) => resources
            .icons()
            .flatten()
            .find(|(name, _)| matches!(name, Name::Id(id) if *id == index.unsigned_abs())),
    };
    let (_, group) = found?;
    let mut ico = Vec::new();
    group.write(&mut ico).ok()?;
    ico_to_png(&ico, dest)
}
