use std::fs::File as StdFile;
use std::io::{self, BufReader, Read, Seek, Write};
use std::iter::repeat_with;
use std::path::{Path, PathBuf, absolute};

use anyhow::{Context as _, Result, bail};
use bzip2::read::MultiBzDecoder;
use cab::Cabinet;
use fastrand::alphanumeric;
use flate2::read::MultiGzDecoder;
use fs_err::os::unix::fs::symlink;
use fs_err::{self as fs, File};
use hadris_iso::file::EntryType;
use hadris_iso::joliet::decode_joliet_name;
use hadris_iso::read::{IsoDir, IsoImage};
use infer::Infer;
use inno::Inno;
use inno::entry::file::{FileFlags, FileType};
use memchr::memmem;
use nsis::NsisInstaller;
use positioned_io::{SizeCursor, Slice};
use sevenz_rust2::{decompress, decompress_file};
use tar::Archive as TarArchive;
use tempfile::Builder;
use unrar::Archive as RarArchive;
use walkdir::WalkDir;
use xz2::read::XzDecoder;
use xz2::stream::Stream;
use zip::ZipArchive;
use zstd::stream::read::Decoder as ZstdDecoder;

use super::finder::windows_relative;

const SEVEN_ZIP_MAGIC: &[u8] = b"7z\xBC\xAF\x27\x1C";
const RAR_MAGIC: &[u8] = b"Rar!\x1A\x07";
const CAB_MAGIC: &[u8] = b"MSCF";

pub(crate) fn random_id() -> String {
    repeat_with(alphanumeric).take(8).collect()
}

pub(crate) fn guess_extractor(path: &Path) -> Option<&'static str> {
    let name = path.to_string_lossy();
    let ends = |suffixes: &[&str]| suffixes.iter().any(|s| name.ends_with(s));
    if ends(&[".tar"]) {
        Some("tar")
    } else if ends(&[".tar.gz", ".tgz"]) {
        Some("tgz")
    } else if ends(&[".tar.xz", ".txz", ".tar.lzma"]) {
        Some("txz")
    } else if ends(&[".tar.bz2", ".tbz2", ".tbz"]) {
        Some("tbz2")
    } else if ends(&[".tar.zst", ".tzst"]) {
        Some("tzst")
    } else if ends(&[".gz"]) {
        Some("gzip")
    } else if ends(&[".exe"]) {
        Some("exe")
    } else {
        None
    }
}

fn is_zip(path: &Path) -> bool {
    File::open(path).is_ok_and(|file| ZipArchive::new(file).is_ok())
}

fn nested_extractor(path: &Path) -> Option<String> {
    match guess_extractor(path) {
        Some("exe") | None => {
            let tar = File::open(path)
                .ok()
                .and_then(|file| {
                    TarArchive::new(file)
                        .entries()
                        .ok()?
                        .next()?
                        .ok()
                        .map(|_| ())
                })
                .is_some();
            if tar {
                Some("tar".to_string())
            } else if is_zip(path) {
                Some("auto".to_string())
            } else {
                None
            }
        }
        Some(other) => Some(other.to_string()),
    }
}

pub(crate) fn extract_archive(
    path: &Path,
    to: &Path,
    merge_single: bool,
    format: Option<&str>,
    nested: bool,
) -> Result<()> {
    let path = absolute(path)?;
    let extractor = format
        .map(str::to_string)
        .or_else(|| guess_extractor(&path).map(str::to_string));
    fs::create_dir_all(to)?;
    let temp_dir = Builder::new().prefix(".extract-").tempdir_in(to)?;
    do_extract(&path, temp_dir.path(), extractor.as_deref())?;

    let mut temp_path = temp_dir.path().to_path_buf();
    if merge_single {
        let entries: Vec<PathBuf> = fs::read_dir(&temp_path)?
            .flatten()
            .map(|e| e.path())
            .collect();
        if let [single] = entries.as_slice() {
            temp_path = single.clone();
        }
    }

    if temp_path.is_file() {
        if nested && let Some(inner) = nested_extractor(&temp_path) {
            return extract_archive(&temp_path, to, merge_single, Some(&inner), nested);
        }
        let destination = to.join(temp_path.file_name().unwrap_or_default());
        if destination.is_file() {
            fs::remove_file(&destination)?;
        } else if destination.is_dir() {
            let mut renamed = destination.clone().into_os_string();
            renamed.push(random_id());
            fs::rename(&destination, &renamed)?;
        }
        return move_path(&temp_path, &destination);
    }

    for entry in fs::read_dir(&temp_path)?.flatten() {
        let source = entry.path();
        let destination = to.join(entry.file_name());
        if destination.symlink_metadata().is_err() {
            move_path(&source, &destination)?;
        } else if destination.is_file() {
            fs::remove_file(&destination)?;
            move_path(&source, &destination)?;
        } else if destination.is_dir() {
            merge_folders(&source, &destination)?;
        }
    }
    Ok(())
}

