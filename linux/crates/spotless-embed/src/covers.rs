//! The current track's cover as a file, for media controls.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use spotless_core::fsx::{Dir, Kind};
use spotless_core::library::{COVER_FILES, read_embedded_cover_from};
use spotless_core::limits::{MAX_COVER_BYTES, MAX_DIR_ENTRIES};
use spotless_core::{CoverSource, Track};

pub fn folder_cover(dir: &Dir, rel: &str) -> Option<String> {
    let parent = rel.rsplit_once('/').map_or("", |(folder, _)| folder);
    let folder = dir.sub(parent, false).ok()?;
    let (entries, _) = folder.entries_up_to(MAX_DIR_ENTRIES).ok()?;
    COVER_FILES.iter().find_map(|candidate| {
        let (name, _) = entries
            .iter()
            .find(|(name, kind)| *kind == Kind::File && name.eq_ignore_ascii_case(candidate))?;
        let meta = folder.metadata(name).ok()?;
        (meta.len <= MAX_COVER_BYTES)
            .then(|| Path::new(parent).join(name).to_string_lossy().into_owned())
    })
}

pub fn art_file(root: &Path, track: &Track) -> Option<PathBuf> {
    let library = Dir::open(root).ok()?;
    let mut h = DefaultHasher::new();
    (root, &track.path, track.mtime, track.mtime_nsec).hash(&mut h);
    let bytes = match &track.cover {
        CoverSource::Embedded => {
            read_embedded_cover_from(&mut library.open_file(&track.path).ok()?)?
        }
        CoverSource::File(rel) => {
            rel.hash(&mut h);
            library.read(rel, MAX_COVER_BYTES).ok()?
        }
        CoverSource::None => return None,
    };
    bytes.hash(&mut h);
    let dir = crate::config::cache_dir().join("art");
    let file = dir.join(format!("{:016x}.img", h.finish()));
    if !file.exists() {
        for old in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let _ = std::fs::remove_file(old.path());
        }
        spotless_core::atomic::write(&file, &bytes).ok()?;
    }
    Some(file)
}
