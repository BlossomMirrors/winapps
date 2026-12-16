use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use qtbridge::{QThreadHandle, QmlObject};
use shell_words::{join, quote};
use std::env::current_exe;
use std::io::{BufRead, BufReader, Read, Result as IoResult};
use std::mem::take;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::thread;

use super::Library;
use super::entry::Entry;
use super::runner::launcher;
use crate::recipe::{Env, Run, Status};

pub(crate) fn cancel(library: &mut Library) {
    if !library.busy && !library.preparing {
        return;
    }
    library.cancelled.store(true, Ordering::SeqCst);
    if library.recipe_prompt != "null"
        && let Some(sender) = &library.prompt_answers
    {
        let _ = sender.send(None);
    }
    let pgid = library.running_pgid.load(Ordering::SeqCst);
    if pgid <= 0 {
        return;
    }
    library.append_log("cancelled");
    let _ = killpg(Pid::from_raw(pgid), Signal::SIGTERM);
}

impl Library {
    pub(crate) fn spawn(&mut self, program: String, args: Vec<String>, env: Env, status: Status) {
        if self.busy {
            self.append_log("busy: another run is still in progress");
            return;
        }
        self.set_busy(true);
        self.set_status(status.into());
        self.append_log(&command_line(&program, &args, &env));

        let thread = Arc::new(self.get_thread_handle());
        let pgid = Arc::clone(&self.running_pgid);
        thread::spawn(move || {
            let run = Run {
                program: program.clone(),
                args,
                env,
                ..Default::default()
            };
            let code = run_monitored(run, &pgid, &thread).unwrap_or_else(|e| {
                let message = format!("failed to start {program}: {e}");
                thread.invoke_mut(move |library| library.append_log(&message));
                -1
            });
            thread.invoke_mut(move |library| {
                library.append_log(&format!("exit {code}"));
                library.finish_install(code);
                library.set_busy(false);
                library.set_status(String::new());
            });
        });
    }

    pub(crate) fn spawn_detached(&mut self, entry: &Entry) {
        let argv = launcher(&entry.id);
        let overrides = self.overrides();
        self.append_log(&command_line(&argv[0], &argv[1..], &overrides));
        let label = entry.name.clone();
        let thread = Arc::new(self.get_thread_handle());
        thread::spawn(move || {
            let mut command = Command::new(&argv[0]);
            if argv[0] == "flatpak-spawn" {
                command.args(
                    overrides
                        .iter()
                        .map(|(key, value)| format!("--env={key}={value}")),
                );
            } else {
                command.envs(&overrides);
            }
            let started = command
                .args(&argv[1..])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();
            let mut child = match started {
                Ok(child) => child,
                Err(e) => {
                    let message = format!("failed to start {label}: {e}");
                    thread.invoke_mut(move |library| library.append_log(&message));
                    return;
                }
            };
            let code = wait_logging(&mut child, &thread);
            thread.invoke_mut(move |library| {
                library.append_log(&format!("{label} exited with {code}"));
            });
        });
    }
}

pub(crate) fn command_line(program: &str, args: &[String], env: &Env) -> String {
    let words: Vec<String> = env
        .iter()
        .map(|(k, v)| format!("{k}={}", quote(v)))
        .chain([join(
            [program].into_iter().chain(args.iter().map(String::as_str)),
        )])
        .collect();
    format!("$ {}", words.join(" "))
}

