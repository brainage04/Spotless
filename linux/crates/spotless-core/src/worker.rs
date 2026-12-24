//! `.spotless/worker.json`: which device downloads for the library
//! (contract: "One downloader per library").

use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::STATE_DIR;
use crate::bounded::Bounded;
use crate::bounded_struct;
use crate::fsx::Dir;
use crate::limits::{MAX_DEVICE_BYTES, MAX_TIMESTAMP_BYTES, MAX_WORKER_ID_BYTES};

pub const FILE_NAME: &str = "worker.json";
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(60);
pub const FRESH_FOR: Duration = Duration::from_secs(180);

pub type WorkerId = Bounded<MAX_WORKER_ID_BYTES>;

bounded_struct! {
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct WorkerInfo {
        pub version: u32,
        pub device: Bounded<MAX_DEVICE_BYTES>,
        /// Hashed id of the machine and its process-id namespace. Only a worker
        /// with the same `machine` may treat this heartbeat as stale because
        /// `pid` no longer exists.
        pub machine: WorkerId,
        /// Random per-process id, telling two workers on one device apart.
        pub instance: WorkerId,
        /// Process id of that worker on `device`.
        pub pid: u32,
        /// `spotless-worker --version` of that worker.
        pub worker_version: WorkerId,
        pub heartbeat_at: Bounded<MAX_TIMESTAMP_BYTES>,
    }
}

impl WorkerInfo {
    pub fn is_fresh(&self) -> bool {
        self.is_fresh_at(SystemTime::now())
    }

    pub fn is_fresh_at(&self, now: SystemTime) -> bool {
        let Ok(at) = humantime::parse_rfc3339_weak(&self.heartbeat_at) else {
            return false;
        };
        match now.duration_since(at) {
            Ok(age) => age < FRESH_FOR,
            Err(ahead) => ahead.duration() < FRESH_FOR,
        }
    }
}

fn open_dir(root: &Path, create: bool) -> io::Result<Dir> {
    Dir::open(root)?.sub(STATE_DIR, create)
}

pub fn read(root: &Path) -> Option<WorkerInfo> {
    let bytes = open_dir(root, false)
        .ok()?
        .read(FILE_NAME, crate::limits::MAX_JSON_BYTES)
        .ok()?;
    parse(&bytes)
}

pub fn parse(bytes: &[u8]) -> Option<WorkerInfo> {
    serde_json::from_slice(bytes).ok()
}

pub fn active(root: &Path) -> Option<WorkerInfo> {
    read(root).filter(WorkerInfo::is_fresh)
}

pub fn write(root: &Path, info: &WorkerInfo) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(info).map_err(io::Error::other)?;
    open_dir(root, true)?.write_atomic(FILE_NAME, &json)
}

pub fn remove(root: &Path) -> io::Result<()> {
    open_dir(root, false)?.remove_file(FILE_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(at: &str) -> WorkerInfo {
        WorkerInfo {
            version: 1,
            device: "pc".into(),
            machine: "m".into(),
            instance: "abc".into(),
            pid: 7,
            worker_version: "0.1.0".into(),
            heartbeat_at: at.into(),
        }
    }

    #[test]
    fn freshness() {
        let now = humantime::parse_rfc3339("2026-10-06T05:10:00Z").unwrap();
        assert!(info("2026-10-06T05:08:00Z").is_fresh_at(now));
        assert!(!info("2026-10-06T05:06:59Z").is_fresh_at(now));
        assert!(info("2026-10-06T05:11:00Z").is_fresh_at(now));
        assert!(!info("2026-10-06T05:20:00Z").is_fresh_at(now));
        assert!(!info("garbage").is_fresh_at(now));
    }

    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read(dir.path()).is_none());
        let i = info(&crate::now_rfc3339());
        write(dir.path(), &i).unwrap();
        assert_eq!(active(dir.path()), Some(i));
        let v: serde_json::Value = serde_json::from_slice(
            &std::fs::read(dir.path().join(".spotless/worker.json")).unwrap(),
        )
        .unwrap();
        assert!(v.get("heartbeatAt").is_some() && v.get("workerVersion").is_some());
        remove(dir.path()).unwrap();
        assert!(read(dir.path()).is_none());
    }

    /// Every field is cut when read (contract: "Limits").
    #[test]
    fn fields_are_cut() {
        let long = "x".repeat(10_000);
        let json = serde_json::json!({
            "version": 1, "device": long, "machine": long, "instance": long,
            "pid": 1, "workerVersion": long, "heartbeatAt": long,
        });
        let w = parse(json.to_string().as_bytes()).unwrap();
        assert_eq!(w.device.len(), MAX_DEVICE_BYTES);
        for f in [&w.machine, &w.instance, &w.worker_version] {
            assert_eq!(f.len(), MAX_WORKER_ID_BYTES);
        }
        assert_eq!(w.heartbeat_at.len(), MAX_TIMESTAMP_BYTES);
        assert!(
            parse(
                br#"{"version":1,"device":"d","machine":"m","instance":"i","pid":-1,"workerVersion":"v","heartbeatAt":"t"}"#
            )
            .is_none()
        );
    }

    /// A `worker.json` without every field of this format (one written by an
    /// earlier version) is not read: a complete file is read, and the same
    /// file without any one of its fields is not.
    #[test]
    fn a_file_without_the_current_fields_is_not_read() {
        let complete = serde_json::json!({
            "version": 1, "device": "d", "machine": "m", "instance": "i",
            "pid": 7, "workerVersion": "v", "heartbeatAt": "t",
        });
        assert!(parse(complete.to_string().as_bytes()).is_some());
        let fields: Vec<String> = complete.as_object().unwrap().keys().cloned().collect();
        assert_eq!(fields.len(), 7);
        for field in fields {
            let mut json = complete.clone();
            json.as_object_mut().unwrap().remove(&field);
            assert!(
                parse(json.to_string().as_bytes()).is_none(),
                "read without {field}"
            );
        }
    }
}
