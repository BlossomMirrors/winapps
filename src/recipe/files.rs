use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context as _, Result, anyhow, bail};
use fs_err as fs;
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::Value;
use shellexpand::tilde;
use url::Url;

use super::yaml::text;
use super::{Host, Prompt, Status};
use crate::download::{AGENT, Download, Observer, fetch, partial_path, verify};

const MODDB: &str = "https://www.moddb.com";

static MODDB_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^https://(www\.)?moddb\.com").unwrap());
static MODDB_MIRROR_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^https://(www\.)?moddb\.com/downloads/mirror").unwrap());
static SITEAREAID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"siteareaid=(\d+)").unwrap());
static CAPACITY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([0-9.]*)% capacity").unwrap());

pub(crate) enum Resolved {
    Ready(PathBuf),
    Pending(Download),
}

pub(crate) struct InstallerFile {
    pub(crate) id: String,
    pub(crate) url: String,
    filename: String,
    referer: Option<String>,
    checksum: Option<String>,
    alternate_filenames: Vec<String>,
}

impl InstallerFile {
    pub(crate) fn new(id: String, meta: &Value) -> Result<Self> {
        let mut file = match meta {
            Value::Object(map) => {
                let url = map
                    .get("url")
                    .map(text)
                    .with_context(|| format!("missing field `url` for file `{id}`"))?;
                let filename = map
                    .get("filename")
                    .map(text)
                    .with_context(|| format!("missing field `filename` for file `{id}`"))?;
                InstallerFile {
                    id,
                    url,
                    filename,
                    referer: map.get("referer").map(text).filter(|r| !r.is_empty()),
                    checksum: map.get("checksum").map(text).filter(|c| !c.is_empty()),
                    alternate_filenames: map
                        .get("alternate_filenames")
                        .and_then(Value::as_array)
                        .map(|names| names.iter().map(text).collect())
                        .unwrap_or_default(),
                }
            }
            other => {
                let url = text(other);
                let filename = if url.starts_with("N/A") {
                    String::new()
                } else {
                    url.rsplit('/').next().unwrap_or_default().to_string()
                };
                InstallerFile {
                    id,
                    url,
                    filename,
                    referer: None,
                    checksum: None,
                    alternate_filenames: Vec::new(),
                }
            }
        };
        if file.url.starts_with('/') {
            file.url = format!("file://{}", file.url);
        }
        Ok(file)
    }

    pub(crate) fn resolve(&mut self, host: &dyn Host, cache: &Path) -> Result<Resolved> {
        let mut moddb = String::new();
        if is_moddb_url(&self.url) {
            match moddb_mirror(&self.url) {
                Ok(mirror) => self.url = mirror,
                Err(e) => {
                    host.log(format!("Unable to resolve ModDB URL {}: {e}", self.url));
                    moddb = self.url.clone();
                    self.url = "N/A".to_string();
                }
            }
        }
        if let Some(message) = self.url.strip_prefix("N/A") {
            let message = message.trim_start_matches(':');
            let picked = host
                .ask(Prompt::File {
                    title: message.to_string(),
                    id: self.id.clone(),
                    url: moddb,
                })
                .context("the installation was cancelled")?;
            let path = PathBuf::from(tilde(&picked).into_owned());
            if path.symlink_metadata().is_err() {
                bail!("{} does not exist", path.display());
            }
            return Ok(Resolved::Ready(path));
        }
        if !(self.url.starts_with("http") || self.url.starts_with("file")) {
            bail!("Unsupported provider for {}", self.url);
        }

        let folder = if Url::parse(&self.url)
            .ok()
            .and_then(|u| u.host_str().map(|h| h.ends_with("gog.com")))
            .unwrap_or(false)
        {
            "gog"
        } else {
            self.id.as_str()
        };
        let directory = cache.join(folder);
        let existing = self
            .alternate_filenames
            .iter()
            .map(|name| directory.join(name))
            .find(|path| path.is_file());
        let destination = existing.unwrap_or_else(|| directory.join(&self.filename));
        fs::create_dir_all(&directory)?;
        if destination.is_dir() {
            let _ = fs::remove_dir_all(&destination);
        } else if destination.is_file() {
            let cached = match &self.checksum {
                Some(checksum) => {
                    host.status(Status::Verifying);
                    verify(&destination, checksum).is_ok()
                }
                None => true,
            };
            if cached {
                host.log(format!("using the cached {}", destination.display()));
                return Ok(Resolved::Ready(destination));
            }
            let _ = fs::remove_file(&destination);
        }
        if let Ok(parsed) = Url::parse(&self.url)
            && parsed.scheme() == "file"
        {
            let source = parsed
                .to_file_path()
                .map_err(|_| anyhow!("{} is not a local path", self.url))?;
            let partial = partial_path(&destination);
            fs::copy(&source, &partial)?;
            fs::rename(&partial, &destination)?;
            if let Some(checksum) = &self.checksum {
                verify(&destination, checksum)?;
            }
            return Ok(Resolved::Ready(destination));
        }
        Ok(Resolved::Pending(Download {
            url: self.url.clone(),
            referer: self.referer.clone(),
            destination,
            checksum: self.checksum.clone(),
        }))
    }
}

