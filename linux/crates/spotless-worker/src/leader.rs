//! One downloader per library (contract: "One downloader per library").
//!
//! The active worker rewrites `.spotless/worker.json` every minute. A worker
//! that finds another worker's heartbeat younger than three minutes stays
//! idle and checks again on every poll; it takes over once that heartbeat
//! goes stale (or at once when the other worker runs on this machine, in the
//! same process-id namespace, and its process is gone). An active worker that finds someone else's fresh
//! heartbeat in the file (two workers started at once, and Syncthing kept
//! the other's write) stops after handing its current request back to the
//! queue.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use spotless_core::worker::{self, HEARTBEAT_INTERVAL, WorkerInfo};

use crate::{config, log, signals};

/// Set while a worker that was downloading has lost the downloader role to
/// another one; running downloads poll it (`job::Job::stop_reason`) and hand
/// their request back. One per `Leader`, not per process: tests run several
/// leaders in one process, and a process-wide flag let one leader's takeover
/// clear another's loss.
#[derive(Clone, Default)]
pub struct Lost(Arc<AtomicBool>);

impl Lost {
    /// Whether the worker lost the downloader role while working.
    pub fn get(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub(crate) fn set(&self, lost: bool) {
        self.0.store(lost, Ordering::SeqCst);
    }
}

struct State {
    root: PathBuf,
    me: WorkerInfo,
    active: bool,
    last_beat: Option<Instant>,
    waiting_for: Option<String>,
    lost: Lost,
}

#[derive(Clone)]
pub struct Leader(Arc<Mutex<State>>);

fn pid_alive(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 || pid == std::process::id() {
        return false;
    }
    // SAFETY: signal 0 only checks that the process exists.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn random_instance() -> String {
    format!("{:016x}", fastrand::u64(..))
}

impl State {
    fn is_me(&self, other: &WorkerInfo) -> bool {
        other.instance == self.me.instance
    }

    fn blocks(&self, other: &WorkerInfo) -> bool {
        if self.is_me(other) || !other.is_fresh() {
            return false;
        }
        // Another worker on this machine whose process is gone has crashed.
        // Device names are not unique, so only the machine id counts.
        other.machine != self.me.machine || pid_alive(other.pid)
    }

    fn write_beat(&mut self) {
        self.me.heartbeat_at = spotless_core::now_rfc3339().into();
        if let Err(e) = worker::write(&self.root, &self.me) {
            log!("writing worker.json: {e}");
        }
        self.last_beat = Some(Instant::now());
    }

    /// Stop being the active downloader if the file now holds another
    /// worker's fresh heartbeat. Returns whether this worker yielded.
    fn yield_to_other(&mut self) -> bool {
        if let Some(other) = worker::read(&self.root)
            && self.blocks(&other)
        {
            log!(
                "{} ({}) is now the downloader; stopping downloads here",
                other.device,
                other.instance
            );
            self.active = false;
            self.waiting_for = Some(other.device.to_string());
            self.lost.set(true);
            true
        } else {
            false
        }
    }

    fn beat(&mut self) {
        if !self.yield_to_other() {
            self.write_beat();
        }
    }
}

impl Leader {
    pub fn new(root: &Path, device: String, machine: String) -> Self {
        let me = WorkerInfo {
            version: 1,
            device: device.into(),
            machine: machine.into(),
            instance: random_instance().into(),
            pid: std::process::id(),
            worker_version: config::VERSION.into(),
            heartbeat_at: Default::default(),
        };
        let leader = Self(Arc::new(Mutex::new(State {
            root: root.to_path_buf(),
            me,
            active: false,
            last_beat: None,
            waiting_for: None,
            lost: Lost::default(),
        })));
        let state = Arc::downgrade(&leader.0);
        thread::Builder::new()
            .name("heartbeat".into())
            .spawn(move || {
                while !signals::stop_requested() {
                    signals::sleep(Duration::from_secs(5));
                    let Some(state) = state.upgrade() else {
                        break;
                    };
                    Self(state).tick();
                }
            })
            .expect("spawning the heartbeat thread");
        leader
    }

