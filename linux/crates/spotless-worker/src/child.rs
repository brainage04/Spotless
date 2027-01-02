use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

pub enum Stream {
    Out,
    Err,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    Cancelled,
    Interrupted,
    Limit(String),
}

pub enum End {
    Exited(ExitStatus),
    Stopped(Stop),
}

pub struct Outcome {
    pub end: End,
    pub stderr_tail: Vec<String>,
}

impl Outcome {
    pub fn error_message(&self) -> String {
        if let End::Stopped(Stop::Limit(why)) = &self.end {
            return why.clone();
        }
        let line = self
            .stderr_tail
            .iter()
            .rev()
            .find(|l| l.contains("ERROR"))
            .or_else(|| self.stderr_tail.iter().rev().find(|l| !l.trim().is_empty()));
        match line {
            Some(l) => {
                let l = l.trim();
                let l = l.strip_prefix("ERROR:").unwrap_or(l).trim();
                let l = l.split(" (caused by ").next().unwrap_or(l);
                l.to_owned()
            }
            None => match &self.end {
                End::Exited(s) => format!("downloader exited with {s}"),
                End::Stopped(_) => "stopped".to_owned(),
            },
        }
    }
}

fn pump(
    stream: impl Read + Send + 'static,
    kind: fn(String) -> (Stream, String),
    tx: mpsc::Sender<(Stream, String)>,
) -> io::Result<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("child-output".into())
        .spawn(move || {
            let mut reader = BufReader::new(stream);
            loop {
                let mut line = Vec::new();
                match reader.by_ref().take(64 * 1024).read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let line = String::from_utf8_lossy(&line)
                    .trim_end_matches(['\r', '\n'])
                    .to_owned();
                if tx.send(kind(line)).is_err() {
                    break;
                }
            }
        })
}

fn signal_group(pid: u32, signal: i32) {
    // SAFETY: kill(2) on a process group we created; no memory is touched.
    unsafe {
        libc::kill(-(pid as i32), signal);
    }
}