pub(crate) fn run_monitored(
    run: Run,
    pgid: &AtomicI32,
    thread: &Arc<QThreadHandle<Library>>,
) -> IoResult<i32> {
    let mut command = Command::new(current_exe()?);
    command
        .arg("--monitor")
        .args(run.include.iter().map(|name| format!("--include={name}")))
        .args(run.exclude.iter().map(|name| format!("--exclude={name}")))
        .arg("--")
        .arg(&run.program)
        .args(&run.args)
        .envs(&run.env)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = &run.cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn()?;
    pgid.store(child.id() as i32, Ordering::SeqCst);
    let reports = child.stdout.take().map(|reports| {
        let thread = Arc::clone(thread);
        thread::spawn(move || {
            for line in BufReader::new(reports).lines().map_while(Result::ok) {
                let mut numbers = line
                    .split_whitespace()
                    .filter_map(|n| n.parse::<f64>().ok());
                if let (Some(received), Some(rate)) = (numbers.next(), numbers.next()) {
                    thread.invoke_mut(move |library| {
                        library.set_received(received);
                        library.set_rate(rate);
                    });
                }
            }
        })
    });
    let code = wait_logging(&mut child, thread);
    if let Some(reports) = reports {
        let _ = reports.join();
    }
    thread.invoke_mut(|library| {
        library.set_received(0.0);
        library.set_rate(0.0);
    });
    pgid.store(0, Ordering::SeqCst);
    Ok(code)
}

fn wait_logging(child: &mut Child, thread: &Arc<QThreadHandle<Library>>) -> i32 {
    let mut pipes: Vec<Box<dyn Read + Send>> = Vec::new();
    if let Some(out) = child.stdout.take() {
        pipes.push(Box::new(out));
    }
    if let Some(err) = child.stderr.take() {
        pipes.push(Box::new(err));
    }
    for pipe in pipes {
        let thread = Arc::clone(thread);
        thread::spawn(move || {
            let mut reader = BufReader::new(pipe);
            let mut line = Vec::new();
            let mut previous = 0;
            while let Ok(buffer) = reader.fill_buf()
                && !buffer.is_empty()
            {
                let length = buffer.len();
                for &byte in buffer {
                    match byte {
                        b'\n' if previous == b'\r' => {}
                        b'\r' if line.is_empty() => {}
                        b'\n' | b'\r' => {
                            let text = String::from_utf8_lossy(&take(&mut line)).into_owned();
                            thread.invoke_mut(move |library| library.append_output(&text));
                        }
                        _ => line.push(byte),
                    }
                    previous = byte;
                }
                reader.consume(length);
            }
            if !line.is_empty() {
                let text = String::from_utf8_lossy(&line).into_owned();
                thread.invoke_mut(move |library| library.append_output(&text));
            }
        });
    }
    let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
    thread.invoke_mut(|library| library.end_download());
    code
}

fn curl_progress(line: &str) -> Option<f64> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let numeric = |field: &&str| {
        field
            .trim_end_matches(['k', 'M', 'G', 'T', 'P'])
            .parse::<f64>()
            .is_ok()
    };
    let timed = |field: &&str| field.contains(':');
    let meter = match fields.len() {
        9 => fields.iter().all(numeric),
        12 => {
            fields[..8].iter().all(numeric)
                && fields[8..11].iter().all(timed)
                && numeric(&fields[11])
        }
        _ => false,
    };
    let percent: u8 = fields.first()?.parse().ok()?;
    if !meter || percent > 100 {
        return None;
    }
    Some(if fields[1] == "0" {
        -1.0
    } else {
        f64::from(percent) / 100.0
    })
}

impl Library {
    fn append_output(&mut self, line: &str) {
        let trimmed = line.trim_start();
        if trimmed.starts_with("% Total") || trimmed.starts_with("Dload") {
            return;
        }
        if let Some(fraction) = curl_progress(line) {
            self.set_progress(fraction);
            return;
        }
        self.end_download();
        if let Some((url, _)) = line
            .strip_prefix("Downloading ")
            .and_then(|rest| rest.split_once(" to "))
        {
            self.status_before_download = Some(self.status.clone());
            let name = url.rsplit('/').next().unwrap_or(url).to_string();
            self.set_status(Status::Downloading { name }.into());
        }
        self.append_log(line);
    }

    fn end_download(&mut self) {
        if let Some(status) = self.status_before_download.take() {
            self.set_status(status);
            self.set_progress(-1.0);
        }
    }
}
