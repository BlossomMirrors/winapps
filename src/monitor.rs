use std::collections::HashSet;
use std::io::{Read, Write, stderr, stdout};
use std::path::Path;
use std::process::{Command, id};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{sleep, spawn};
use std::time::Duration;

use nix::errno::Errno;
use nix::sys::prctl::set_child_subreaper;
use nix::sys::signal::{Signal, kill};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::Pid;
use procfs::process::{Stat, all_processes};
use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::flag::register;

const SYSTEM_PROCESSES: [&str; 14] = [
    "wineserver",
    "services.exe",
    "winedevice.exe",
    "plugplay.exe",
    "explorer.exe",
    "wineconsole",
    "svchost.exe",
    "rpcss.exe",
    "rundll32.exe",
    "mscorsvw.exe",
    "iexplore.exe",
    "winedbg.exe",
    "tabtip.exe",
    "conhost.exe",
];
const POLL: Duration = Duration::from_millis(100);

fn comm(name: &str) -> String {
    name.chars().take(15).collect()
}

fn descendants() -> Vec<Stat> {
    let processes: Vec<Stat> = all_processes()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|process| process.stat().ok())
        .collect();
    let mut parents = vec![id() as i32];
    let mut found = Vec::new();
    while let Some(parent) = parents.pop() {
        for stat in processes.iter().filter(|stat| stat.ppid == parent) {
            parents.push(stat.pid);
            found.push(stat.clone());
        }
    }
    found
}

fn relay(mut source: impl Read + Send + 'static, mut sink: impl Write + Send + 'static) {
    spawn(move || {
        let mut buffer = [0; 8192];
        while let Ok(read) = source.read(&mut buffer)
            && read > 0
        {
            let _ = sink.write_all(&buffer[..read]);
        }
    });
}

fn signal_all(signal: Signal) {
    for stat in descendants() {
        let _ = kill(Pid::from_raw(stat.pid), signal);
    }
}

pub(crate) fn run(mut command: Command, include: &[String], exclude: &[String]) -> i32 {
    let _ = set_child_subreaper(true);
    let included: HashSet<String> = include.iter().map(|name| comm(name)).collect();
    let unmonitored: HashSet<String> = exclude
        .iter()
        .map(|name| comm(name))
        .chain(SYSTEM_PROCESSES.iter().map(|name| name.to_string()))
        .filter(|name| !included.contains(name))
        .collect();
    let alive = || {
        descendants()
            .iter()
            .any(|stat| stat.state != 'Z' && !unmonitored.contains(&stat.comm))
    };

    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGTERM, SIGINT] {
        let _ = register(signal, Arc::clone(&stop));
    }

    let program = Path::new(command.get_program())
        .file_name()
        .map(|name| comm(&name.to_string_lossy()))
        .unwrap_or_default();
    let main = match command.spawn() {
        Ok(mut child) => {
            if let Some(output) = child.stdout.take() {
                relay(output, stdout());
            }
            if let Some(errors) = child.stderr.take() {
                relay(errors, stderr());
            }
            Pid::from_raw(child.id() as i32)
        }
        Err(e) => {
            eprintln!(
                "winapps: could not start {}: {e}",
                command.get_program().to_string_lossy()
            );
            return 127;
        }
    };

    let mut code = None;
    let mut started = !unmonitored.contains(&program);
    let mut stopping = false;
    loop {
        if stop.swap(false, Ordering::SeqCst) {
            signal_all(if stopping {
                Signal::SIGKILL
            } else {
                Signal::SIGTERM
            });
            stopping = true;
        }
        let running = alive();
        loop {
            match waitpid(None, Some(WaitPidFlag::WNOHANG)) {
                Ok(WaitStatus::StillAlive) => break,
                Ok(WaitStatus::Exited(pid, status)) if pid == main => code = Some(status),
                Ok(WaitStatus::Signaled(pid, signal, _)) if pid == main => {
                    code = Some(128 + signal as i32)
                }
                Ok(_) => {}
                Err(Errno::ECHILD) => return code.unwrap_or(0),
                Err(_) => break,
            }
        }
        started |= running;
        if started && !running {
            return code.unwrap_or(0);
        }
        sleep(POLL);
    }
}
