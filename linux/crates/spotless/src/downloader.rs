//! The built-in downloader (Settings: "This device downloads songs"): runs
//! `spotless-worker` as a child process, restarts it with a growing delay
//! when it fails and stops it when the app quits.

use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gtk::glib;
use spotless_core::worker::WorkerInfo;

use crate::config;

pub const WORKER_BIN: &str = "spotless-worker";

const EXIT_USAGE: i32 = 2;
const HEALTHY_RUN: Duration = Duration::from_secs(60);
const MAX_DELAY_SECS: u64 = 60;
const STOP_GRACE: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopAction {
    /// Stop and stay off.
    Off,
    /// Stop, then start a new child against the current root.
    Restart,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DownloaderState {
    Off,
    /// A spawn was requested and its pid has not come back yet.
    Starting {
        failures: u32,
        after_start: Option<StopAction>,
    },
    /// No `spotless-worker` next to the app or on `PATH`.
    Missing,
    Running {
        pid: i32,
        started: Instant,
        failures: u32,
    },
    Stopping {
        pid: i32,
        after: StopAction,
    },
    WaitingRetry {
        retry_id: u64,
        at: Instant,
        failures: u32,
        reason: String,
    },
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StartFailure {
    Missing,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ChildExit {
    pid: i32,
    code: Option<i32>,
    signal: Option<i32>,
    healthy: bool,
    last_line: String,
    retry_id: u64,
    now: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Event {
    SetEnabled(bool),
    SetRoot,
    Stop,
    ChildStarted { pid: i32, started: Instant },
    StartFailed(StartFailure),
    ChildExited(ChildExit),
    RetryTimerFired { retry_id: u64 },
    StopGraceElapsed { pid: i32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Effect {
    Start,
    StopChild { pid: i32 },
    KillChild { pid: i32 },
    ArmRetry { retry_id: u64, at: Instant },
    CancelRetry { retry_id: u64 },
}

type Listener = Rc<dyn Fn()>;

pub struct Downloader {
    me: Weak<Downloader>,
    root: RefCell<PathBuf>,
    state: RefCell<DownloaderState>,
    timer: RefCell<Option<(u64, glib::SourceId)>>,
    next_retry_id: Cell<u64>,
    last_line: Arc<Mutex<String>>,
    listeners: RefCell<Vec<Listener>>,
}

pub fn find_worker() -> Option<PathBuf> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.join(WORKER_BIN)));
    if let Some(p) = beside.filter(|p| is_executable(p)) {
        return Some(p);
    }
    glib::find_program_in_path(WORKER_BIN)
}

fn is_executable(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn prepare_work_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

fn exit_reason(code: Option<i32>, signal: Option<i32>, last_line: &str) -> String {
    let how = match code {
        Some(c) => format!("stopped unexpectedly (exit status {c})"),
        None => format!("stopped unexpectedly (signal {})", signal.unwrap_or(0)),
    };
    if last_line.is_empty() {
        how
    } else {
        format!("{how}; its last message was “{last_line}”")
    }
}

fn retry_delay(failures: u32) -> Duration {
    Duration::from_secs((1u64 << failures.min(6)).min(MAX_DELAY_SECS))
}

fn stop_now(state: DownloaderState, effects: &mut Vec<Effect>) -> DownloaderState {
    use DownloaderState as S;
    match state {
        S::Off | S::Missing | S::Failed(_) => S::Off,
        S::Starting { failures, .. } => S::Starting {
            failures,
            after_start: Some(StopAction::Off),
        },
        S::Running { pid, .. } => {
            effects.push(Effect::StopChild { pid });
            S::Stopping {
                pid,
                after: StopAction::Off,
            }
        }
        S::Stopping { pid, .. } => S::Stopping {
            pid,
            after: StopAction::Off,
        },
        S::WaitingRetry { retry_id, .. } => {
            effects.push(Effect::CancelRetry { retry_id });
            S::Off
        }
    }
}

fn step(state: DownloaderState, event: Event) -> (DownloaderState, Vec<Effect>) {
    use DownloaderState as S;
    use Event as E;
    let mut effects = Vec::new();
    let next = match (state, event) {
        (S::Off, E::SetEnabled(true))
        | (S::Missing, E::SetEnabled(true))
        | (S::Failed(_), E::SetEnabled(true)) => {
            effects.push(Effect::Start);
            S::Starting {
                failures: 0,
                after_start: None,
            }
        }
        (
            S::Starting {
                failures: _,
                after_start,
            },
            E::SetEnabled(true),
        ) => S::Starting {
            failures: 0,
            after_start: if after_start == Some(StopAction::Off) {
                None
            } else {
                after_start
            },
        },
        (S::WaitingRetry { retry_id, .. }, E::SetEnabled(true)) => {
            effects.push(Effect::CancelRetry { retry_id });
            effects.push(Effect::Start);
            S::Starting {
                failures: 0,
                after_start: None,
            }
        }
        (
            S::Running {
                pid,
                started,
                failures: _,
            },
            E::SetEnabled(true),
        ) => S::Running {
            pid,
            started,
            failures: 0,
        },
        (S::Stopping { pid, .. }, E::SetEnabled(true)) => S::Stopping {
            pid,
            after: StopAction::Restart,
        },
        (state, E::SetEnabled(false)) | (state, E::Stop) => stop_now(state, &mut effects),
        (S::Off, E::SetRoot) => S::Off,
        (S::Missing, E::SetRoot) | (S::Failed(_), E::SetRoot) => {
            effects.push(Effect::Start);
            S::Starting {
                failures: 0,
                after_start: None,
            }
        }
        (
            S::Starting {
                failures,
                after_start: Some(StopAction::Off),
            },
            E::SetRoot,
        ) => S::Starting {
            failures,
            after_start: Some(StopAction::Off),
        },
        (S::Starting { failures, .. }, E::SetRoot) => S::Starting {
            failures,
            after_start: Some(StopAction::Restart),
        },
        (S::Running { pid, .. }, E::SetRoot) => {
            effects.push(Effect::StopChild { pid });
            S::Stopping {
                pid,
                after: StopAction::Restart,
            }
        }
        (S::Stopping { pid, after }, E::SetRoot) => S::Stopping { pid, after },
        (S::WaitingRetry { retry_id, .. }, E::SetRoot) => {
            effects.push(Effect::CancelRetry { retry_id });
            effects.push(Effect::Start);
            S::Starting {
                failures: 0,
                after_start: None,
            }
        }
        (
            S::Starting {
                failures,
                after_start,
            },
            E::ChildStarted { pid, started },
        ) => match after_start {
            None => S::Running {
                pid,
                started,
                failures,
            },
            Some(after) => {
                effects.push(Effect::StopChild { pid });
                S::Stopping { pid, after }
            }
        },
        (
            S::Starting {
                after_start: Some(StopAction::Off),
                ..
            },
            E::StartFailed(_),
        ) => S::Off,
        (S::Starting { .. }, E::StartFailed(StartFailure::Missing)) => S::Missing,
        (S::Starting { .. }, E::StartFailed(StartFailure::Failed(message))) => S::Failed(message),
        (S::Running { pid, failures, .. }, E::ChildExited(exit)) if pid == exit.pid => {
            if exit.code == Some(EXIT_USAGE) {
                let detail = if exit.last_line.is_empty() {
                    String::new()
                } else {
                    format!(": “{}”", exit.last_line)
                };
                S::Failed(format!(
                    "The downloader refused to start{detail}. Turn it off and on again after fixing this."
                ))
            } else {
                let failures = if exit.healthy {
                    1
                } else {
                    failures.saturating_add(1)
                };
                let delay = retry_delay(failures);
                let at = exit.now + delay;
                effects.push(Effect::ArmRetry {
                    retry_id: exit.retry_id,
                    at,
                });
                S::WaitingRetry {
                    retry_id: exit.retry_id,
                    at,
                    failures,
                    reason: exit_reason(exit.code, exit.signal, &exit.last_line),
                }
            }
        }
        (S::Stopping { pid, after }, E::ChildExited(exit)) if pid == exit.pid => match after {
            StopAction::Off => S::Off,
            StopAction::Restart => {
                effects.push(Effect::Start);
                S::Starting {
                    failures: 0,
                    after_start: None,
                }
            }
        },
        (
            S::WaitingRetry {
                retry_id, failures, ..
            },
            E::RetryTimerFired { retry_id: fired },
        ) if retry_id == fired => {
            effects.push(Effect::Start);
            S::Starting {
                failures,
                after_start: None,
            }
        }
        (S::Stopping { pid, after }, E::StopGraceElapsed { pid: firing }) if pid == firing => {
            effects.push(Effect::KillChild { pid });
            S::Stopping { pid, after }
        }
        (state, _) => state,
    };
    (next, effects)
}

impl Downloader {
    pub fn new(root: PathBuf, enabled: bool) -> Rc<Self> {
        let d = Rc::new_cyclic(|me| Self {
            me: me.clone(),
            root: RefCell::new(root),
            state: RefCell::new(DownloaderState::Off),
            timer: RefCell::new(None),
            next_retry_id: Cell::new(0),
            last_line: Arc::new(Mutex::new(String::new())),
            listeners: RefCell::new(Vec::new()),
        });
        d.set_enabled(enabled);
        d
    }

    pub fn connect(&self, f: impl Fn() + 'static) {
        self.listeners.borrow_mut().push(Rc::new(f));
    }

    fn notify(&self) {
        let listeners: Vec<Listener> = self.listeners.borrow().clone();
        for l in listeners {
            l();
        }
    }

    fn dispatch(&self, event: Event) {
        let effects = {
            let mut state = self.state.borrow_mut();
            let current = std::mem::replace(&mut *state, DownloaderState::Off);
            let (next, effects) = step(current, event);
            *state = next;
            effects
        };
        for effect in effects {
            self.apply(effect);
        }
        self.notify();
    }

    fn apply(&self, effect: Effect) {
        match effect {
            Effect::Start => self.spawn(),
            Effect::StopChild { pid } => {
                // SAFETY: plain syscall on our own child.
                unsafe { libc::kill(pid, libc::SIGTERM) };
                let weak = self.me.clone();
                glib::timeout_add_local_once(STOP_GRACE, move || {
                    if let Some(d) = weak.upgrade() {
                        d.dispatch(Event::StopGraceElapsed { pid });
                    }
                });
            }
            Effect::KillChild { pid } => {
                // SAFETY: still our unreaped child, so the pid is not reused.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
            Effect::ArmRetry { retry_id, at } => {
                let delay = at.saturating_duration_since(Instant::now());
                let weak = self.me.clone();
                let source = glib::timeout_add_local_once(delay, move || {
                    if let Some(d) = weak.upgrade() {
                        let mut timer = d.timer.borrow_mut();
                        if timer.as_ref().is_some_and(|(id, _)| *id == retry_id) {
                            timer.take();
                        }
                        drop(timer);
                        d.dispatch(Event::RetryTimerFired { retry_id });
                    }
                });
                if let Some((old_id, old_source)) =
                    self.timer.borrow_mut().replace((retry_id, source))
                    && old_id != retry_id
                {
                    old_source.remove();
                }
            }
            Effect::CancelRetry { retry_id } => {
                let mut timer = self.timer.borrow_mut();
                if timer.as_ref().is_some_and(|(id, _)| *id == retry_id)
                    && let Some((_, source)) = timer.take()
                {
                    source.remove();
                }
            }
        }
    }

    pub fn state(&self) -> DownloaderState {
        self.state.borrow().clone()
    }

    pub fn set_enabled(&self, on: bool) {
        self.dispatch(Event::SetEnabled(on));
    }

    pub fn set_root(&self, root: PathBuf) {
        *self.root.borrow_mut() = root;
        self.dispatch(Event::SetRoot);
    }

    fn spawn(&self) {
        let Some(bin) = find_worker() else {
            self.dispatch(Event::StartFailed(StartFailure::Missing));
            return;
        };
        let work_dir = config::worker_dir();
        if let Err(e) = prepare_work_dir(&work_dir) {
            self.dispatch(Event::StartFailed(StartFailure::Failed(format!(
                "Could not create {}: {e}",
                work_dir.display()
            ))));
            return;
        }
        let mut cmd = Command::new(&bin);
        cmd.arg("--library")
            .arg(&*self.root.borrow())
            .arg("--work-dir")
            .arg(&work_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::piped());
        // SAFETY: prctl is async-signal-safe. The worker gets SIGTERM when
        // the app dies without stopping it (crash, SIGKILL).
        unsafe {
            cmd.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                self.dispatch(Event::StartFailed(StartFailure::Failed(format!(
                    "Could not start {}: {e}",
                    bin.display()
                ))));
                return;
            }
        };
        let pid = child.id() as i32;
        if let Some(stderr) = child.stderr.take() {
            let last = self.last_line.clone();
            let _ = std::thread::Builder::new()
                .name("worker-log".into())
                .spawn(move || {
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        eprintln!("{line}");
                        if !line.trim().is_empty() {
                            *last.lock().unwrap() = line;
                        }
                    }
                });
        }
        drop(child);
        self.last_line.lock().unwrap().clear();
        let weak = self.me.clone();
        // The GLib child watch reaps the process, so Child must not wait on it.
        glib::child_watch_add_local(glib::Pid(pid), move |_, status| {
            if let Some(d) = weak.upgrade() {
                d.on_exit(pid, status);
            }
        });
        let started = Instant::now();
        self.dispatch(Event::ChildStarted { pid, started });
    }

    fn on_exit(&self, pid: i32, status: i32) {
        let code = libc::WIFEXITED(status).then(|| libc::WEXITSTATUS(status));
        let signal = code.is_none().then(|| libc::WTERMSIG(status));
        let last_line = self.last_line.lock().unwrap().clone();
        let (matched, healthy) = match &*self.state.borrow() {
            DownloaderState::Running {
                pid: running,
                started,
                ..
            } if *running == pid => (true, started.elapsed() >= HEALTHY_RUN),
            _ => (false, false),
        };
        if matched {
            eprintln!(
                "spotless: {WORKER_BIN} {}",
                exit_reason(code, signal, &last_line)
            );
        }
        let retry_id = {
            let id = self.next_retry_id.get().wrapping_add(1);
            self.next_retry_id.set(id);
            id
        };
        self.dispatch(Event::ChildExited(ChildExit {
            pid,
            code,
            signal,
            healthy,
            last_line,
            retry_id,
            now: Instant::now(),
        }));
    }

    pub fn stop(&self) {
        self.dispatch(Event::Stop);
    }

    pub fn stop_blocking(&self) {
        let pid = match &*self.state.borrow() {
            DownloaderState::Running { pid, .. } | DownloaderState::Stopping { pid, .. } => {
                Some(*pid)
            }
            _ => None,
        };
        self.dispatch(Event::Stop);
        let Some(pid) = pid else { return };
        let deadline = Instant::now() + STOP_GRACE;
        while !exited(pid) {
            if Instant::now() >= deadline {
                eprintln!("spotless: {WORKER_BIN} did not stop in time; killing it");
                // SAFETY: unreaped child, pid not reused.
                unsafe { libc::kill(pid, libc::SIGKILL) };
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn is_on(&self) -> bool {
        match &*self.state.borrow() {
            DownloaderState::Starting { after_start, .. } => *after_start != Some(StopAction::Off),
            DownloaderState::Running { .. } | DownloaderState::WaitingRetry { .. } => true,
            DownloaderState::Stopping { after, .. } => *after == StopAction::Restart,
            DownloaderState::Off | DownloaderState::Missing | DownloaderState::Failed(_) => false,
        }
    }

    pub fn pending_work(&self, done: impl FnOnce(usize) + 'static) {
        if !self.is_on() {
            glib::spawn_future_local(async move { done(0) });
            return;
        }
        let (root, device) = (self.root.borrow().clone(), config::device_name());
        let (tx, rx) = async_channel::bounded(1);
        std::thread::Builder::new()
            .name("pending-requests".into())
            .spawn(move || {
                let _ = tx.send_blocking(pending_requests(&root, &device));
            })
            .expect("spawn pending-requests thread");
        glib::spawn_future_local(async move {
            done(rx.recv().await.unwrap_or(0));
        });
    }

    #[cfg(test)]
    pub fn pretend_running(&self) {
        // No real process has pid i32::MAX, so effects never signal anything.
        *self.state.borrow_mut() = DownloaderState::Running {
            pid: i32::MAX,
            started: Instant::now(),
            failures: 0,
        };
    }
}

fn pending_requests(root: &Path, device: &str) -> usize {
    let n = spotless_core::request::request_ids(root).len();
    if n > 0 && active_worker(root).is_none_or(|w| w.device.as_str() == device) {
        n
    } else {
        0
    }
}

fn exited(pid: i32) -> bool {
    // SAFETY: zeroed siginfo_t is a valid out-parameter for waitid.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointer; WNOWAIT leaves the child reapable.
    let rc = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    // SAFETY: si_pid is set by waitid when a child changed state.
    rc != 0 || unsafe { info.si_pid() } == pid
}

// ---- `.spotless/worker.json` --------------------------------------------

pub use spotless_core::worker::active as active_worker;

fn is_this_device(w: &WorkerInfo) -> bool {
    w.device.as_str() == config::device_name()
}

pub fn summary(root: &Path, state: &DownloaderState) -> (String, bool) {
    let active = active_worker(root);
    let mut text = match &active {
        Some(w) if is_this_device(w) => {
            format!("Downloads are handled by this device ({}).", w.device)
        }
        Some(w) => format!("Downloads are handled by {}.", w.device),
        None => "No device is downloading right now.".to_owned(),
    };
    let extra = match (state, &active) {
        (DownloaderState::Off, None) => Some((
            "Requests wait until a device runs the downloader; turn on “This device downloads songs” in Settings to download here.".to_owned(),
            false,
        )),
        (DownloaderState::Off, Some(_)) => None,
        (
            DownloaderState::Running { .. }
            | DownloaderState::Starting { .. }
            | DownloaderState::Stopping { .. },
            Some(w),
        ) if is_this_device(w) => None,
        (
            DownloaderState::Running { .. }
            | DownloaderState::Starting { .. }
            | DownloaderState::Stopping { .. },
            Some(w),
        ) => Some((format!("The downloader on this device waits and takes over if {} stops.", w.device), false)),
        (
            DownloaderState::Running { .. }
            | DownloaderState::Starting { .. }
            | DownloaderState::Stopping { .. },
            None,
        ) => Some(("The downloader is starting on this device.".to_owned(), false)),
        (DownloaderState::Missing, _) => Some((
            format!("The downloader program ({WORKER_BIN}) is not installed: it was not found next to Spotless or on PATH."),
            true,
        )),
        (DownloaderState::WaitingRetry { at, reason, .. }, _) => {
            let secs = at.saturating_duration_since(Instant::now()).as_secs().max(1);
            Some((format!("The downloader {reason}. Restarting in {secs} s."), true))
        }
        (DownloaderState::Failed(e), _) => Some((e.clone(), true)),
    };
    let mut error = false;
    if let Some((t, e)) = extra {
        text.push(' ');
        text.push_str(&t);
        error = e;
    }
    (text, error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_dir_is_private() {
        let dir = std::env::temp_dir()
            .join(format!("spotless-workdir-test-{}", std::process::id()))
            .join("worker");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        prepare_work_dir(&dir).unwrap();
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    /// Re-enabling while a root change has a stop in flight must not leave
    /// the downloader enabled but parked in Off with no child or retry.
    #[test]
    fn reenabling_while_a_stop_is_in_flight_does_not_stick_off() {
        let root = std::env::temp_dir().join(format!("spotless-reenable-{}", std::process::id()));
        let d = Downloader::new(root.clone(), false);
        *d.state.borrow_mut() = DownloaderState::Running {
            pid: i32::MAX,
            started: Instant::now(),
            failures: 0,
        };
        d.set_root(root.join("moved"));
        d.set_enabled(false);
        d.set_enabled(true);
        d.on_exit(i32::MAX, 0);
        assert!(
            !matches!(*d.state.borrow(), DownloaderState::Off),
            "enabled downloader parked in Off after re-enabling while stopping"
        );
    }

    /// stop() while a retry timer is armed must clear the waiting state and
    /// remove the timer it cancels, not leave either armed forever.
    #[test]
    fn stop_during_retry_clears_the_restarting_state() {
        let root = std::env::temp_dir().join(format!("spotless-stop-retry-{}", std::process::id()));
        let d = Downloader::new(root, false);
        let id = glib::timeout_add_local_once(Duration::from_secs(60), || {});
        d.timer.replace(Some((7, id)));
        *d.state.borrow_mut() = DownloaderState::WaitingRetry {
            retry_id: 7,
            at: Instant::now() + Duration::from_secs(60),
            failures: 1,
            reason: "stopped unexpectedly".into(),
        };
        d.stop();
        assert!(
            matches!(*d.state.borrow(), DownloaderState::Off),
            "stop() left the downloader waiting in {:?}",
            d.state()
        );
        assert!(
            d.timer.borrow().is_none(),
            "stop() left the retry timer armed"
        );
    }

    #[test]
    fn start_failures_do_not_leave_a_cancelled_start_running() {
        let (state, effects) = step(
            DownloaderState::Starting {
                failures: 0,
                after_start: None,
            },
            Event::StartFailed(StartFailure::Missing),
        );
        assert_eq!((state, effects), (DownloaderState::Missing, Vec::new()));
        let (state, _) = step(
            DownloaderState::Starting {
                failures: 0,
                after_start: None,
            },
            Event::StartFailed(StartFailure::Failed("no work dir".into())),
        );
        assert_eq!(state, DownloaderState::Failed("no work dir".into()));
        let (state, _) = step(
            DownloaderState::Starting {
                failures: 0,
                after_start: Some(StopAction::Off),
            },
            Event::StartFailed(StartFailure::Failed("no work dir".into())),
        );
        assert_eq!(state, DownloaderState::Off);
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }

        fn bool(&mut self) -> bool {
            self.next() & 1 == 1
        }
    }

    /// The controller's side of the reducer: one live child pid and one armed
    /// retry timer, changed only by the effects the reducer returns.
    struct Model {
        state: DownloaderState,
        live: Option<i32>,
        timer: Option<u64>,
        next_pid: i32,
        next_retry: u64,
    }

    impl Model {
        fn new() -> Self {
            Self {
                state: DownloaderState::Off,
                live: None,
                timer: None,
                next_pid: 1000,
                next_retry: 0,
            }
        }

        fn apply(&mut self, effects: Vec<Effect>) {
            for effect in effects {
                match effect {
                    Effect::Start => {
                        assert!(self.live.is_none(), "spawn while a child is already live");
                        self.next_pid += 1;
                        let pid = self.next_pid;
                        self.live = Some(pid);
                        let (next, more) = step(
                            self.state.clone(),
                            Event::ChildStarted {
                                pid,
                                started: Instant::now(),
                            },
                        );
                        self.state = next;
                        self.apply(more);
                    }
                    Effect::StopChild { pid } => {
                        assert_eq!(
                            self.live,
                            Some(pid),
                            "StopChild names a child that is not live"
                        );
                    }
                    Effect::KillChild { pid } => {
                        assert_eq!(
                            self.live,
                            Some(pid),
                            "KillChild names a child that is not live"
                        );
                    }
                    Effect::ArmRetry { retry_id, .. } => {
                        assert!(self.timer.is_none(), "two retry timers armed at once");
                        self.timer = Some(retry_id);
                    }
                    Effect::CancelRetry { retry_id } => {
                        assert_eq!(
                            self.timer,
                            Some(retry_id),
                            "cancelling a timer that is not armed"
                        );
                        self.timer = None;
                    }
                }
            }
        }

        fn send(&mut self, event: Event) {
            let (next, effects) = step(self.state.clone(), event);
            self.state = next;
            self.apply(effects);
            self.check();
        }

        fn check(&self) {
            assert!(
                !matches!(self.state, DownloaderState::Starting { .. }),
                "the reducer settled in a starting state: {:?}",
                self.state
            );
            match &self.state {
                DownloaderState::Running { pid, .. } | DownloaderState::Stopping { pid, .. } => {
                    assert_eq!(
                        self.live,
                        Some(*pid),
                        "state tracks a child that is not live"
                    );
                }
                DownloaderState::WaitingRetry { retry_id, .. } => {
                    assert_eq!(
                        self.timer,
                        Some(*retry_id),
                        "waiting with no matching retry timer"
                    );
                }
                DownloaderState::Off | DownloaderState::Missing | DownloaderState::Failed(_) => {
                    assert!(self.live.is_none(), "child leaked outside Running/Stopping");
                    assert!(
                        self.timer.is_none(),
                        "retry timer leaked outside WaitingRetry"
                    );
                }
                DownloaderState::Starting { .. } => unreachable!(),
            }
        }

        fn exit_child(&mut self, pid: i32, code: Option<i32>, healthy: bool) {
            if self.live == Some(pid) {
                self.live = None;
            }
            self.next_retry += 1;
            let retry_id = self.next_retry;
            self.send(Event::ChildExited(ChildExit {
                pid,
                code,
                signal: None,
                healthy,
                last_line: String::new(),
                retry_id,
                now: Instant::now(),
            }));
        }

        fn fire_retry(&mut self, retry_id: u64) {
            if self.timer == Some(retry_id) {
                self.timer = None;
            }
            self.send(Event::RetryTimerFired { retry_id });
        }
    }

    #[test]
    fn random_event_sequences_leave_no_stuck_state_or_leaked_resource() {
        for seed in 1..=3000u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let mut model = Model::new();
            for _ in 0..120 {
                match rng.below(12) {
                    0..=3 => {
                        let on = rng.bool();
                        model.send(Event::SetEnabled(on));
                    }
                    4..=5 => model.send(Event::SetRoot),
                    6 => model.send(Event::Stop),
                    7..=9 => match model.live {
                        Some(pid) => {
                            let code = match rng.below(6) {
                                0 => None,
                                1 => Some(EXIT_USAGE),
                                _ => Some(rng.below(4) as i32),
                            };
                            model.exit_child(pid, code, rng.bool());
                        }
                        None => {
                            model.exit_child(rng.below(100_000) as i32 + 10_000, Some(1), false)
                        }
                    },
                    10 => match model.timer {
                        Some(retry_id) => model.fire_retry(retry_id),
                        None => model.fire_retry(rng.next()),
                    },
                    _ => {
                        if let DownloaderState::Stopping { pid, .. } = model.state.clone() {
                            model.send(Event::StopGraceElapsed { pid });
                        }
                    }
                }
            }
        }
    }

    /// Pending requests are counted by file name: one this device cannot
    /// read (or parse) still waits for the worker, and nothing is read.
    #[test]
    fn pending_requests_are_counted_by_name() {
        let root = std::env::temp_dir().join(format!("spotless-pending-{}", std::process::id()));
        let dir = spotless_core::request::requests_dir(&root);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..3 {
            let path = dir.join(format!("{}-0000000{i}.json", 1_700_000_000_000u64 + i));
            std::fs::write(&path, b"{not json").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        assert_eq!(pending_requests(&root, "this"), 3);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