fn do_extract(path: &Path, dest: &Path, extractor: Option<&str>) -> Result<()> {
    let open = || File::open(path).map(BufReader::new);
    match extractor {
        Some("tar") => untar(open()?, dest),
        Some("tgz") => untar(MultiGzDecoder::new(open()?), dest),
        Some("txz") => untar(xz_reader(open()?)?, dest),
        Some("tbz2" | "bz2") => untar(MultiBzDecoder::new(open()?), dest),
        Some("tzst") => untar(ZstdDecoder::new(open()?)?, dest),
        Some("gzip") => {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let output = name
                .get(..name.len().saturating_sub(3))
                .unwrap_or_default()
                .to_string();
            write_single(dest, &output, MultiGzDecoder::new(open()?))
        }
        Some("gog") if is_inno(path) => extract_inno(path, dest),
        Some("gog") => bail!("specified exe is not a GOG setup file"),
        Some("exe") if is_inno(path) => extract_inno(path, dest),
        Some("exe") => {
            extract_sniffed(path, dest).context("specified exe is not an archive or GOG setup file")
        }
        Some("zip") => extract_zip(path, dest),
        Some("7z") => extract_7z(path, dest),
        Some("rar") => extract_rar(path, dest),
        Some("cab") => extract_cab(File::open(path)?, path, dest, |_| true).map(|_| ()),
        Some("nsis") => extract_nsis(path, dest),
        Some("iso" | "udf") => extract_iso(path, dest),
        Some("xz" | "lzma") => write_single(dest, &stem(path), xz_reader(open()?)?),
        Some("zstd") => write_single(dest, &stem(path), ZstdDecoder::new(open()?)?),
        _ => extract_sniffed(path, dest),
    }
}

fn untar(reader: impl Read, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest)?;
    TarArchive::new(reader)
        .unpack(dest)
        .with_context(|| dest.display().to_string())
}

fn xz_reader<R: Read>(reader: R) -> Result<XzDecoder<R>> {
    Ok(XzDecoder::new_stream(
        reader,
        Stream::new_auto_decoder(u64::MAX, 0)?,
    ))
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string()
}

fn write_single(dest: &Path, name: &str, mut reader: impl Read) -> Result<()> {
    fs::create_dir_all(dest)?;
    let mut out = File::create(dest.join(name))?;
    io::copy(&mut reader, &mut out)?;
    Ok(())
}

fn write_relative(dest: &Path, relative: &Path, reader: impl Read) -> Result<PathBuf> {
    let target = dest.join(relative);
    let parent = target.parent().unwrap_or(dest);
    write_single(
        parent,
        &target.file_name().unwrap_or_default().to_string_lossy(),
        reader,
    )?;
    Ok(target)
}

fn sniffer() -> Infer {
    let mut sniffer = Infer::new();
    sniffer.add("application/x-lzma", "lzma", |buf| {
        buf.starts_with(&[0x5D, 0x00, 0x00])
    });
    sniffer.add("application/x-iso9660-image", "iso", |buf| {
        buf.get(0x8001..0x8006) == Some(b"CD001")
    });
    sniffer
}

