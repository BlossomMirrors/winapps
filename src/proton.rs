use anyhow::{Context as _, Result, bail};
use dirs::{cache_dir, home_dir};
use flate2::read::MultiGzDecoder;
use fs_err::os::unix::fs::symlink;
use fs_err::{
    File, create_dir_all, metadata, read_dir, read_to_string, remove_dir_all, remove_file, rename,
    write,
};
use glob::Pattern;
use keyvalues_serde::from_str;
use nix::fcntl::{AT_FDCWD, RenameFlags, renameat2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, from_slice};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use tar::Archive;
use tempfile::Builder;
use xz2::read::XzDecoder;

use crate::download::{AGENT, Download, Observer, fetch, partial_path};
use crate::library::paths::host_data_home;
use crate::recipe::{Env, Status};

//FIXME change it to own wine fork
pub const RELEASES_API: &str =
    "https://api.github.com/repos/nanomatters/proton-cachyos/releases/latest";
pub const TAG_PREFIX: &str = "wineland-";
pub const ASSET_GLOB: &str = "proton-wineland-*-x86_64.tar.xz";
pub const DISPLAY_NAME: &str = "Proton-Wineland";
pub const GE_RELEASES_API: &str =
    "https://api.github.com/repos/GloriousEggroll/proton-ge-custom/releases/tags/";
const RUNTIME_HOST: &str = "https://repo.steampowered.com";

pub fn install_root() -> PathBuf {
    host_data_home().join("winapps").join("proton")
}

pub fn compat_root() -> PathBuf {
    host_data_home().join("Steam").join("compatibilitytools.d")
}

pub fn installed_tag() -> Option<String> {
    installed().and_then(|p| p.file_name().map(|s| s.to_string_lossy().to_string()))
}

pub fn installed() -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = read_dir(install_root())
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join("proton").is_file())
        .collect();
    found.sort();
    found.pop()
}

#[derive(Serialize)]
pub struct Tool {
    pub label: String,
    pub value: String,
    pub recommended: bool,
    pub newest: bool,
}

/// Compatibility tools a library can run with. The managed build comes first
/// with an empty value, so picking it keeps following its updates.
pub fn tools() -> Vec<Tool> {
    let mut tools = vec![
        Tool {
            label: DISPLAY_NAME.to_string(),
            value: String::new(),
            recommended: true,
            newest: false,
        },
        // umu fetches these by name on first use.
        Tool {
            label: "GE-Proton".to_string(),
            value: "GE-Proton".to_string(),
            recommended: false,
            newest: true,
        },
        Tool {
            label: "UMU-Proton".to_string(),
            value: "UMU-Proton".to_string(),
            recommended: false,
            newest: true,
        },
    ];

    let home = home_dir().unwrap_or_default();
    // Native Steam first: that is also where umu puts the builds it fetches.
    for root in [
        home.join(".local/share/Steam/compatibilitytools.d"),
        home.join(".steam/root/compatibilitytools.d"),
        home.join(".var/app/com.valvesoftware.Steam/data/Steam/compatibilitytools.d"),
        PathBuf::from("/usr/share/steam/compatibilitytools.d"),
    ] {
        let Ok(dir) = read_dir(&root) else {
            continue;
        };
        let mut found: Vec<PathBuf> = dir
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.join("proton").is_file())
            .collect();
        found.sort();
        for path in found {
            let label = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            // The Steam folders link to each other or hold copies of the same
            // build, which would otherwise show up twice under one name.
            if tools.iter().any(|t| !t.newest && t.label == label) {
                continue;
            }
            tools.push(Tool {
                label,
                value: path.to_string_lossy().to_string(),
                recommended: false,
                newest: false,
            });
        }
    }
    tools
}

