use qtbridge::{QThreadHandle, QmlObject};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::process::CommandExt;
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::Library;
use super::entry::Entry;
use super::runner::{host_command, sandboxed, sync_theme};

pub(crate) fn cancel(library: &mut Library) {
    let pgid = library.running_pgid.load(Ordering::SeqCst);
    if pgid <= 0 {
        return;
    }
    library.append_log("cancelled");
    unsafe {
        libc::kill(-pgid, libc::SIGTERM);
    }
}

impl Library {
    pub(crate) fn spawn(
        &mut self,
        program: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
        status: String,
    ) {
        if self.busy {
            self.append_log("busy: another run is still in progress");
            return;
        }
        self.set_busy(true);
        self.set_status(status);
        self.append_log(&command_line(&program, &args, &env));

        let thread = Arc::new(self.get_thread_handle());
        let pgid = Arc::clone(&self.running_pgid);
        std::thread::spawn(move || {
            let mut child = match start(&program, &args, &env) {
                Ok(child) => child,
                Err(e) => {
                    let msg = format!("failed to start {program}: {e}");
                    thread.invoke_mut(move |library| {
                        library.append_log(&msg);
                        library.set_busy(false);
                        library.set_status(String::new());
                    });
                    return;
                }
            };
            pgid.store(child.id() as i32, Ordering::SeqCst);
            let code = wait_logging(&mut child, &thread);
            pgid.store(0, Ordering::SeqCst);
            thread.invoke_mut(move |library| {
                library.append_log(&format!("exit {code}"));
                library.set_busy(false);
                library.set_status(String::new());
                library.finish_install(code);
            });
        });
    }

    /// launch an already-installed program without holding the shared "busy"
    pub(crate) fn spawn_detached(
        &mut self,
        args: Vec<String>,
        env: Vec<(String, String)>,
        label: String,
        theme_for: Option<Entry>,
    ) {
        self.append_log(&command_line("umu-run", &args, &env));

        let thread = Arc::new(self.get_thread_handle());
        std::thread::spawn(move || {
            if let Some(entry) = &theme_for {
                sync_theme(entry);
            }
            let mut child = match start("umu-run", &args, &env) {
                Ok(child) => child,
                Err(e) => {
                    let msg = format!("failed to start {label}: {e}");
                    thread.invoke_mut(move |library| library.append_log(&msg));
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

fn command_line(program: &str, args: &[String], env: &[(String, String)]) -> String {
    let words: Vec<String> = env
        .iter()
        .map(|(k, v)| format!("{k}={}", shell_words::quote(v)))
        .chain([shell_words::join([program].into_iter().chain(args.iter().map(String::as_str)))])
        .collect();
    format!("$ {}", words.join(" "))
}

fn start(program: &str, args: &[String], env: &[(String, String)]) -> std::io::Result<Child> {
    let mut cmd = host_command(program);
    if sandboxed() {
        for (key, value) in env {
            cmd.arg(format!("--env={key}={value}"));
        }
    } else {
        cmd.envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    }
    cmd.process_group(0)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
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
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                thread.invoke_mut(move |library| library.append_log(&line));
            }
        });
    }
    child.wait().ok().and_then(|s| s.code()).unwrap_or(-1)
}