    fn tick(&self) {
        let mut s = self.lock();
        if signals::stop_requested() || !s.active {
            return;
        }
        if s.last_beat
            .is_none_or(|t| t.elapsed() >= HEARTBEAT_INTERVAL)
        {
            s.beat();
        } else {
            s.yield_to_other();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// This worker's lost-the-role flag, for the downloads to poll.
    pub fn lost(&self) -> Lost {
        self.lock().lost.clone()
    }

    /// Whether this worker may process requests now; takes over the role when
    /// no other worker holds it.
    pub fn may_work(&self) -> bool {
        let mut s = self.lock();
        if s.active {
            return !s.yield_to_other();
        }
        if let Some(other) = worker::read(&s.root)
            && s.blocks(&other)
        {
            if s.waiting_for.as_deref() != Some(other.device.as_str()) {
                log!("downloads are handled by {}; waiting", other.device);
                s.waiting_for = Some(other.device.to_string());
            }
            return false;
        }
        log!("this worker ({}) is now the downloader", s.me.device);
        s.active = true;
        s.waiting_for = None;
        s.lost.set(false);
        s.write_beat();
        true
    }

    pub fn release(&self) {
        let mut s = self.lock();
        s.active = false;
        if worker::read(&s.root).is_some_and(|w| s.is_me(&w)) {
            let _ = worker::remove(&s.root);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn other(device: &str, pid: u32, at: String) -> WorkerInfo {
        other_on(device, "machine-b", pid, at)
    }

    fn other_on(device: &str, machine: &str, pid: u32, at: String) -> WorkerInfo {
        WorkerInfo {
            version: 1,
            device: device.into(),
            machine: machine.into(),
            instance: "other".into(),
            pid,
            worker_version: "0".into(),
            heartbeat_at: at.into(),
        }
    }

    #[test]
    fn defers_to_a_fresh_worker_and_takes_over_stale_or_dead_ones() {
        let lib = tempfile::tempdir().unwrap();
        let root = lib.path();
        let leader = Leader::new(root, "pc".into(), "machine-a".into());

        worker::write(root, &other("laptop", 1, spotless_core::now_rfc3339())).unwrap();
        assert!(!leader.may_work());
        // A stale heartbeat (an hour old) is taken over.
        worker::write(root, &other("laptop", 1, "2020-01-01T00:00:00Z".into())).unwrap();
        assert!(leader.may_work());
        assert_eq!(worker::read(root).unwrap().device, "pc");

        // Another device's beat appearing while active makes this one yield.
        worker::write(root, &other("laptop", 1, spotless_core::now_rfc3339())).unwrap();
        leader.lock().beat();
        assert!(leader.lost().get());
        assert!(!leader.may_work());

        // Same machine, process gone: taken over at once.
        let dead = 0x3fff_fff0; // above any pid_max
        worker::write(
            root,
            &other_on("pc", "machine-a", dead, spotless_core::now_rfc3339()),
        )
        .unwrap();
        assert!(leader.may_work());
        assert!(!leader.lost().get());
        leader.release();
        assert!(worker::read(root).is_none());
    }

    /// Two machines that share a device name: a fresh heartbeat whose pid
    /// does not exist here belongs to the other machine and is honoured.
    #[test]
    fn same_device_name_on_another_machine_blocks() {
        let lib = tempfile::tempdir().unwrap();
        let root = lib.path();
        let leader = Leader::new(root, "fedora".into(), "machine-a".into());
        let dead = 0x3fff_fff0;
        worker::write(
            root,
            &other_on("fedora", "machine-b", dead, spotless_core::now_rfc3339()),
        )
        .unwrap();
        assert!(!leader.may_work());
    }

    #[test]
    fn dropping_the_last_leader_releases_its_heartbeat_state() {
        let lib = tempfile::tempdir().unwrap();
        let leader = Leader::new(lib.path(), "pc".into(), "machine-a".into());
        let state = Arc::downgrade(&leader.0);
        drop(leader);
        assert!(state.upgrade().is_none());
    }

    /// Review item 9: after `release` the heartbeat thread writes nothing.
    #[test]
    fn no_heartbeat_after_release() {
        let lib = tempfile::tempdir().unwrap();
        let root = lib.path();
        let leader = Leader::new(root, "pc".into(), "machine-a".into());
        assert!(leader.may_work());
        leader.release();
        assert!(worker::read(root).is_none());
        leader.lock().last_beat = None;
        leader.tick();
        assert!(worker::read(root).is_none());
    }

    /// While active, another worker's fresh heartbeat in the file means this
    /// worker must not process another request, even between heartbeat writes.
    #[test]
    fn active_worker_yields_to_a_fresh_heartbeat() {
        let lib = tempfile::tempdir().unwrap();
        let root = lib.path();
        let leader = Leader::new(root, "pc".into(), "machine-a".into());
        assert!(leader.may_work());
        worker::write(root, &other("laptop", 1, spotless_core::now_rfc3339())).unwrap();
        assert!(!leader.may_work());
        assert!(leader.lost().get());
        assert_eq!(worker::read(root).unwrap().device, "laptop");
    }

    /// The heartbeat thread notices a competing heartbeat on its next tick,
    /// not only when the 60-second rewrite is due.
    #[test]
    fn heartbeat_thread_notices_another_worker_before_rewriting() {
        let lib = tempfile::tempdir().unwrap();
        let root = lib.path();
        let leader = Leader::new(root, "pc".into(), "machine-a".into());
        assert!(leader.may_work());
        worker::write(root, &other("laptop", 1, spotless_core::now_rfc3339())).unwrap();
        leader.tick();
        assert!(leader.lost().get());
        assert!(!leader.may_work());
        assert_eq!(worker::read(root).unwrap().device, "laptop");
    }

    /// The lost flag was one process-wide static, so another leader taking
    /// over (here `b`, as `no_heartbeat_after_release` does in parallel with
    /// `defers_to_a_fresh_worker_and_takes_over_stale_or_dead_ones`) cleared
    /// the loss of `a` between its yielding and the check. Each leader keeps
    /// its own.
    #[test]
    fn one_leaders_takeover_does_not_clear_anothers_loss() {
        let lib_a = tempfile::tempdir().unwrap();
        let lib_b = tempfile::tempdir().unwrap();
        let a = Leader::new(lib_a.path(), "pc".into(), "machine-a".into());
        let b = Leader::new(lib_b.path(), "pc".into(), "machine-a".into());
        let a_lost = a.lost();
        assert!(a.may_work());
        worker::write(
            lib_a.path(),
            &other("laptop", 1, spotless_core::now_rfc3339()),
        )
        .unwrap();
        a.lock().beat();
        assert!(a_lost.get());
        assert!(b.may_work());
        assert!(a_lost.get(), "b's takeover cleared a's loss");
        assert!(!b.lost().get());
    }
}
