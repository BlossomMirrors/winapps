use std::collections::{HashMap, HashSet};
use std::env::var_os;
use std::ffi::OsStr;
use std::fs::canonicalize;
use std::io::{Read, Write, stderr, stdout};
use std::path::{Path, PathBuf};
use std::process::{Command, id};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{sleep, spawn};
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::sys::prctl::set_child_subreaper;
use nix::sys::signal::{Signal, kill};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::Pid;
use procfs::process::{MMapPath, Process, Stat, all_processes};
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
const LAUNCHERS: [&str; 9] = [
    "umu-run",
    "umu-shim",
    "proton",
    "steam-runtime-launch-client",
    "srt-bwrap",
    "bwrap",
    "pv-adverb",
    "umu.exe",
    "steam.exe",
];
const RUN_VARIABLE: &str = "WINAPPS_RUN";
const POLL: Duration = Duration::from_millis(100);
const KILL_AFTER: Duration = Duration::from_secs(5);

fn comm(name: &str) -> String {
    name.chars().take(15).collect()
}

fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_lowercase()
}

struct Watcher {
    token: String,
    since: u64,
    prefix: Option<PathBuf>,
    drives: Vec<PathBuf>,
    targets: HashSet<String>,
    included: HashSet<String>,
    unmonitored: HashSet<String>,
    members: HashMap<(i32, u64, String), bool>,
    images: HashMap<(i32, u64), PathBuf>,
}

impl Watcher {
    fn new(command: &Command, include: &[String], exclude: &[String]) -> Self {
        let since = Process::myself()
            .and_then(|process| process.stat())
            .map(|stat| stat.starttime)
            .unwrap_or(0);
        let included: HashSet<String> = include.iter().map(|name| comm(name)).collect();
        let unmonitored = exclude
            .iter()
            .map(|name| comm(name))
            .chain(SYSTEM_PROCESSES.iter().map(|name| name.to_string()))
            .filter(|name| !included.contains(name))
            .collect();
        Self {
            token: format!("{}-{since}", id()),
            since,
            prefix: var_os("WINEPREFIX").map(PathBuf::from),
            drives: Vec::new(),
            targets: command
                .get_args()
                .map(|arg| file_name(&arg.to_string_lossy()))
                .collect(),
            included,
            unmonitored,
            members: HashMap::new(),
            images: HashMap::new(),
        }
    }

