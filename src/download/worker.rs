use std::io::Read;
use std::os::unix::fs::FileExt;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use ureq::http::Response;
use ureq::{Body, Error as HttpError};

use super::agent::AGENT;
use super::{CONNECTIONS, Download, Failure, Job, Part, Queued, Shared, TICK, Task};

const ATTEMPTS: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_secs(2);
const MIN_PART: u64 = 4 << 20;
const MAX_PART: u64 = 64 << 20;
const BUFFER: usize = 1 << 17;

pub(super) fn work(job: &Job) {
    let mut shared = job.lock();
    loop {
        if job.stopped() {
            return;
        }
        let now = Instant::now();
        let next = shared.queue.iter().position(|queued| {
            let target = &shared.targets[queued.task.target()];
            queued.ready <= now && target.active < target.limit
        });
        let Some(queued) = next.and_then(|index| shared.queue.remove(index)) else {
            shared = job
                .wake
                .wait_timeout(shared, TICK)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            continue;
        };
        let task = queued.task;
        shared.targets[task.target()].active += 1;
        drop(shared);
        let outcome = match task {
            Task::Probe(target) => probe(job, target),
            Task::Part(target, part) => download_part(job, target, part),
        };
        shared = job.lock();
        shared.targets[task.target()].active -= 1;
        if let Err(failure) = outcome
            && !job.stopped()
        {
            settle(&mut shared, task, failure);
        }
        job.wake.notify_all();
    }
}

fn settle(shared: &mut Shared, task: Task, failure: Failure) {
    let target = &mut shared.targets[task.target()];
    let retry = if failure.busy && target.active > 0 {
        target.limit = target.active;
        true
    } else {
        let failures = match task {
            Task::Probe(_) => &mut target.failures,
            Task::Part(_, part) => &mut target.parts[part].failures,
        };
        *failures += 1;
        failure.retry && *failures < ATTEMPTS
    };
    if !retry {
        if shared.error.is_none() {
            shared.error = Some(failure.error);
        }
        return;
    }
    if let Task::Part(_, part) = task
        && !target.ranges
    {
        target.parts[part].done = 0;
        target.generation += 1;
    }
    shared.notes.push(format!("{:#}, retrying", failure.error));
    shared.queue.push_front(Queued {
        task,
        ready: Instant::now() + RETRY_DELAY,
    });
}

fn request(
    download: &Download,
    range: Option<(u64, Option<u64>)>,
) -> Result<Response<Body>, HttpError> {
    let mut request = AGENT
        .get(&download.url)
        .header("Accept-Encoding", "identity");
    if let Some(referer) = &download.referer {
        request = request.header("Referer", referer);
    }
    if let Some((from, to)) = range {
        let to = to.map(|to| to.to_string()).unwrap_or_default();
        request = request.header("Range", format!("bytes={from}-{to}"));
    }
    request.call()
}

