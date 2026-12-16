use std::fs::File;
use std::mem::take;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use fs_err as fs;
use serde_json::to_string;

use super::checksum::Checksum;
use super::{Job, Observer, Queued, Resume, TICK, Target, Task, partial_path, state_path};

const SAVE_INTERVAL: Duration = Duration::from_secs(2);
const HASH_STEP: u64 = 64 << 20;

pub(super) fn coordinate(
    job: &Job,
    checksums: &mut [Option<Checksum>],
    observer: &Observer,
) -> Result<()> {
    let mut hashed = vec![(0u64, 0u64); job.downloads.len()];
    let mut saved = Instant::now();
    loop {
        if (observer.cancelled)() {
            bail!("the download was cancelled");
        }
        let (notes, fraction, snapshot) = {
            let mut shared = job.lock();
            if let Some(error) = shared.error.take() {
                return Err(error);
            }
            let snapshot: Vec<_> = shared
                .targets
                .iter()
                .map(|target| {
                    (
                        target.finished,
                        target.complete(),
                        target.generation,
                        target.frontier(),
                    )
                })
                .collect();
            (take(&mut shared.notes), progress(&shared.targets), snapshot)
        };
        notes.into_iter().for_each(|note| (observer.log)(note));
        (observer.progress)(fraction);

        let mut open = 0;
        for (index, (finished, complete, generation, frontier)) in snapshot.into_iter().enumerate()
        {
            if finished {
                continue;
            }
            if let Some(checksum) = &mut checksums[index] {
                let (seen, offset) = &mut hashed[index];
                if *seen != generation {
                    checksum.hasher.reset();
                    *seen = generation;
                    *offset = 0;
                }
                let until = frontier.min(*offset + HASH_STEP);
                hash(&job.files[index], checksum, offset, until)?;
                if !complete || *offset < frontier {
                    open += 1;
                    continue;
                }
                if let Err(error) = checksum.verify() {
                    if !restart(job, index)? {
                        return Err(error);
                    }
                    (observer.log)(format!(
                        "{error:#}, downloading {} again",
                        job.downloads[index].url
                    ));
                    open += 1;
                    continue;
                }
            } else if !complete {
                open += 1;
                continue;
            }
            finish(job, index)?;
        }
        if open == 0 {
            return Ok(());
        }
        if saved.elapsed() >= SAVE_INTERVAL {
            save(job);
            saved = Instant::now();
        }
        sleep(TICK);
    }
}

fn progress(targets: &[Target]) -> f64 {
    let mut done = 0;
    let mut total = 0;
    for target in targets {
        let Some(size) = target.size.filter(|_| target.probed) else {
            return -1.0;
        };
        total += size;
        done += target.parts.iter().map(|part| part.done).sum::<u64>();
    }
    match total {
        0 => -1.0,
        total => done as f64 / total as f64,
    }
}

fn hash(file: &File, checksum: &mut Checksum, offset: &mut u64, until: u64) -> Result<()> {
    let mut buffer = vec![0u8; 1 << 20];
    while *offset < until {
        let length = ((until - *offset) as usize).min(buffer.len());
        file.read_exact_at(&mut buffer[..length], *offset)?;
        checksum.hasher.update(&buffer[..length]);
        *offset += length as u64;
    }
    Ok(())
}

fn restart(job: &Job, index: usize) -> Result<bool> {
    let mut shared = job.lock();
    let target = &mut shared.targets[index];
    if !target.resumed || target.restarted {
        return Ok(false);
    }
    let file = &job.files[index];
    file.set_len(0)?;
    file.set_len(target.size.unwrap_or(0))?;
    target.resumed = false;
    target.restarted = true;
    target.generation += 1;
    for part in &mut target.parts {
        part.done = 0;
        part.failures = 0;
    }
    let count = target.parts.len();
    let now = Instant::now();
    shared.queue.extend((0..count).map(|part| Queued {
        task: Task::Part(index, part),
        ready: now,
    }));
    Ok(true)
}

fn finish(job: &Job, index: usize) -> Result<()> {
    let destination = &job.downloads[index].destination;
    fs::rename(partial_path(destination), destination)?;
    let _ = fs::remove_file(state_path(destination));
    job.lock().targets[index].finished = true;
    Ok(())
}

pub(super) fn save(job: &Job) {
    let states: Vec<(PathBuf, Resume)> = {
        let shared = job.lock();
        shared
            .targets
            .iter()
            .zip(job.downloads)
            .filter(|(target, _)| target.probed && target.ranges && !target.finished)
            .filter_map(|(target, download)| {
                let resume = Resume {
                    size: target.size?,
                    part: target.part,
                    validator: target.validator.clone(),
                    done: target.parts.iter().map(|part| part.done).collect(),
                };
                Some((state_path(&download.destination), resume))
            })
            .collect()
    };
    for (path, resume) in states {
        let Ok(text) = to_string(&resume) else {
            continue;
        };
        let mut temp = path.clone().into_os_string();
        temp.push(".tmp");
        let _ = fs::write(&temp, text).and_then(|_| fs::rename(&temp, &path));
    }
}