// Keep the leader's PID reserved until the last group signal. try_wait would reap
// it first, leaving a window in which the OS could reuse the process group ID.
fn exited_without_reaping(pid: u32) -> io::Result<bool> {
    // SAFETY: siginfo_t accepts all-zero initialization and waitid fills it on exit.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: info is writable and pid is the child we own.
    let rc = unsafe {
        libc::waitid(
            libc::P_PID,
            pid,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if rc == 0 {
        // SAFETY: WEXITED selects the child-status fields, zero if still running.
        return Ok(unsafe { info.si_pid() } != 0);
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::Interrupted {
        return Ok(false);
    }
    Err(error)
}

pub fn run(
    cmd: &mut Command,
    timeout: Duration,
    mut on_line: impl FnMut(Stream, &str),
    mut check: impl FnMut() -> Option<Stop>,
) -> io::Result<Outcome> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let started = Instant::now();
    let mut child = cmd.spawn()?;
    let pid = child.id();
    let (tx, rx) = mpsc::channel();
    let mut pumps = Vec::new();
    match pump(
        child.stdout.take().expect("piped stdout"),
        |l| (Stream::Out, l),
        tx.clone(),
    ) {
        Ok(handle) => pumps.push(handle),
        Err(e) => {
            signal_group(pid, libc::SIGKILL);
            let _ = child.wait();
            return Err(e);
        }
    }
    match pump(
        child.stderr.take().expect("piped stderr"),
        |l| (Stream::Err, l),
        tx,
    ) {
        Ok(handle) => pumps.push(handle),
        Err(e) => {
            signal_group(pid, libc::SIGKILL);
            let _ = child.wait();
            for handle in pumps.drain(..) {
                let _ = handle.join();
            }
            return Err(e);
        }
    }

    let mut tail: Vec<String> = Vec::new();
    let mut last_check = Instant::now();
    let mut stopped: Option<Stop> = None;
    let mut kill_at: Option<Instant> = None;
    let mut output_open = true;
    let mut exited = false;
    while output_open || !exited {
        if output_open {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok((stream, line)) => {
                    if let Stream::Err = stream {
                        if tail.len() == 20 {
                            tail.remove(0);
                        }
                        tail.push(line.clone());
                    }
                    on_line(stream, &line);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => output_open = false,
            }
        } else {
            thread::sleep(Duration::from_millis(50));
        }
        if exited {
            continue;
        }
        match exited_without_reaping(pid) {
            Ok(true) => {
                exited = true;
                // Helpers may still hold the output pipes open after their parent exited.
                signal_group(pid, libc::SIGKILL);
                continue;
            }
            Ok(false) => {}
            Err(e) => {
                if e.raw_os_error() != Some(libc::ECHILD) {
                    signal_group(pid, libc::SIGKILL);
                    let _ = child.wait();
                }
                return Err(e);
            }
        }
        if stopped.is_none() && last_check.elapsed() >= Duration::from_millis(500) {
            last_check = Instant::now();
            let reason = check().or_else(|| {
                (started.elapsed() >= timeout).then(|| {
                    Stop::Limit(format!(
                        "Took longer than {}",
                        humantime::format_duration(timeout)
                    ))
                })
            });
            if let Some(reason) = reason {
                stopped = Some(reason);
                signal_group(pid, libc::SIGTERM);
                kill_at = Some(Instant::now() + Duration::from_secs(5));
            }
        }
        if let Some(at) = kill_at
            && Instant::now() >= at
        {
            signal_group(pid, libc::SIGKILL);
            kill_at = None;
        }
    }
    let status = child.wait()?;
    for handle in pumps {
        let _ = handle.join();
    }
    Ok(Outcome {
        end: match stopped {
            Some(s) => End::Stopped(s),
            None => End::Exited(status),
        },
        stderr_tail: tail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn times_out_and_kills_the_group() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30 & sleep 30; echo never"]);
        let start = Instant::now();
        let mut lines = Vec::new();
        let out = run(
            &mut cmd,
            Duration::from_secs(1),
            |_, l| lines.push(l.to_owned()),
            || None,
        )
        .unwrap();
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(matches!(out.end, End::Stopped(Stop::Limit(_))));
        assert!(out.error_message().starts_with("Took longer than"));
        assert!(lines.is_empty());
    }

    #[test]
    fn check_stops_the_run() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo hi; exec sleep 30"]);
        let mut n = 0;
        let out = run(
            &mut cmd,
            Duration::from_secs(60),
            |_, _| {},
            || {
                n += 1;
                (n > 1).then_some(Stop::Cancelled)
            },
        )
        .unwrap();
        assert!(matches!(out.end, End::Stopped(Stop::Cancelled)));
    }

    /// A child that closes stdout and stderr early still gets its time limit.
    #[test]
    fn times_out_after_output_is_closed() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "exec 1>&- 2>&-; sleep 30"]);
        let start = Instant::now();
        let out = run(&mut cmd, Duration::from_secs(1), |_, _| {}, || None).unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "{:?}",
            start.elapsed()
        );
        assert!(matches!(out.end, End::Stopped(Stop::Limit(_))));
    }

    /// ... and can still be cancelled.
    #[test]
    fn cancels_after_output_is_closed() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "exec 1>&- 2>&-; sleep 30"]);
        let start = Instant::now();
        let out = run(
            &mut cmd,
            Duration::from_secs(60),
            |_, _| {},
            || (start.elapsed() > Duration::from_millis(800)).then_some(Stop::Cancelled),
        )
        .unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "{:?}",
            start.elapsed()
        );
        assert!(matches!(out.end, End::Stopped(Stop::Cancelled)));
    }

    /// SIGTERM is ignored: SIGKILL follows 5 s later.
    #[test]
    fn escalates_to_sigkill() {
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "trap '' TERM; exec 1>&- 2>&-; while :; do sleep 1; done",
        ]);
        let start = Instant::now();
        let out = run(&mut cmd, Duration::from_secs(1), |_, _| {}, || None).unwrap();
        let took = start.elapsed();
        assert!(
            took >= Duration::from_secs(5) && took < Duration::from_secs(10),
            "{took:?}"
        );
        assert!(matches!(out.end, End::Stopped(Stop::Limit(_))));
    }

    #[test]
    fn reports_exit_and_error_lines() {
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "echo 'ERROR: [youtube] x: Video unavailable (caused by Foo)' >&2; exit 1",
        ]);
        let out = run(&mut cmd, Duration::from_secs(60), |_, _| {}, || None).unwrap();
        assert!(matches!(out.end, End::Exited(s) if !s.success()));
        assert_eq!(out.error_message(), "[youtube] x: Video unavailable");
    }

    fn process_alive(pid: i32) -> bool {
        // SAFETY: signal 0 checks for existence without sending a signal.
        if unsafe { libc::kill(pid, 0) } != 0 {
            return false;
        }
        match fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => stat
                .rsplit_once(')')
                .and_then(|(_, rest)| rest.split_whitespace().next())
                .is_some_and(|state| state != "Z"),
            Err(_) => false,
        }
    }

    fn wait_until_dead(pid: i32) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            if !process_alive(pid) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        !process_alive(pid)
    }

    /// A child that exits leaves no process behind in its group, even one
    /// that closed the inherited output pipes.
    #[test]
    fn a_successful_child_takes_its_process_group_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "sleep 10 >/dev/null 2>&1 & echo $! > \"$1\"; exit 0",
            "sh",
            pidfile.to_str().unwrap(),
        ]);
        let out = run(&mut cmd, Duration::from_secs(30), |_, _| {}, || None).unwrap();
        assert!(matches!(out.end, End::Exited(s) if s.success()));
        let pid: i32 = fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(
            wait_until_dead(pid),
            "a background process outlived the child"
        );
    }

    /// A grandchild that inherited stdout/stderr must not turn a successful
    /// child into a timeout or keep the call waiting for its own timeout.
    #[test]
    fn a_grandchild_holding_the_pipes_is_killed_on_exit() {
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pid");
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "sleep 10 & echo $! > \"$1\"; exit 0",
            "sh",
            pidfile.to_str().unwrap(),
        ]);
        let start = Instant::now();
        let out = run(&mut cmd, Duration::from_secs(2), |_, _| {}, || None).unwrap();
        assert!(matches!(out.end, End::Exited(s) if s.success()));
        assert!(
            start.elapsed() < Duration::from_millis(1500),
            "{:?}",
            start.elapsed()
        );
        let pid: i32 = fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(
            wait_until_dead(pid),
            "the grandchild holding the pipes outlived the child"
        );
    }
}