fn probe(job: &Job, index: usize) -> Result<(), Failure> {
    let download = &job.downloads[index];
    let (ranges, size, validator) = match request(download, Some((0, Some(0)))) {
        Ok(response) => {
            let header = |name: &str| {
                response
                    .headers()
                    .get(name)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_string)
            };
            let validator = header("etag")
                .or_else(|| header("last-modified"))
                .unwrap_or_default();
            if response.status() == 206 {
                let size = header("content-range")
                    .and_then(|range| range.rsplit('/').next().and_then(|t| t.parse().ok()));
                (size.is_some(), size, validator)
            } else {
                (false, response.body().content_length(), validator)
            }
        }
        Err(HttpError::StatusCode(416)) => (false, None, String::new()),
        Err(error) => return Err(Failure::http(&download.url, error)),
    };

    let (chunk, count) = match (ranges, size) {
        (true, Some(size)) => {
            let chunk = (size / (CONNECTIONS as u64 * 4)).clamp(MIN_PART, MAX_PART);
            (chunk, size.div_ceil(chunk))
        }
        _ => (0, 1),
    };
    let mut parts: Vec<Part> = (0..count)
        .map(|index| {
            let start = index * chunk;
            let end = match ranges {
                true => size.map(|size| (start + chunk).min(size)),
                false => size,
            };
            Part {
                start,
                end,
                done: 0,
                failures: 0,
            }
        })
        .collect();

    let (resume, existing) = {
        let mut shared = job.lock();
        let target = &mut shared.targets[index];
        (target.resume.take(), target.existing)
    };
    let mut resumed = false;
    if ranges && let Some(size) = size {
        match resume {
            Some(resume)
                if resume.size == size
                    && resume.part == chunk
                    && resume.validator == validator
                    && resume.done.len() == parts.len()
                    && existing == size =>
            {
                for (part, done) in parts.iter_mut().zip(resume.done) {
                    part.done = done.min(part.len());
                }
                resumed = parts.iter().any(|part| part.done > 0);
            }
            None if existing > 0 && download.checksum.is_some() => {
                let prefix = existing.min(size);
                for part in &mut parts {
                    part.done = prefix.saturating_sub(part.start).min(part.len());
                }
                resumed = true;
            }
            _ => {}
        }
    }
    if !resumed {
        let file = &job.files[index];
        file.set_len(0)
            .and_then(|_| file.set_len(size.filter(|_| ranges).unwrap_or(0)))
            .map_err(|e| Failure::fatal(anyhow!("{}: {e}", download.destination.display())))?;
    }

    let pending: Vec<usize> = parts
        .iter()
        .enumerate()
        .filter(|(_, part)| !part.complete())
        .map(|(part, _)| part)
        .collect();
    let mut shared = job.lock();
    let target = &mut shared.targets[index];
    target.probed = true;
    target.ranges = ranges;
    target.size = size;
    target.part = chunk;
    target.validator = validator;
    target.parts = parts;
    target.resumed = resumed;
    target.failures = 0;
    let now = Instant::now();
    shared.queue.extend(pending.into_iter().map(|part| Queued {
        task: Task::Part(index, part),
        ready: now,
    }));
    Ok(())
}

fn download_part(job: &Job, index: usize, part: usize) -> Result<(), Failure> {
    let download = &job.downloads[index];
    let file = &job.files[index];
    let (ranges, mut offset, end) = {
        let shared = job.lock();
        let target = &shared.targets[index];
        let current = &target.parts[part];
        (target.ranges, current.start + current.done, current.end)
    };
    let range = ranges.then(|| (offset, end.map(|end| end - 1)));
    let response = request(download, range).map_err(|e| Failure::http(&download.url, e))?;
    if ranges && response.status() != 206 {
        return Err(Failure::retry(anyhow!(
            "{}: the server ignored the range request",
            download.url
        )));
    }
    let mut reader = response.into_body().into_reader();
    let mut buffer = vec![0u8; BUFFER];
    loop {
        if job.stopped() {
            return Ok(());
        }
        let mut read = reader
            .read(&mut buffer)
            .map_err(|e| Failure::retry(anyhow!("{}: {e}", download.url)))?;
        if read == 0 {
            break;
        }
        if let Some(end) = end {
            read = read.min((end - offset) as usize);
        }
        file.write_all_at(&buffer[..read], offset)
            .map_err(|e| Failure::fatal(anyhow!("{}: {e}", download.destination.display())))?;
        offset += read as u64;
        let mut shared = job.lock();
        let current = &mut shared.targets[index].parts[part];
        current.done = offset - current.start;
        current.failures = 0;
        if end.is_some_and(|end| offset >= end) {
            return Ok(());
        }
    }
    match end {
        Some(end) if offset < end => Err(Failure::retry(anyhow!(
            "{}: the download ended early",
            download.url
        ))),
        Some(_) => Ok(()),
        None => {
            file.set_len(offset)
                .map_err(|e| Failure::fatal(anyhow!("{}: {e}", download.destination.display())))?;
            let mut shared = job.lock();
            let target = &mut shared.targets[index];
            target.size = Some(offset);
            target.parts[part].end = Some(offset);
            Ok(())
        }
    }
}