    // umu starts Wine through the Flatpak portal inside the sandbox
    // so those processes are not descendants and are only found by the variable they inherit
    fn processes(&mut self) -> Vec<(Process, Stat)> {
        let processes: Vec<(Process, Stat)> = all_processes()
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|process| process.stat().ok().map(|stat| (process, stat)))
            .collect();
        let mut parents = vec![id() as i32];
        let mut descendants = HashSet::new();
        while let Some(parent) = parents.pop() {
            for (_, stat) in processes.iter().filter(|(_, stat)| stat.ppid == parent) {
                parents.push(stat.pid);
                descendants.insert(stat.pid);
            }
        }
        let mut members = HashMap::new();
        let mut running = HashSet::new();
        let mut found = Vec::new();
        for (process, stat) in processes {
            if stat.starttime < self.since {
                continue;
            }
            running.insert((stat.pid, stat.starttime));
            let key = (stat.pid, stat.starttime, stat.comm.clone());
            let member = descendants.contains(&stat.pid)
                || match self.members.get(&key) {
                    Some(&member) => member,
                    None => process.environ().is_ok_and(|environ| {
                        environ
                            .get(OsStr::new(RUN_VARIABLE))
                            .is_some_and(|value| value.as_os_str() == self.token.as_str())
                    }),
                };
            members.insert(key, member);
            if member {
                found.push((process, stat));
            }
        }
        self.images.retain(|key, _| running.contains(key));
        self.members = members;
        found
    }

    fn image(&mut self, process: &Process, stat: &Stat) -> Option<PathBuf> {
        let key = (stat.pid, stat.starttime);
        let running = |path: &Path| {
            path.file_name().is_some_and(|name| {
                comm(&name.to_string_lossy().to_lowercase()) == stat.comm.to_lowercase()
            })
        };
        if let Some(image) = self.images.get(&key).filter(|image| running(image)) {
            return Some(image.clone());
        }
        let image = process
            .maps()
            .ok()?
            .into_iter()
            .find_map(|map| match map.pathname {
                MMapPath::Path(path) if running(&path) => Some(path),
                _ => None,
            })?;
        self.images.insert(key, image.clone());
        Some(image)
    }

    fn installed(&self, image: &Path) -> bool {
        self.drives
            .iter()
            .filter_map(|drive| image.strip_prefix(drive).ok())
            .any(|inside| {
                let parts: Vec<String> = inside
                    .iter()
                    .map(|part| part.to_string_lossy().to_lowercase())
                    .collect();
                parts.len() > 1
                    && parts[0] != "windows"
                    && !parts.iter().any(|part| part == "temp" || part == "tmp")
            })
    }

    fn watched(&mut self, process: &Process, stat: &Stat) -> bool {
        if stat.state == 'Z' || self.unmonitored.contains(&stat.comm) {
            return false;
        }
        if self.included.contains(&stat.comm) {
            return true;
        }
        let image = self.image(process, stat);
        if image
            .as_ref()
            .is_some_and(|image| self.targets.contains(&file_name(&image.to_string_lossy())))
        {
            return true;
        }
        let launcher = process.cmdline().is_ok_and(|args| {
            args.iter()
                .take(3)
                .any(|arg| LAUNCHERS.contains(&file_name(arg).as_str()))
        });
        !launcher && !image.is_some_and(|image| self.installed(&image))
    }

    fn alive(&mut self) -> bool {
        if self.drives.is_empty()
            && let Some(prefix) = &self.prefix
        {
            self.drives = [prefix.join("drive_c"), prefix.join("pfx/drive_c")]
                .iter()
                .filter_map(|drive| canonicalize(drive).ok())
                .collect();
        }
        self.processes()
            .iter()
            .any(|(process, stat)| self.watched(process, stat))
    }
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

fn signal_all(watcher: &mut Watcher, signal: Signal) {
    for (_, stat) in watcher.processes() {
        let _ = kill(Pid::from_raw(stat.pid), signal);
    }
}

pub(crate) fn run(mut command: Command, include: &[String], exclude: &[String]) -> i32 {
    let _ = set_child_subreaper(true);
    let mut watcher = Watcher::new(&command, include, exclude);
    command.env(RUN_VARIABLE, &watcher.token);

    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGTERM, SIGINT] {
        let _ = register(signal, Arc::clone(&stop));
    }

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
    let mut started = false;
    let mut stopping: Option<Instant> = None;
    loop {
        if stop.swap(false, Ordering::SeqCst) {
            signal_all(
                &mut watcher,
                if stopping.is_some() {
                    Signal::SIGKILL
                } else {
                    Signal::SIGTERM
                },
            );
            stopping.get_or_insert_with(Instant::now);
        }
        if stopping.is_some_and(|at| at.elapsed() >= KILL_AFTER) {
            signal_all(&mut watcher, Signal::SIGKILL);
        }
        let running = match stopping {
            Some(_) => watcher
                .processes()
                .iter()
                .any(|(_, stat)| stat.state != 'Z'),
            None => watcher.alive(),
        };
        let mut childless = false;
        loop {
            match waitpid(None, Some(WaitPidFlag::WNOHANG)) {
                Ok(WaitStatus::StillAlive) => break,
                Ok(WaitStatus::Exited(pid, status)) if pid == main => code = Some(status),
                Ok(WaitStatus::Signaled(pid, signal, _)) if pid == main => {
                    code = Some(128 + signal as i32)
                }
                Ok(_) => {}
                Err(Errno::ECHILD) => {
                    childless = true;
                    break;
                }
                Err(_) => break,
            }
        }
        started |= running;
        if (!running && (started || stopping.is_some())) || (childless && stopping.is_none()) {
            return code.unwrap_or(0);
        }
        sleep(POLL);
    }
}