pub(crate) fn download_all(host: &dyn Host, downloads: &[Download]) -> Result<()> {
    if downloads.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = downloads
        .iter()
        .map(|download| {
            download
                .destination
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        })
        .collect();
    host.status(Status::Downloading {
        name: names.join(", "),
    });
    for download in downloads {
        host.log(format!("downloading {}", download.url));
    }
    let progress = |fraction: f64| host.progress(fraction);
    let log = |line: String| host.log(line);
    let cancelled = || host.cancelled();
    fetch(
        downloads,
        &Observer {
            progress: &progress,
            log: &log,
            cancelled: &cancelled,
        },
    )?;
    host.progress(-1.0);
    Ok(())
}

fn is_moddb_url(url: &str) -> bool {
    MODDB_URL.is_match(url)
}

fn get_html(url: &str) -> Result<Html> {
    let body = AGENT
        .get(url)
        .call()
        .with_context(|| url.to_string())?
        .into_body()
        .read_to_string()
        .with_context(|| url.to_string())?;
    Ok(Html::parse_document(&body))
}

fn select<'a>(html: &'a Html, selector: &str) -> impl Iterator<Item = ElementRef<'a>> {
    let selector = Selector::parse(selector).ok();
    selector
        .map(|s| html.select(&s).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
}

fn moddb_mirror(url: &str) -> Result<String> {
    if MODDB_MIRROR_URL.is_match(url) {
        bail!("Provided URL points directly to a moddb.com mirror.");
    }
    let page = get_html(url)?;
    let id = select(&page, "a.reporticon")
        .find_map(|a| {
            SITEAREAID
                .captures(a.value().attr("href")?)
                .map(|c| c[1].to_string())
        })
        .or_else(|| {
            select(&page, "input[name=siteareaid]")
                .find_map(|i| i.value().attr("value").map(String::from))
        })
        .or_else(|| {
            select(&page, "meta[property='og:image']").find_map(|m| {
                let parts: Vec<&str> = m.value().attr("content")?.split('/').collect();
                parts.len().checked_sub(2).map(|i| parts[i].to_string())
            })
        })
        .filter(|id| id.chars().all(|c| c.is_ascii_digit()) && !id.is_empty())
        .context("Provided URL does not point to the page of a file hosted on moddb.com")?;

    let mirrors = get_html(&format!("{MODDB}/downloads/start/{id}/all"))?;
    let row_link = Selector::parse(":scope > div > p > a").map_err(|e| anyhow!("{e}"))?;
    let row_stats = Selector::parse(":scope > div > span").map_err(|e| anyhow!("{e}"))?;
    select(&mirrors, "div.mirrors > div")
        .filter_map(|row| {
            let href = row
                .select(&row_link)
                .next()?
                .value()
                .attr("href")?
                .to_string();
            let stats: String = row.select(&row_stats).next()?.text().collect();
            let load: f64 = CAPACITY.captures(&stats)?[1].parse().ok()?;
            Some((load, href))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, href)| format!("{MODDB}{href}"))
        .context("No available mirror was available for the file hosted on moddb.com")
}