fn extract_sniffed(path: &Path, dest: &Path) -> Result<()> {
    let mut head = Vec::new();
    File::open(path)?.take(1 << 20).read_to_end(&mut head)?;
    let open = || File::open(path).map(BufReader::new);
    match sniffer().get(&head).map(|kind| kind.extension()) {
        Some("7z") => extract_7z(path, dest),
        Some("rar") => extract_rar(path, dest),
        Some("cab") => extract_cab(File::open(path)?, path, dest, |_| true).map(|_| ()),
        Some("iso") => extract_iso(path, dest),
        Some("tar") => untar(open()?, dest),
        Some("gz") => write_single(dest, &stem(path), MultiGzDecoder::new(open()?)),
        Some("xz" | "lzma") => write_single(dest, &stem(path), xz_reader(open()?)?),
        Some("bz2") => write_single(dest, &stem(path), MultiBzDecoder::new(open()?)),
        Some("zst") => write_single(dest, &stem(path), ZstdDecoder::new(open()?)?),
        Some("exe" | "dll") => extract_self_extracting(path, dest, &head),
        _ if is_zip(path) => extract_zip(path, dest),
        _ => bail!("{} is not a supported archive", path.display()),
    }
}

fn embedded(path: &Path, head: &[u8], magic: &[u8]) -> Result<Option<SizeCursor<Slice<StdFile>>>> {
    let Some(offset) = memmem::find(head, magic) else {
        return Ok(None);
    };
    let (file, _) = File::open(path)?.into_parts();
    Ok(Some(SizeCursor::new(Slice::new_to_end(
        file,
        offset as u64,
    )?)))
}

fn extract_self_extracting(path: &Path, dest: &Path, head: &[u8]) -> Result<()> {
    if is_zip(path) {
        return extract_zip(path, dest);
    }
    if extract_nsis(path, dest).is_ok() {
        return Ok(());
    }
    if let Some(reader) = embedded(path, head, SEVEN_ZIP_MAGIC)? {
        return decompress(reader, dest).with_context(|| path.display().to_string());
    }
    if memmem::find(head, RAR_MAGIC).is_some() {
        return extract_rar(path, dest);
    }
    if let Some(reader) = embedded(path, head, CAB_MAGIC)? {
        return extract_cab(reader, path, dest, |_| true).map(|_| ());
    }
    bail!("{} is not a supported archive", path.display())
}

fn extract_zip(path: &Path, dest: &Path) -> Result<()> {
    let mut archive =
        ZipArchive::new(File::open(path)?).with_context(|| path.display().to_string())?;
    archive
        .extract(dest)
        .with_context(|| path.display().to_string())
}

fn extract_7z(path: &Path, dest: &Path) -> Result<()> {
    decompress_file(path, dest).with_context(|| path.display().to_string())
}

fn extract_rar(path: &Path, dest: &Path) -> Result<()> {
    let context = || path.display().to_string();
    let mut archive = RarArchive::new(path)
        .open_for_processing()
        .with_context(context)?;
    while let Some(header) = archive.read_header().with_context(context)? {
        archive = header.extract_with_base(dest).with_context(context)?;
    }
    Ok(())
}

pub(crate) fn extract_cab(
    reader: impl Read + Seek,
    path: &Path,
    dest: &Path,
    wanted: impl Fn(&str) -> bool,
) -> Result<Vec<PathBuf>> {
    let mut cabinet = Cabinet::new(reader).with_context(|| path.display().to_string())?;
    let names: Vec<String> = cabinet
        .folder_entries()
        .flat_map(|folder| folder.file_entries().map(|entry| entry.name().to_string()))
        .filter(|name| wanted(name))
        .collect();
    names
        .iter()
        .map(|name| {
            let reader = cabinet
                .read_file(name)
                .with_context(|| path.display().to_string())?;
            write_relative(dest, &windows_relative(name), reader)
        })
        .collect()
}

fn extract_nsis(path: &Path, dest: &Path) -> Result<()> {
    let data = fs::read(path)?;
    let installer = NsisInstaller::from_bytes(&data).with_context(|| path.display().to_string())?;
    for file in installer.files() {
        let file = file?;
        let relative = windows_relative(&file.dest_path()?.to_install_path());
        write_relative(dest, &relative, &file.decompress()?[..])?;
    }
    Ok(())
}

fn extract_iso(path: &Path, dest: &Path) -> Result<()> {
    let (file, _) = File::open(path)?.into_parts();
    let image = IsoImage::open(file).with_context(|| path.display().to_string())?;
    let root = image.root_dirs().best_choice();
    let joliet = matches!(root.entry_type(), EntryType::Joliet { .. });
    extract_iso_directory(&image, image.open_dir(root.dir_ref()), joliet, dest)
        .with_context(|| path.display().to_string())
}

