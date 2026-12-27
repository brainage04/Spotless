//! The current track's cover as a file, for media controls.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use spotless_core::library::read_embedded_cover;
use spotless_core::{CoverSource, Track};

/// The cover embedded in `track`, written to the cache; the folder holds only
/// the last one. None without one.
pub fn art_file(root: &Path, track: &Track) -> Option<PathBuf> {
    if track.cover != CoverSource::Embedded {
        return None;
    }
    let mut h = DefaultHasher::new();
    track.path.hash(&mut h);
    let dir = crate::config::cache_dir().join("art");
    let file = dir.join(format!("{:016x}.img", h.finish()));
    if !file.exists() {
        let bytes = read_embedded_cover(&root.join(&track.path))?;
        for old in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let _ = std::fs::remove_file(old.path());
        }
        spotless_core::atomic::write(&file, &bytes).ok()?;
    }
    Some(file)
}