/// Wraps a reader and reports how much of it has been consumed.
struct Counting<'a, R> {
    inner: R,
    seen: u64,
    total: u64,
    last: u64,
    report: &'a dyn Fn(Status, f64),
    status: fn(u64) -> Status,
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        self.seen += read as u64;
        if self.total > 0 {
            let percent = self.seen * 100 / self.total;
            if percent != self.last {
                self.last = percent;
                (self.report)((self.status)(percent), self.seen as f64 / self.total as f64);
            }
        }
        Ok(read)
    }
}

pub struct Release {
    pub tag: String,
    pub url: String,
    pub checksum_url: String,
}

fn get(url: &str) -> Result<Vec<u8>> {
    let mut body = AGENT
        .get(url)
        .call()
        .with_context(|| url.to_string())?
        .into_body();
    let mut bytes = Vec::new();
    body.as_reader()
        .read_to_end(&mut bytes)
        .with_context(|| url.to_string())?;
    Ok(bytes)
}

fn assets_of(release: &Value) -> Vec<(String, String)> {
    let assets = &release["assets"];

    if let Some(list) = assets.as_array() {
        return list
            .iter()
            .map(|a| {
                (
                    a["name"].as_str().unwrap_or_default().to_string(),
                    a["browser_download_url"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect();
    }

    assets["links"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|a| {
                    (
                        a["name"].as_str().unwrap_or_default().to_string(),
                        a["direct_asset_url"]
                            .as_str()
                            .or_else(|| a["url"].as_str())
                            .unwrap_or_default()
                            .to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn latest_release() -> Result<Release> {
    let pattern = Pattern::new(ASSET_GLOB).context(ASSET_GLOB)?;
    let body = get(RELEASES_API)?;
    let releases: Value = from_slice(&body).context("malformed release list")?;
    let single = [releases.clone()];
    let releases: &[Value] = releases.as_array().map(Vec::as_slice).unwrap_or(&single);

    for release in releases {
        let tag = release["tag_name"].as_str().unwrap_or_default();
        if !tag.starts_with(TAG_PREFIX) {
            continue;
        }
        let assets = assets_of(release);
        let Some((name, url)) = assets.iter().find(|(n, _)| pattern.matches(n)) else {
            continue;
        };
        let stem = name.strip_suffix(".tar.xz").unwrap_or(name);
        let checksum_url = assets
            .iter()
            .find(|(n, _)| n == &format!("{stem}.sha512sum") || n == &format!("{name}.sha512sum"))
            .map(|(_, u)| u.clone())
            .unwrap_or_default();

        return Ok(Release {
            tag: tag.to_string(),
            url: url.clone(),
            checksum_url,
        });
    }
    bail!("no release tagged {TAG_PREFIX}* at {RELEASES_API}")
}

pub fn ge_release(tag: &str) -> Result<Release> {
    let body = get(&format!("{GE_RELEASES_API}{tag}"))?;
    let release: Value = from_slice(&body).context("malformed release")?;
    let assets = assets_of(&release);
    let find = |name: String| {
        assets
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, u)| u.clone())
    };
    Ok(Release {
        tag: tag.to_string(),
        url: find(format!("{tag}.tar.gz")).with_context(|| format!("{tag} has no tar.gz build"))?,
        checksum_url: find(format!("{tag}.sha512sum")).unwrap_or_default(),
    })
}

fn fetch_archive(
    url: &str,
    destination: &Path,
    checksum: Option<String>,
    progress: &dyn Fn(Status, f64),
    cancelled: &dyn Fn() -> bool,
) -> Result<()> {
    let report = |fraction: f64| {
        if fraction >= 0.0 {
            progress(
                Status::DownloadingPercent {
                    percent: (fraction * 100.0) as u64,
                },
                fraction,
            );
        }
    };
    let download = Download {
        url: url.to_string(),
        referer: None,
        destination: destination.to_path_buf(),
        checksum,
    };
    let observer = Observer {
        progress: &report,
        log: &|_: String| {},
        cancelled,
    };
    fetch(&[download], &observer)
}

pub fn download(
    release: &Release,
    root: &Path,
    progress: &dyn Fn(Status, f64),
    cancelled: &dyn Fn() -> bool,
) -> Result<PathBuf> {
    let target = root.join(&release.tag);
    if target.join("proton").is_file() {
        return Ok(target);
    }

    let checksum = if release.checksum_url.is_empty() {
        None
    } else {
        progress(Status::FetchingChecksum, -1.0);
        let text = String::from_utf8_lossy(&get(&release.checksum_url)?).to_string();
        text.split_whitespace()
            .next()
            .map(|hash| format!("sha512:{hash}"))
    };

    progress(
        Status::Downloading {
            name: release.tag.clone(),
        },
        -1.0,
    );
    let name = release.url.rsplit('/').next().unwrap_or(&release.tag);
    let archive = cache_dir()
        .context("no cache directory")?
        .join("winapps")
        .join("proton")
        .join(name);
    fetch_archive(&release.url, &archive, checksum, progress, cancelled)?;

    let staging = root.join(format!(".{}.part", release.tag));
    let _ = remove_dir_all(&staging);
    create_dir_all(&staging)?;

    // Progress is measured on the compressed input, whose size is known, rather
    // than on the unpacked tree, whose size is not.
    let unpacked = File::open(&archive).and_then(|file| {
        let counting = Counting {
            inner: file,
            seen: 0,
            total: metadata(&archive).map(|file| file.len()).unwrap_or(0),
            last: u64::MAX,
            report: progress,
            status: |percent| Status::UnpackingPercent { percent },
        };
        match release.url.ends_with(".tar.gz") {
            true => Archive::new(MultiGzDecoder::new(counting)).unpack(&staging),
            false => Archive::new(XzDecoder::new(counting)).unpack(&staging),
        }
    });
    let _ = remove_file(&archive);
    unpacked.context("unpacking failed")?;

    let inner = read_dir(&staging)?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_dir())
        .context("the archive had no directory in it")?;

    let _ = remove_dir_all(&target);
    rename(&inner, &target)?;
    let _ = remove_dir_all(&staging);

    if !target.join("proton").is_file() {
        bail!("{} has no proton script", target.display());
    }
    progress(
        Status::Ready {
            name: release.tag.clone(),
        },
        1.0,
    );
    Ok(target)
}

#[derive(Deserialize)]
struct ToolManifest {
    require_tool_appid: Option<String>,
}

fn version_numbers(version: &str) -> Vec<u64> {
    version
        .split('.')
        .filter_map(|part| part.parse().ok())
        .collect()
}

// Mirrors umu's runtime install, so umu finds the runtime ready instead of downloading it without
// any progress.
pub fn install_runtime(
    env: &Env,
    progress: &dyn Fn(Status, f64),
    cancelled: &dyn Fn() -> bool,
) -> Result<()> {
    let set = |key: &str, value: &str| env.get(key).is_some_and(|current| current == value);
    let Some(manifest) = env
        .get("PROTONPATH")
        .and_then(|proton| read_to_string(Path::new(proton).join("toolmanifest.vdf")).ok())
    else {
        return Ok(());
    };
    let manifest: ToolManifest = from_str(&manifest).context("toolmanifest.vdf")?;
    let (codename, variant) = match manifest.require_tool_appid.as_deref() {
        Some("1391110") => ("soldier", "steamrt2"),
        Some("1628350") => ("sniper", "steamrt3"),
        Some("4183110") => ("steamrt4", "steamrt4"),
        _ => return Ok(()),
    };
    let umu = host_data_home().join("umu");
    let local = umu.join(variant);
    let installed = local.join(".installed.ok").is_file();
    if set("UMU_NO_RUNTIME", "1") || (installed && set("UMU_RUNTIME_UPDATE", "0")) {
        return Ok(());
    }

    let images = format!("{RUNTIME_HOST}/{variant}/images");
    let text =
        |url: String| get(&url).map(|body| String::from_utf8_lossy(&body).trim().to_string());
    let version = text(format!("{images}/latest-public-beta.txt"))?;
    let up_to_date = || {
        let current = read_to_string(local.join("VERSIONS.txt"))
            .ok()
            .and_then(|versions| {
                versions.lines().find_map(|line| {
                    let mut fields = line.split('\t').map(str::trim);
                    if fields.next()? != codename {
                        return None;
                    }
                    fields.next().map(version_numbers)
                })
            });
        local.join(".installed.ok").is_file()
            && current.is_none_or(|current| version_numbers(&version) <= current)
    };
    if up_to_date() {
        return Ok(());
    }

    let archive = match codename.strip_prefix("steamrt") {
        Some(number) if number.parse::<u32>().is_ok() => {
            format!("SteamLinuxRuntime_{number}.tar.xz")
        }
        _ => format!("SteamLinuxRuntime_{codename}.tar.xz"),
    };
    let build = text(format!("{images}/{version}/BUILD_ID.txt"))?;
    let expected = text(format!("{images}/{version}/SHA256SUMS"))?
        .lines()
        .find(|line| line.trim_end().ends_with(&archive))
        .and_then(|line| line.split(' ').next())
        .map(str::to_lowercase)
        .with_context(|| format!("no checksum for {archive}"))?;

    let cache = cache_dir().context("no cache directory")?.join("umu");
    create_dir_all(&cache)?;
    let downloaded = cache.join(format!("{archive}.{build}"));
    let parts = cache.join(format!("{archive}.{build}.parts"));
    let partial = partial_path(&downloaded);
    if parts.is_file() && !partial.is_file() {
        rename(&parts, &partial)?;
    }

    progress(
        Status::Downloading {
            name: archive.clone(),
        },
        -1.0,
    );
    fetch_archive(
        &format!("{images}/{version}/{archive}"),
        &downloaded,
        Some(format!("sha256:{expected}")),
        progress,
        cancelled,
    )?;

    create_dir_all(&local)?;
    let lock = File::create(umu.join("umu.lock"))?;
    lock.lock()?;
    if up_to_date() {
        let _ = remove_file(&downloaded);
        return Ok(());
    }
    let staging = Builder::new().prefix(".").tempdir_in(&umu)?;
    let counting = Counting {
        inner: File::open(&downloaded)?,
        seen: 0,
        total: metadata(&downloaded).map(|file| file.len()).unwrap_or(0),
        last: u64::MAX,
        report: progress,
        status: |percent| Status::UnpackingPercent { percent },
    };
    let unpacked = Archive::new(XzDecoder::new(counting))
        .unpack(staging.path())
        .context("unpacking failed");
    let _ = remove_file(&downloaded);
    unpacked?;
    let unpacked = staging.path().join(archive.trim_end_matches(".tar.xz"));
    renameat2(
        AT_FDCWD,
        &unpacked,
        AT_FDCWD,
        &local,
        RenameFlags::RENAME_EXCHANGE,
    )
    .with_context(|| local.display().to_string())?;
    let _ = symlink("_v2-entry-point", local.join("umu"));

    let prefix = format!("{codename}_platform_");
    let verified = read_dir(&local)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
        })
        .max()
        .is_some_and(|platform| {
            Command::new(local.join("pressure-vessel/bin/pv-verify"))
                .args(["--quiet", "--minimized-runtime"])
                .arg(platform.join("files"))
                .status()
                .is_ok_and(|status| status.success())
        });
    if !verified {
        bail!("{variant} {version} failed its integrity check");
    }
    let marker = local.join(".installed.ok.tmp");
    write(&marker, "ok\n").and_then(|_| rename(&marker, local.join(".installed.ok")))?;
    progress(
        Status::Ready {
            name: format!("{variant} {version}"),
        },
        1.0,
    );
    Ok(())
}
