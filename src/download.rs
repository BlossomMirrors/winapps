mod agent;
mod checksum;
mod coordinator;
mod worker;

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::scope;
use std::time::{Duration, Instant};

use anyhow::{Error, Result, anyhow};
use fs_err as fs;
use serde::{Deserialize, Serialize};
use serde_json::from_str;
use ureq::Error as HttpError;

use checksum::Checksum;
use coordinator::{coordinate, save};
use worker::work;

pub(crate) use agent::AGENT;
pub(crate) use checksum::verify;

const CONNECTIONS: usize = 8;
const TICK: Duration = Duration::from_millis(250);

pub(crate) struct Download {
    pub(crate) url: String,
    pub(crate) referer: Option<String>,
    pub(crate) destination: PathBuf,
    pub(crate) checksum: Option<String>,
}

pub(crate) struct Observer<'a> {
    pub(crate) progress: &'a dyn Fn(f64),
    pub(crate) log: &'a dyn Fn(String),
    pub(crate) cancelled: &'a dyn Fn() -> bool,
}

pub(crate) fn partial_path(destination: &Path) -> PathBuf {
    let mut path = destination.as_os_str().to_owned();
    path.push(".part");
    PathBuf::from(path)
}

fn state_path(destination: &Path) -> PathBuf {
    let mut path = partial_path(destination).into_os_string();
    path.push(".json");
    PathBuf::from(path)
}

#[derive(Serialize, Deserialize)]
struct Resume {
    size: u64,
    part: u64,
    validator: String,
    done: Vec<u64>,
}

struct Part {
    start: u64,
    end: Option<u64>,
    done: u64,
    failures: u32,
}

impl Part {
    fn len(&self) -> u64 {
        self.end.map_or(0, |end| end - self.start)
    }

    fn complete(&self) -> bool {
        self.end.is_some_and(|end| self.start + self.done >= end)
    }
}

#[derive(Default)]
struct Target {
    probed: bool,
    ranges: bool,
    size: Option<u64>,
    part: u64,
    validator: String,
    parts: Vec<Part>,
    limit: usize,
    active: usize,
    failures: u32,
    generation: u64,
    resumed: bool,
    restarted: bool,
    finished: bool,
    resume: Option<Resume>,
    existing: u64,
}

impl Target {
    fn complete(&self) -> bool {
        self.probed && self.parts.iter().all(Part::complete)
    }

    fn frontier(&self) -> u64 {
        let mut end = 0;
        for part in &self.parts {
            end = part.start + part.done;
            if !part.complete() {
                break;
            }
        }
        end
    }
}

#[derive(Clone, Copy)]
enum Task {
    Probe(usize),
    Part(usize, usize),
}

impl Task {
    fn target(self) -> usize {
        match self {
            Task::Probe(target) | Task::Part(target, _) => target,
        }
    }
}

struct Queued {
    task: Task,
    ready: Instant,
}

struct Shared {
    targets: Vec<Target>,
    queue: VecDeque<Queued>,
    error: Option<Error>,
    notes: Vec<String>,
}

struct Job<'a> {
    downloads: &'a [Download],
    files: Vec<File>,
    shared: Mutex<Shared>,
    wake: Condvar,
    stop: AtomicBool,
}

impl Job<'_> {
    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

struct Failure {
    error: Error,
    retry: bool,
    busy: bool,
}

impl Failure {
    fn fatal(error: Error) -> Self {
        Failure {
            error,
            retry: false,
            busy: false,
        }
    }

    fn retry(error: Error) -> Self {
        Failure {
            error,
            retry: true,
            busy: false,
        }
    }

    fn http(url: &str, error: HttpError) -> Self {
        let (retry, busy) = match &error {
            HttpError::StatusCode(429 | 503) => (true, true),
            HttpError::StatusCode(code) => (*code >= 500 || *code == 408, false),
            _ => (true, false),
        };
        Failure {
            error: anyhow!("{url}: {error}"),
            retry,
            busy,
        }
    }
}

pub(crate) fn fetch(downloads: &[Download], observer: &Observer) -> Result<()> {
    if downloads.is_empty() {
        return Ok(());
    }
    let mut checksums = downloads
        .iter()
        .map(|download| download.checksum.as_deref().map(Checksum::new).transpose())
        .collect::<Result<Vec<_>>>()?;
    let mut files = Vec::new();
    let mut targets = Vec::new();
    for download in downloads {
        if let Some(parent) = download.destination.parent() {
            fs::create_dir_all(parent)?;
        }
        let partial = partial_path(&download.destination);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&partial)
            .map_err(|e| anyhow!("{}: {e}", partial.display()))?;
        let existing = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
        let resume = fs::read_to_string(state_path(&download.destination))
            .ok()
            .and_then(|text| from_str(&text).ok());
        files.push(file);
        targets.push(Target {
            limit: CONNECTIONS,
            existing,
            resume,
            ..Default::default()
        });
    }
    let now = Instant::now();
    let queue = (0..downloads.len())
        .map(|target| Queued {
            task: Task::Probe(target),
            ready: now,
        })
        .collect();
    let job = Job {
        downloads,
        files,
        shared: Mutex::new(Shared {
            targets,
            queue,
            error: None,
            notes: Vec::new(),
        }),
        wake: Condvar::new(),
        stop: AtomicBool::new(false),
    };
    let result = scope(|threads| {
        for _ in 0..CONNECTIONS {
            threads.spawn(|| work(&job));
        }
        let result = coordinate(&job, &mut checksums, observer);
        job.stop.store(true, Ordering::SeqCst);
        job.wake.notify_all();
        result
    });
    if result.is_err() && (observer.cancelled)() {
        for download in downloads {
            let _ = fs::remove_file(partial_path(&download.destination));
            let _ = fs::remove_file(state_path(&download.destination));
        }
    } else if result.is_err() {
        save(&job);
    }
    result
}