fn extract_iso_directory(
    image: &IsoImage<StdFile>,
    directory: IsoDir<'_, StdFile>,
    joliet: bool,
    dest: &Path,
) -> Result<()> {
    fs::create_dir_all(dest)?;
    for entry in directory.entries() {
        let entry = entry?;
        if entry.is_special() {
            continue;
        }
        let name = match joliet {
            true => decode_joliet_name(entry.name()),
            false => {
                let name = entry.display_name();
                name.split(';')
                    .next()
                    .unwrap_or_default()
                    .trim_end_matches('.')
                    .to_string()
            }
        };
        let target = dest.join(name);
        if entry.is_directory() {
            extract_iso_directory(
                image,
                image.open_dir(entry.as_dir_ref(image)?),
                joliet,
                &target,
            )?;
            continue;
        }
        let mut chunks = image.read_file_chunked::<{ 1 << 20 }>(&entry)?;
        let mut out = File::create(&target)?;
        while let Some(chunk) = chunks.next_chunk()? {
            out.write_all(&chunk)?;
        }
    }
    Ok(())
}

pub(crate) fn is_inno(path: &Path) -> bool {
    Inno::open(path).is_ok()
}

fn extract_inno(path: &Path, dest: &Path) -> Result<()> {
    let context = "innoextract failed to extract GOG setup file";
    let mut setup = Inno::open(path).context(context)?;
    let mut files = setup.streaming_files(|entry| {
        let file = entry.file();
        file.r#type() == FileType::UserFile
            && !file.flags().contains(FileFlags::DELETE_AFTER_INSTALL)
    });
    while let Some(next) = files.next() {
        let (entry, reader) = next.context(context)?;
        if let Some(relative) = entry.file().destination().and_then(inno_destination) {
            write_relative(dest, &relative, reader)?;
        }
    }
    Ok(())
}

fn inno_destination(destination: &str) -> Option<PathBuf> {
    let relative = windows_relative(destination);
    let mut parts = relative.iter().map(|part| part.to_string_lossy());
    let first = parts.next()?;
    let root = match first.strip_prefix('{').and_then(|c| c.strip_suffix('}')) {
        Some("tmp") => return None,
        Some(constant) => constant.to_lowercase(),
        None => first.to_string(),
    };
    Some(
        [root]
            .into_iter()
            .chain(parts.map(|part| part.to_string()))
            .collect(),
    )
}

pub(crate) fn merge_folders(source: &Path, destination: &Path) -> Result<()> {
    let source = absolute(source)?;
    fs::create_dir_all(destination)?;
    for entry in WalkDir::new(&source).min_depth(1).follow_links(false) {
        let entry = entry?;
        let relative = entry.path().strip_prefix(&source).unwrap_or(entry.path());
        let target = destination.join(relative);
        let parent = target.parent().unwrap_or(destination);
        let kind = entry.file_type();
        if kind.is_dir() {
            let _ = fs::create_dir(&target);
        } else if kind.is_symlink() && entry.path().is_dir() {
            fs::create_dir_all(parent)?;
            if target.symlink_metadata().is_err() {
                symlink(fs::read_link(entry.path())?, &target)?;
            }
        } else {
            fs::create_dir_all(parent)?;
            copy_file(entry.path(), &target)?;
        }
    }
    Ok(())
}

pub(crate) fn copy_file(source: &Path, destination: &Path) -> Result<()> {
    let destination = match destination.is_dir() {
        true => destination.join(source.file_name().unwrap_or_default()),
        false => destination.to_path_buf(),
    };
    if source.is_symlink() {
        symlink(fs::read_link(source)?, &destination)?;
    } else {
        fs::copy(source, &destination)?;
    }
    Ok(())
}

pub(crate) fn move_path(source: &Path, destination: &Path) -> Result<()> {
    let destination = match destination.is_dir() {
        true => destination.join(source.file_name().unwrap_or_default()),
        false => destination.to_path_buf(),
    };
    if fs::rename(source, &destination).is_ok() {
        return Ok(());
    }
    if source.is_dir() && !source.is_symlink() {
        merge_folders(source, &destination)?;
        fs::remove_dir_all(source)?;
    } else {
        copy_file(source, &destination)?;
        fs::remove_file(source)?;
    }
    Ok(())
}
