//! Library scanning, track metadata with the contract's fallbacks, and the
//! album/artist index built from it.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, mpsc};

use lofty::prelude::*;
use lofty::tag::{ItemKey, Tag};
use serde::{Deserialize, Serialize};

use crate::fsx::{Dir, Kind};
use crate::limits::{
    self, MAX_ARTISTS, MAX_COVER_BYTES, MAX_DEPTH, MAX_DIR_ENTRIES, MAX_TAG_ITEM_BYTES,
    MAX_TAG_TEXT_BYTES, MAX_TRACKS,
};
use crate::search::{Query, fold, fold_into};
use crate::{PLAYLISTS_DIR, TUNEMESH_DIR};

pub const AUDIO_EXTENSIONS: [&str; 10] = [
    "opus", "ogg", "oga", "m4a", "mp4", "aac", "mp3", "flac", "wav", "webm",
];
const COVER_FILES: [&str; 4] = ["cover.jpg", "cover.png", "folder.jpg", "folder.png"];
pub const UNKNOWN_ALBUM: &str = "Unknown Album";
pub const UNKNOWN_ARTIST: &str = "Unknown Artist";

/// Whether a file name has an audio extension (case-insensitive).
pub fn has_audio_extension(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| AUDIO_EXTENSIONS.iter().any(|a| a.eq_ignore_ascii_case(ext)))
}

/// Whether a file name is a Syncthing conflict copy.
pub fn is_conflict_copy(name: &str) -> bool {
    name.contains(".sync-conflict-")
}

/// Whether a name contains a line break, which no playlist line can hold.
pub fn has_line_break(name: &str) -> bool {
    name.contains(['\n', '\r'])
}

/// Whether a directory entry name is skipped while scanning (hidden files,
/// conflict copies, names with line breaks).
fn is_ignored_name(name: &str) -> bool {
    name.starts_with('.') || is_conflict_copy(name) || has_line_break(name)
}

/// Whether the root-relative path (with `/` separators) names a library track.
pub fn is_track_path(rel: &str) -> bool {
    let mut parts = rel.split('/').peekable();
    let Some(first) = parts.peek() else {
        return false;
    };
    if *first == PLAYLISTS_DIR || *first == TUNEMESH_DIR {
        return false;
    }
    let mut last = "";
    for p in parts {
        if p.is_empty() || is_ignored_name(p) {
            return false;
        }
        last = p;
    }
    has_audio_extension(last)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoverSource {
    /// A picture embedded in the audio file.
    Embedded,
    /// A root-relative image file next to the track.
    File(String),
    /// Nothing: the client draws a placeholder.
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    /// Identity: path relative to the root with `/` separators.
    pub path: String,
    pub title: String,
    /// Artist as tagged (all artists joined), or the directory fallback.
    pub artist: String,
    /// First tagged artist.
    pub first_artist: String,
    pub album: String,
    pub album_artist: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<u32>,
    pub duration_ms: u64,
    pub cover: CoverSource,
    /// Modification time in seconds since the epoch.
    pub mtime: i64,
    /// Nanoseconds within `mtime`'s second: a file retagged within the same
    /// second (same size) must still count as changed. Caches written
    /// before this field existed do not parse, so they are rebuilt.
    pub mtime_nsec: u32,
    pub size: u64,
}

impl Track {
    /// The artist the track is listed and its album grouped under: album
    /// artist, falling back to the first artist.
    pub fn listed_artist(&self) -> &str {
        self.album_artist.as_deref().unwrap_or(&self.first_artist)
    }

    pub fn duration_secs(&self) -> Option<u64> {
        (self.duration_ms > 0).then(|| (self.duration_ms + 500) / 1000)
    }
}

/// Title fallback slice: file name without extension and trailing ` [<id>]`.
pub(crate) fn title_slice_from_file_name(name: &str) -> &str {
    let stem = match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    };
    if let Some(inner) = stem.strip_suffix(']')
        && let Some(i) = inner.rfind('[')
        && i + 1 < inner.len()
        && !inner[i + 1..].contains(']')
    {
        let title = stem[..i].trim_end();
        if !title.is_empty() {
            return title;
        }
    }
    stem
}

/// Title fallback: file name without extension and trailing ` [<id>]`.
pub fn title_from_file_name(name: &str) -> String {
    title_slice_from_file_name(name).to_owned()
}

/// Extracts the source id from a file name ending in ` [<id>].<ext>`.
pub fn source_id_from_file_name(name: &str) -> Option<&str> {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let inner = stem.strip_suffix(']')?;
    let i = inner.rfind(" [")?;
    let id = &inner[i + 2..];
    (!id.is_empty() && !id.contains(['[', ']'])).then_some(id)
}

fn dir_fallback_slices(rel: &str) -> (&str, &str) {
    let mut parts = rel.rsplit('/');
    let _file = parts.next();
    let album = parts.next().unwrap_or(UNKNOWN_ALBUM);
    let artist = parts.next().unwrap_or(UNKNOWN_ARTIST);
    (album, artist)
}

/// Directory fallbacks for (album, artist) from the root-relative path.
pub fn dir_fallbacks(rel: &str) -> (String, String) {
    let (album, artist) = dir_fallback_slices(rel);
    (album.to_owned(), artist.to_owned())
}

/// Tag values read from a file; `None`/empty fields fall back.
#[derive(Debug, Default, Clone)]
pub struct TagInfo {
    pub title: Option<String>,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<u32>,
    pub duration_ms: u64,
    pub has_picture: bool,
}

/// A trimmed, non-empty tag text cut to `MAX_TAG_TEXT_BYTES`.
fn non_empty(s: Option<&str>) -> Option<String> {
    s.map(|s| limits::cut(s.trim(), MAX_TAG_TEXT_BYTES).trim_end())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_year(s: &str) -> Option<u32> {
    let digits: String = s.trim().chars().take_while(char::is_ascii_digit).collect();
    (digits.len() == 4).then(|| digits.parse().ok()).flatten()
}

fn tag_info(tag: &Tag) -> TagInfo {
    let mut artists: Vec<String> = Vec::new();
    for value in tag.get_strings(ItemKey::TrackArtist) {
        for part in value.split(['\0', ';']) {
            if artists.len() < MAX_ARTISTS
                && let Some(a) = non_empty(Some(part))
            {
                artists.push(a);
            }
        }
    }
    let year = [
        ItemKey::RecordingDate,
        ItemKey::Year,
        ItemKey::OriginalReleaseDate,
    ]
    .iter()
    .find_map(|k| tag.get_string(*k).and_then(parse_year));
    TagInfo {
        title: non_empty(tag.title().as_deref()),
        artists,
        album: non_empty(tag.album().as_deref()),
        album_artist: non_empty(tag.get_string(ItemKey::AlbumArtist)),
        track_number: tag.track(),
        disc_number: tag.disk(),
        year,
        duration_ms: 0,
        has_picture: tag.pictures().iter().any(|p| limits::cover_ok(p.data())),
    }
}

/// Runs a lofty call, treating a panic as an unreadable file. lofty 0.25.4
/// panics on some malformed files (an Opus header with 0 channels), and a
/// file any synced device can write must not take down a scan, the app or
/// the worker. The release profile therefore unwinds (`linux/Cargo.toml`).
/// The first such file is logged with a note; the panic message itself is
/// printed by the panic hook each time.
pub fn guarded<T>(what: &str, read: impl FnOnce() -> T) -> Option<T> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static LOGGED: AtomicBool = AtomicBool::new(false);
    static OPTIONS: std::sync::Once = std::sync::Once::new();
    // lofty refuses any single item (a picture, a frame) above this.
    OPTIONS.call_once(|| {
        lofty::config::apply_global_options(
            lofty::config::GlobalOptions::new().allocation_limit(MAX_TAG_ITEM_BYTES),
        );
    });
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(read));
    if result.is_err() && !LOGGED.swap(true, Ordering::Relaxed) {
        eprintln!("tunemesh: the tag reader crashed on {what}; treating it as unreadable");
    }
    result.ok()
}

/// Reads tags and duration; unreadable files yield an empty `TagInfo` so the
/// track still appears with its fallbacks.
///
/// Follows symlinks: for files below the library root use
/// [`read_tags_from`] with a file from `fsx::Dir::open_file`.
pub fn read_tags(path: &Path) -> TagInfo {
    guarded(&path.display().to_string(), || {
        lofty::read_from_path(path).map_or_else(|_| TagInfo::default(), |f| tagged_info(&f))
    })
    .unwrap_or_default()
}

const HEAD_CACHE_BYTES: usize = 64 * 1024;
const TAIL_CACHE_BYTES: usize = 8 * 1024;
const SCAN_CHUNK: usize = 256;
const SCAN_CHANNEL_CAPACITY: usize = 2;
const MAX_SCAN_WORKERS: usize = 6;

/// Reusable head/tail buffers for tag reading during a scan so `lofty`'s seeks
/// across headers, frames and footers stay in memory instead of calling `lseek`
/// and invalidating `BufReader` on every jump.
///
/// Private to `scan`: each instance snapshots a newly opened regular file at
/// the length just reported by `fstat`, matching the size and mtime recorded
/// for that track. Public `read_tags_from` keeps live `lofty::read_from`.
#[derive(Default)]
struct FileScratch {
    head: Vec<u8>,
    tail: Vec<u8>,
}

struct CachedFile<'a> {
    file: &'a fs::File,
    file_len: u64,
    pos: u64,
    tail_start: u64,
    tail_loaded: bool,
    scratch: &'a mut FileScratch,
}

fn read_at_exact_or_eof(file: &fs::File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read_at(&mut buf[filled..], offset + filled as u64) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

impl<'a> CachedFile<'a> {
    fn new(
        file: &'a fs::File,
        mut file_len: u64,
        scratch: &'a mut FileScratch,
    ) -> io::Result<Self> {
        let want_head = file_len.min(HEAD_CACHE_BYTES as u64) as usize;
        scratch.head.resize(want_head, 0);
        let filled = read_at_exact_or_eof(file, &mut scratch.head, 0)?;
        scratch.head.truncate(filled);
        if filled < want_head {
            file_len = filled as u64;
        }
        let head_len = scratch.head.len() as u64;
        let tail_start = if file_len > head_len {
            file_len
                .saturating_sub(TAIL_CACHE_BYTES as u64)
                .max(head_len)
        } else {
            file_len
        };
        Ok(Self {
            file,
            file_len,
            pos: 0,
            tail_start,
            tail_loaded: false,
            scratch,
        })
    }
}

impl Read for CachedFile<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.pos >= self.file_len {
            return Ok(0);
        }
        let head_len = self.scratch.head.len() as u64;
        if self.pos < head_len {
            let avail = &self.scratch.head[self.pos as usize..];
            let n = avail.len().min(buf.len());
            buf[..n].copy_from_slice(&avail[..n]);
            self.pos += n as u64;
            return Ok(n);
        }
        if self.pos >= self.tail_start && self.tail_start < self.file_len {
            if !self.tail_loaded {
                let want = (self.file_len - self.tail_start) as usize;
                self.scratch.tail.resize(want, 0);
                let filled =
                    read_at_exact_or_eof(self.file, &mut self.scratch.tail, self.tail_start)?;
                self.scratch.tail.truncate(filled);
                self.tail_loaded = true;
            }
            let off = (self.pos - self.tail_start) as usize;
            if off >= self.scratch.tail.len() {
                return Ok(0);
            }
            let avail = &self.scratch.tail[off..];
            let n = avail.len().min(buf.len());
            buf[..n].copy_from_slice(&avail[..n]);
            self.pos += n as u64;
            return Ok(n);
        }
        let max_read = (self.file_len - self.pos).min(buf.len() as u64) as usize;
        loop {
            match self.file.read_at(&mut buf[..max_read], self.pos) {
                Ok(n) => {
                    self.pos += n as u64;
                    return Ok(n);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

impl Seek for CachedFile<'_> {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let next = match style {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => self.file_len.checked_add_signed(d),
        };
        let Some(pos) = next.filter(|&p| p <= i64::MAX as u64) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid seek to a negative or overflowing position",
            ));
        };
        self.pos = pos;
        Ok(pos)
    }
}

fn read_tags_with_scratch(file: &fs::File, file_len: u64, scratch: &mut FileScratch) -> TagInfo {
    guarded("a library file", || {
        let Ok(cached) = CachedFile::new(file, file_len, scratch) else {
            return TagInfo::default();
        };
        let Ok(probe) = lofty::probe::Probe::new(cached).guess_file_type() else {
            return TagInfo::default();
        };
        probe
            .read()
            .map_or_else(|_| TagInfo::default(), |f| tagged_info(&f))
    })
    .unwrap_or_default()
}

/// [`read_tags`] for an already open file (see `fsx::Dir::open_file`).
pub fn read_tags_from(file: &mut fs::File) -> TagInfo {
    guarded("a library file", || {
        lofty::read_from(file).map_or_else(|_| TagInfo::default(), |f| tagged_info(&f))
    })
    .unwrap_or_default()
}

fn tagged_info(file: &lofty::file::TaggedFile) -> TagInfo {
    let mut info = file
        .primary_tag()
        .or_else(|| file.first_tag())
        .map(tag_info)
        .unwrap_or_default();
    if !info.has_picture {
        info.has_picture = file
            .tags()
            .iter()
            .any(|t| t.pictures().iter().any(|p| limits::cover_ok(p.data())));
    }
    info.duration_ms = file.properties().duration().as_millis() as u64;
    info
}

/// Reads the embedded front cover (or first picture) of an audio file.
///
/// Follows symlinks: for files below the library root use
/// [`read_embedded_cover_from`] with a file from `fsx::Dir::open_file`.
pub fn read_embedded_cover(path: &Path) -> Option<Vec<u8>> {
    guarded(&path.display().to_string(), || {
        cover_of(&lofty::read_from_path(path).ok()?)
    })
    .flatten()
}

/// [`read_embedded_cover`] for an already open file (see
/// `fsx::Dir::open_file`).
pub fn read_embedded_cover_from(file: &mut fs::File) -> Option<Vec<u8>> {
    guarded("a library file", || cover_of(&lofty::read_from(file).ok()?)).flatten()
}

fn cover_of(file: &lofty::file::TaggedFile) -> Option<Vec<u8>> {
    use lofty::picture::PictureType;
    // Only covers within the contract's limits are used.
    let pictures: Vec<_> = file
        .tags()
        .iter()
        .flat_map(|t| t.pictures())
        .filter(|p| limits::cover_ok(p.data()))
        .collect();
    pictures
        .iter()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| pictures.first())
        .map(|p| p.data().to_vec())
}

/// Builds a track from its tags plus the contract's fallbacks.
pub fn make_track(
    rel: &str,
    info: TagInfo,
    dir_cover: Option<&str>,
    (mtime, mtime_nsec): (i64, u32),
    size: u64,
) -> Track {
    let file_name = rel.rsplit('/').next().unwrap_or(rel);
    let (fallback_album, fallback_artist) = dir_fallback_slices(rel);
    let (artist, first_artist) = if info.artists.is_empty() {
        (fallback_artist.to_owned(), fallback_artist.to_owned())
    } else if info.artists.len() == 1 {
        let a = info.artists.into_iter().next().expect("non-empty");
        (a.clone(), a)
    } else {
        let joined = info.artists.join(", ");
        let first = info.artists.into_iter().next().expect("non-empty");
        (joined, first)
    };
    let cover = if info.has_picture {
        CoverSource::Embedded
    } else if let Some(c) = dir_cover {
        CoverSource::File(c.to_owned())
    } else {
        CoverSource::None
    };
    Track {
        path: rel.to_owned(),
        title: info
            .title
            .unwrap_or_else(|| title_from_file_name(file_name)),
        artist,
        first_artist,
        album: info.album.unwrap_or_else(|| fallback_album.to_owned()),
        album_artist: info.album_artist,
        track_number: info.track_number,
        disc_number: info.disc_number,
        year: info.year,
        duration_ms: info.duration_ms,
        cover,
        mtime,
        mtime_nsec,
        size,
    }
}

/// Walks the library below `root` through directory handles: every
/// subdirectory is opened with `O_NOFOLLOW` relative to its parent, so a
/// directory swapped for a symlink while the walk runs is skipped, never
/// followed. Hidden names, conflict copies, `Playlists/` and `.tunemesh/`
/// are left out. `visit` gets each directory's handle, its root-relative
/// path ("" for the root) and its regular files. Directories deeper than
/// `MAX_DEPTH` are skipped with a log line, and so are the entries of a
/// directory past `MAX_DIR_ENTRIES`. Each level keeps one directory handle
/// open, so the walk never holds more than `MAX_DEPTH + 1` descriptors.
fn walk(root: &Path, mut visit: impl FnMut(&Dir, &str, Vec<String>)) {
    struct Frame {
        dir: Dir,
        rel: String,
        /// Subdirectory names not walked yet.
        pending: Vec<String>,
    }
    // Reads `dir`, hands its files to `visit`, and returns its frame.
    let mut enter = |dir: Dir, rel: String| -> Frame {
        let mut files = Vec::new();
        let mut pending = Vec::new();
        let (entries, complete) = dir.entries_up_to(MAX_DIR_ENTRIES).unwrap_or_default();
        if !complete {
            eprintln!(
                "tunemesh: scanning only {MAX_DIR_ENTRIES} entries of {} (contract: \"Limits\")",
                if rel.is_empty() {
                    "the library folder"
                } else {
                    &rel
                }
            );
        }
        for (name, kind) in entries {
            if is_ignored_name(&name) {
                continue;
            }
            match kind {
                Kind::Dir
                    if !(rel.is_empty() && (name == PLAYLISTS_DIR || name == TUNEMESH_DIR)) =>
                {
                    pending.push(name)
                }
                // Symlinks are never followed (docs/library-format.md).
                Kind::File => files.push(name),
                _ => {}
            }
        }
        visit(&dir, &rel, files);
        pending.reverse(); // popped in directory order
        Frame { dir, rel, pending }
    };
    let Ok(root_dir) = Dir::open(root) else {
        return;
    };
    // Depth first, keeping open only the directories on the current path.
    let mut path = vec![enter(root_dir, String::new())];
    let mut too_deep = 0usize;
    loop {
        let depth = path.len();
        let Some(top) = path.last_mut() else { break };
        let Some(name) = top.pending.pop() else {
            path.pop();
            continue;
        };
        let rel = if top.rel.is_empty() {
            name.clone()
        } else {
            format!("{}/{name}", top.rel)
        };
        if depth > MAX_DEPTH {
            if too_deep == 0 {
                eprintln!(
                    "tunemesh: not scanning {rel}: the library is read at most {MAX_DEPTH} directories deep"
                );
            }
            too_deep += 1;
            continue;
        }
        if let Ok(child) = top.dir.child(&name) {
            let frame = enter(child, rel);
            path.push(frame);
        }
    }
    if too_deep > 1 {
        eprintln!("tunemesh: {too_deep} directories deeper than {MAX_DEPTH} levels were skipped");
    }
}

struct ScanDir {
    dir: Dir,
    rel_dir: String,
    cover: Option<String>,
}

struct ScanBatch<'a> {
    dir: Arc<ScanDir>,
    names: Vec<String>,
    guard: BatchGuard<'a>,
}

fn format_rel(rel_dir: &str, name: &str, out: &mut String) {
    out.clear();
    if !rel_dir.is_empty() {
        out.push_str(rel_dir);
        out.push('/');
    }
    out.push_str(name);
}

fn scan_entry(
    dir: &Dir,
    rel_dir: &str,
    name: &str,
    dir_cover: Option<&str>,
    previous: &HashMap<String, Track>,
    rel_buf: &mut String,
    scratch: &mut FileScratch,
) -> Option<Track> {
    if !previous.is_empty() {
        let meta = dir.metadata(name).ok()?;
        if meta.kind != Kind::File {
            return None;
        }
        format_rel(rel_dir, name, rel_buf);
        if let Some(old) = previous.get(rel_buf.as_str())
            && old.mtime == meta.mtime
            && old.mtime_nsec == meta.mtime_nsec
            && old.size == meta.len
        {
            let mut t = old.clone();
            if t.cover != CoverSource::Embedded {
                t.cover = dir_cover.map_or(CoverSource::None, |c| CoverSource::File(c.to_owned()));
            }
            return Some(t);
        }
    }
    let (file, meta) = dir.open_regular_with_meta(name).ok()?;
    format_rel(rel_dir, name, rel_buf);
    Some(make_track(
        rel_buf,
        read_tags_with_scratch(&file, meta.len, scratch),
        dir_cover,
        (meta.mtime, meta.mtime_nsec),
        meta.len,
    ))
}

struct PoolProgress {
    pending_batches: usize,
    failed: usize,
}

struct BatchGuard<'a> {
    progress: &'a (Mutex<PoolProgress>, Condvar),
    remaining: usize,
}

impl<'a> BatchGuard<'a> {
    fn new(progress: &'a (Mutex<PoolProgress>, Condvar), remaining: usize) -> Self {
        if let Ok(mut state) = progress.0.lock() {
            state.pending_batches += 1;
        }
        Self {
            progress,
            remaining,
        }
    }
}

impl Drop for BatchGuard<'_> {
    fn drop(&mut self) {
        let (lock, cvar) = self.progress;
        if let Ok(mut state) = lock.lock() {
            state.failed += self.remaining;
            state.pending_batches = state.pending_batches.saturating_sub(1);
            if state.pending_batches == 0 {
                cvar.notify_all();
            }
        }
    }
}

/// Scans `root`. Tracks in `previous` whose path, mtime and size are
/// unchanged are reused without reading the file again. Returns tracks sorted
/// by path. Files are read through `fsx` handles and never through a
/// symlink, even one swapped in while the scan runs.
pub fn scan(root: &Path, previous: &HashMap<String, Track>) -> Vec<Track> {
    scan_with_limit(root, previous, MAX_TRACKS)
}

fn scan_with_limit(
    root: &Path,
    previous: &HashMap<String, Track>,
    max_tracks: usize,
) -> Vec<Track> {
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .clamp(1, MAX_SCAN_WORKERS);
    let mut tracks = Vec::with_capacity(previous.len());
    let mut left_out = 0usize;
    let mut scheduled = 0usize;
    let mut inline_scratch = FileScratch::default();
    let mut rel_buf = String::new();
    let worker_results: Mutex<Vec<Vec<Track>>> = Mutex::new(Vec::new());
    let progress = (
        Mutex::new(PoolProgress {
            pending_batches: 0,
            failed: 0,
        }),
        Condvar::new(),
    );

    let drain_and_reclaim = |scheduled: &mut usize| {
        let (lock, cvar) = &progress;
        let Ok(mut state) = lock.lock() else { return };
        while state.pending_batches > 0 {
            let Ok(next) = cvar.wait(state) else { return };
            state = next;
        }
        *scheduled = scheduled.saturating_sub(state.failed);
        state.failed = 0;
    };

    std::thread::scope(|scope| {
        let mut pool_tx: Option<mpsc::SyncSender<ScanBatch<'_>>> = None;
        let mut pool_unavailable = false;
        let mut ensure_pool = || -> Option<mpsc::SyncSender<ScanBatch<'_>>> {
            if pool_unavailable {
                return None;
            }
            if let Some(tx) = &pool_tx {
                return Some(tx.clone());
            }
            let (tx, rx) = mpsc::sync_channel::<ScanBatch<'_>>(SCAN_CHANNEL_CAPACITY);
            let rx = Arc::new(Mutex::new(rx));
            let mut spawned = 0usize;
            for _ in 0..workers {
                let rx = rx.clone();
                let out = &worker_results;
                let res = std::thread::Builder::new().spawn_scoped(scope, move || {
                    let mut scratch = FileScratch::default();
                    let mut rel_buf = String::new();
                    let mut local = Vec::new();
                    loop {
                        let batch = {
                            let Ok(guard) = rx.lock() else { break };
                            guard.recv().ok()
                        };
                        let Some(mut batch) = batch else { break };
                        let dir_cover = batch.dir.cover.as_deref();
                        for name in &batch.names {
                            if let Some(track) = scan_entry(
                                &batch.dir.dir,
                                &batch.dir.rel_dir,
                                name,
                                dir_cover,
                                previous,
                                &mut rel_buf,
                                &mut scratch,
                            ) {
                                local.push(track);
                                batch.guard.remaining -= 1;
                            }
                        }
                    }
                    if !local.is_empty()
                        && let Ok(mut guard) = out.lock()
                    {
                        guard.push(local);
                    }
                });
                if res.is_ok() {
                    spawned += 1;
                } else {
                    break;
                }
            }
            if spawned == 0 {
                pool_unavailable = true;
                return None;
            }
            pool_tx = Some(tx.clone());
            Some(tx)
        };

        walk(root, |dir, rel_dir, files| {
            let mut dir_cover: Option<(usize, String)> = None;
            let mut audio: Vec<String> = Vec::new();
            let near_limit = scheduled.saturating_add(files.len()) >= max_tracks;
            if near_limit {
                drain_and_reclaim(&mut scheduled);
            }

            for name in files {
                if let Some(rank) = COVER_FILES
                    .iter()
                    .position(|c| c.eq_ignore_ascii_case(&name))
                {
                    let fits = dir
                        .metadata(&name)
                        .is_ok_and(|m| m.kind == Kind::File && m.len <= MAX_COVER_BYTES);
                    if fits && dir_cover.as_ref().is_none_or(|(r, _)| rank < *r) {
                        format_rel(rel_dir, &name, &mut rel_buf);
                        dir_cover = Some((rank, rel_buf.clone()));
                    }
                    continue;
                }
                if !has_audio_extension(&name) {
                    continue;
                }
                if near_limit {
                    if scheduled + audio.len() >= max_tracks {
                        left_out += 1;
                        continue;
                    }
                    let Ok(meta) = dir.metadata(&name) else {
                        continue;
                    };
                    if meta.kind != Kind::File {
                        continue;
                    }
                }
                audio.push(name);
            }

            if audio.is_empty() {
                return;
            }
            let dir_cover = dir_cover.map(|(_, rel)| rel);

            if near_limit || workers == 1 || audio.len() <= 1 {
                for name in &audio {
                    if let Some(track) = scan_entry(
                        dir,
                        rel_dir,
                        name,
                        dir_cover.as_deref(),
                        previous,
                        &mut rel_buf,
                        &mut inline_scratch,
                    ) {
                        tracks.push(track);
                        scheduled += 1;
                    }
                }
                return;
            }

            let Some(cloned_dir) = dir.try_clone().ok() else {
                for name in &audio {
                    if let Some(track) = scan_entry(
                        dir,
                        rel_dir,
                        name,
                        dir_cover.as_deref(),
                        previous,
                        &mut rel_buf,
                        &mut inline_scratch,
                    ) {
                        tracks.push(track);
                        scheduled += 1;
                    }
                }
                return;
            };

            let Some(tx) = ensure_pool() else {
                for name in &audio {
                    if let Some(track) = scan_entry(
                        dir,
                        rel_dir,
                        name,
                        dir_cover.as_deref(),
                        previous,
                        &mut rel_buf,
                        &mut inline_scratch,
                    ) {
                        tracks.push(track);
                        scheduled += 1;
                    }
                }
                return;
            };

            scheduled += audio.len();
            let shared = Arc::new(ScanDir {
                dir: cloned_dir,
                rel_dir: rel_dir.to_owned(),
                cover: dir_cover,
            });
            let mut it = audio.into_iter();
            loop {
                let chunk: Vec<String> = it.by_ref().take(SCAN_CHUNK).collect();
                if chunk.is_empty() {
                    break;
                }
                let guard = BatchGuard::new(&progress, chunk.len());
                if let Err(mpsc::SendError(mut batch)) = tx.send(ScanBatch {
                    dir: shared.clone(),
                    names: chunk,
                    guard,
                }) {
                    let cover = batch.dir.cover.as_deref();
                    for name in &batch.names {
                        if let Some(track) = scan_entry(
                            &batch.dir.dir,
                            &batch.dir.rel_dir,
                            name,
                            cover,
                            previous,
                            &mut rel_buf,
                            &mut inline_scratch,
                        ) {
                            tracks.push(track);
                            batch.guard.remaining -= 1;
                        }
                    }
                }
            }
        });
        drop(pool_tx);
    });

    for batch in worker_results.into_inner().unwrap_or_default() {
        tracks.extend(batch);
    }

    if left_out > 0 {
        eprintln!(
            "tunemesh: {left_out} audio files left out: the library holds at most {max_tracks} (contract: \"Limits\")"
        );
    }
    tracks.sort_by(|a, b| a.path.cmp(&b.path));
    tracks
}

/// Maps source ids (`[<id>]` in file names) to the library path carrying
/// them; when several files carry one id, the lexically first path wins.
pub fn source_id_index(root: &Path) -> HashMap<String, String> {
    let mut index: HashMap<String, String> = HashMap::new();
    walk(root, |_, rel_dir, files| {
        for name in files {
            if !has_audio_extension(&name) {
                continue;
            }
            let Some(id) = source_id_from_file_name(&name) else {
                continue;
            };
            let rel = if rel_dir.is_empty() {
                name.clone()
            } else {
                format!("{rel_dir}/{name}")
            };
            match index.get_mut(id) {
                Some(existing) if *existing <= rel => {}
                Some(existing) => *existing = rel,
                None => {
                    index.insert(id.to_owned(), rel);
                }
            }
        }
    });
    index
}

#[derive(Debug, Clone)]
pub struct Album {
    pub name: String,
    pub artist: String,
    /// Track indices in disc/track order.
    pub tracks: Vec<usize>,
    pub year: Option<u32>,
    /// Newest track mtime ("recently added").
    pub added: i64,
    pub duration_ms: u64,
    name_folded: String,
    artist_folded: String,
    folded: String,
    extra_artists: bool,
}

impl Album {
    /// Stable key used in navigation.
    pub fn key(&self) -> String {
        album_key(&self.artist, &self.name)
    }
}

pub fn album_key(artist: &str, album: &str) -> String {
    format!("{artist}\u{1f}{album}")
}

#[derive(Debug, Clone)]
pub struct Artist {
    pub name: String,
    pub tracks: Vec<usize>,
    /// Album indices, newest first.
    pub albums: Vec<usize>,
    folded: String,
}

/// All tracks plus derived album and artist indices.
#[derive(Debug, Clone, Default)]
pub struct Library {
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
    by_path: HashMap<String, usize>,
    album_by_key: HashMap<String, usize>,
    artist_by_name: HashMap<String, usize>,
    track_folded: Vec<String>,
    title_folded: Vec<String>,
}

pub struct SearchResults {
    pub tracks: Vec<usize>,
    pub albums: Vec<usize>,
    pub artists: Vec<usize>,
}

impl Library {
    pub fn new(tracks: Vec<Track>) -> Self {
        let mut by_path = HashMap::with_capacity(tracks.len());
        for (i, t) in tracks.iter().enumerate() {
            by_path.insert(t.path.clone(), i);
        }

        let mut albums: Vec<Album> = Vec::new();
        let mut album_by_key: HashMap<String, usize> = HashMap::new();
        // Album of each track, so later passes need no key lookups.
        let mut album_of: Vec<usize> = Vec::with_capacity(tracks.len());
        let mut key_buf = String::new();
        for (i, t) in tracks.iter().enumerate() {
            let listed = t.listed_artist();
            key_buf.clear();
            key_buf.push_str(listed);
            key_buf.push('\u{1f}');
            key_buf.push_str(&t.album);
            let idx = if let Some(&existing) = album_by_key.get(key_buf.as_str()) {
                existing
            } else {
                let name_folded = fold(&t.album);
                let artist_folded = fold(listed);
                let mut folded = String::with_capacity(name_folded.len() + 1 + artist_folded.len());
                folded.push_str(&name_folded);
                folded.push(' ');
                folded.push_str(&artist_folded);
                let idx = albums.len();
                albums.push(Album {
                    name: t.album.clone(),
                    artist: listed.to_owned(),
                    tracks: Vec::new(),
                    year: None,
                    added: 0,
                    duration_ms: 0,
                    name_folded,
                    artist_folded,
                    folded,
                    extra_artists: false,
                });
                album_by_key.insert(key_buf.clone(), idx);
                idx
            };
            album_of.push(idx);
            let a = &mut albums[idx];
            if listed != a.artist {
                a.extra_artists = true;
            }
            a.tracks.push(i);
            a.added = a.added.max(t.mtime);
            a.duration_ms += t.duration_ms;
            a.year = a.year.or(t.year);
        }
        for a in &mut albums {
            a.tracks.sort_by(|&x, &y| {
                let (x, y) = (&tracks[x], &tracks[y]);
                (
                    x.disc_number.unwrap_or(1),
                    x.track_number.unwrap_or(u32::MAX),
                    &x.title,
                    &x.path,
                )
                    .cmp(&(
                        y.disc_number.unwrap_or(1),
                        y.track_number.unwrap_or(u32::MAX),
                        &y.title,
                        &y.path,
                    ))
            });
        }

        // Position of each track within its album, for the artist order.
        let mut in_album = vec![0usize; tracks.len()];
        for a in &albums {
            for (p, &ti) in a.tracks.iter().enumerate() {
                in_album[ti] = p;
            }
        }

        let mut artists: Vec<Artist> = Vec::new();
        let mut artist_by_name: HashMap<String, usize> = HashMap::new();
        for (i, t) in tracks.iter().enumerate() {
            let name = t.listed_artist();
            let idx = if let Some(&existing) = artist_by_name.get(name) {
                existing
            } else {
                let idx = artists.len();
                let album = &albums[album_of[i]];
                let folded = if album.artist == name {
                    album.artist_folded.clone()
                } else {
                    fold(name)
                };
                artists.push(Artist {
                    name: name.to_owned(),
                    tracks: Vec::new(),
                    albums: Vec::new(),
                    folded,
                });
                artist_by_name.insert(name.to_owned(), idx);
                idx
            };
            artists[idx].tracks.push(i);
        }
        // The artist (by index) that last listed each album: dedups in O(1).
        let mut listed_by = vec![usize::MAX; albums.len()];
        // Position of each album in its artist's sorted album list: avoids a
        // per-artist HashMap when sorting the artist's tracks.
        let mut album_order = vec![0usize; albums.len()];
        for (k, artist) in artists.iter_mut().enumerate() {
            let mut seen = Vec::new();
            for &ti in &artist.tracks {
                let ai = album_of[ti];
                if listed_by[ai] != k {
                    listed_by[ai] = k;
                    seen.push(ai);
                }
            }
            seen.sort_by(|&x, &y| {
                albums[y]
                    .year
                    .cmp(&albums[x].year)
                    .then_with(|| albums[x].name.cmp(&albums[y].name))
            });
            for (p, &a) in seen.iter().enumerate() {
                album_order[a] = p;
            }
            artist.albums = seen;
            // Artist track order: by album (as above), then album order.
            artist
                .tracks
                .sort_by_key(|&ti| (album_order[album_of[ti]], in_album[ti]));
        }
        artists.sort_by(|a, b| a.folded.cmp(&b.folded));
        let mut artist_by_name = HashMap::with_capacity(artists.len());
        for (i, a) in artists.iter().enumerate() {
            artist_by_name.insert(a.name.clone(), i);
        }

        let mut track_folded = Vec::with_capacity(tracks.len());
        let mut title_folded = Vec::with_capacity(tracks.len());
        let mut artist_buf = String::new();
        let mut album_buf = String::new();
        for (i, t) in tracks.iter().enumerate() {
            let title_f = fold(&t.title);
            let album = &albums[album_of[i]];
            let artist_f: &str = if t.artist == album.artist {
                &album.artist_folded
            } else {
                artist_buf.clear();
                fold_into(&t.artist, &mut artist_buf);
                &artist_buf
            };
            let album_f: &str = if t.album == album.name {
                &album.name_folded
            } else {
                album_buf.clear();
                fold_into(&t.album, &mut album_buf);
                &album_buf
            };
            let mut combined =
                String::with_capacity(title_f.len() + 1 + artist_f.len() + 1 + album_f.len());
            combined.push_str(&title_f);
            combined.push(' ');
            combined.push_str(artist_f);
            combined.push(' ');
            combined.push_str(album_f);
            track_folded.push(combined);
            title_folded.push(title_f);
        }

        Self {
            tracks,
            albums,
            artists,
            by_path,
            album_by_key,
            artist_by_name,
            track_folded,
            title_folded,
        }
    }

    pub fn track_index(&self, path: &str) -> Option<usize> {
        self.by_path.get(path).copied()
    }

    pub fn track(&self, path: &str) -> Option<&Track> {
        self.track_index(path).map(|i| &self.tracks[i])
    }

    pub fn album_index(&self, key: &str) -> Option<usize> {
        self.album_by_key.get(key).copied()
    }

    pub fn album_of(&self, track: &Track) -> Option<usize> {
        self.album_index(&album_key(track.listed_artist(), &track.album))
    }

    pub fn artist_index(&self, name: &str) -> Option<usize> {
        self.artist_by_name.get(name).copied()
    }

    /// Albums ordered by newest track first.
    pub fn recently_added_albums(&self) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.albums.len()).collect();
        v.sort_by(|&a, &b| self.albums[b].added.cmp(&self.albums[a].added));
        v
    }

    /// Up to `limit` distinct listed artists ordered by `recent_albums`.
    pub fn recent_artists(&self, recent_albums: &[usize], limit: usize) -> Vec<usize> {
        if limit == 0 {
            return Vec::new();
        }
        let mut seen = Vec::with_capacity(limit.min(self.artists.len()));
        'outer: for &ai in recent_albums {
            let album = &self.albums[ai];
            if !album.extra_artists {
                if let Some(i) = self.artist_index(&album.artist)
                    && !seen.contains(&i)
                {
                    seen.push(i);
                    if seen.len() >= limit {
                        break;
                    }
                }
            } else {
                for &ti in &album.tracks {
                    if let Some(i) = self.artist_index(self.tracks[ti].listed_artist())
                        && !seen.contains(&i)
                    {
                        seen.push(i);
                        if seen.len() >= limit {
                            break 'outer;
                        }
                    }
                }
            }
        }
        seen
    }

    /// Albums sorted by name.
    pub fn albums_by_name(&self) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.albums.len()).collect();
        v.sort_by(|&a, &b| {
            (&self.albums[a].name_folded, &self.albums[a].artist_folded)
                .cmp(&(&self.albums[b].name_folded, &self.albums[b].artist_folded))
        });
        v
    }

    pub fn search(&self, query: &Query) -> SearchResults {
        if query.is_empty() {
            return SearchResults {
                tracks: vec![],
                albums: vec![],
                artists: vec![],
            };
        }
        let tracks = rank_bucketed(
            self.tracks.len(),
            |i| query.matches(&self.track_folded[i]),
            |i| query.rank(&self.title_folded[i]),
        );
        let albums = rank_bucketed(
            self.albums.len(),
            |i| query.matches(&self.albums[i].folded),
            |i| query.rank(&self.albums[i].name_folded),
        );
        let artists = rank_bucketed(
            self.artists.len(),
            |i| query.matches(&self.artists[i].folded),
            |i| query.rank(&self.artists[i].folded),
        );
        SearchResults {
            tracks,
            albums,
            artists,
        }
    }
}

/// Stable O(n) partitioning of matching indices `0..len` by `rank` (0..=3),
/// matching `filter` followed by `sort_by_key(rank)`.
fn rank_bucketed(
    len: usize,
    mut matches: impl FnMut(usize) -> bool,
    mut rank: impl FnMut(usize) -> u8,
) -> Vec<usize> {
    let mut b0 = Vec::new();
    let mut b1 = Vec::new();
    let mut b2 = Vec::new();
    let mut b3 = Vec::new();
    for i in 0..len {
        if !matches(i) {
            continue;
        }
        match rank(i) {
            0 => b0.push(i),
            1 => b1.push(i),
            2 => b2.push(i),
            _ => b3.push(i),
        }
    }
    b0.reserve(b1.len() + b2.len() + b3.len());
    b0.extend(b1);
    b0.extend(b2);
    b0.extend(b3);
    b0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_fallback_strips_extension_and_id() {
        assert_eq!(
            title_from_file_name("Me at the zoo [jNQXAC9IVRw].opus"),
            "Me at the zoo"
        );
        assert_eq!(title_from_file_name("Song.mp3"), "Song");
        assert_eq!(title_from_file_name("A [live] B.flac"), "A [live] B");
        assert_eq!(title_from_file_name("[only].mp3"), "[only]");
        assert_eq!(title_from_file_name("v1.2 mix.ogg"), "v1.2 mix");
        assert_eq!(title_from_file_name("Tight[abc].opus"), "Tight");
        assert_eq!(title_from_file_name("Spaced  [abc].opus"), "Spaced");
        assert_eq!(title_from_file_name("Nested [a[b]].opus"), "Nested [a[b]]");
    }

    #[test]
    fn source_id_parsing() {
        assert_eq!(source_id_from_file_name("T [abc_-1].opus"), Some("abc_-1"));
        assert_eq!(source_id_from_file_name("T.opus"), None);
        assert_eq!(source_id_from_file_name("T [].opus"), None);
    }

    #[test]
    fn directory_fallbacks() {
        assert_eq!(
            dir_fallbacks("a.mp3"),
            (UNKNOWN_ALBUM.into(), UNKNOWN_ARTIST.into())
        );
        assert_eq!(
            dir_fallbacks("Album/a.mp3"),
            ("Album".into(), UNKNOWN_ARTIST.into())
        );
        assert_eq!(
            dir_fallbacks("Artist/Album/a.mp3"),
            ("Album".into(), "Artist".into())
        );
        assert_eq!(
            dir_fallbacks("x/Artist/Album/a.mp3"),
            ("Album".into(), "Artist".into())
        );
    }

    #[test]
    fn make_track_uses_tags_then_fallbacks() {
        let t = make_track(
            "Art/Alb/Song [id1].opus",
            TagInfo::default(),
            Some("Art/Alb/cover.jpg"),
            (5, 0),
            9,
        );
        assert_eq!(
            (t.title.as_str(), t.artist.as_str(), t.album.as_str()),
            ("Song", "Art", "Alb")
        );
        assert_eq!(t.cover, CoverSource::File("Art/Alb/cover.jpg".into()));
        assert_eq!(t.listed_artist(), "Art");

        let info = TagInfo {
            title: Some("Real".into()),
            artists: vec!["A1".into(), "A2".into()],
            album: Some("Rec".into()),
            has_picture: true,
            ..Default::default()
        };
        let t = make_track("x.mp3", info, None, (0, 0), 0);
        assert_eq!(
            (t.title.as_str(), t.artist.as_str(), t.album.as_str()),
            ("Real", "A1, A2", "Rec")
        );
        assert_eq!(t.listed_artist(), "A1");
        assert_eq!(t.cover, CoverSource::Embedded);
    }

    /// Review item 12: names with line breaks are not tracks, so they never
    /// reach a playlist line.
    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn scan_skips_names_with_line_breaks() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        fs::create_dir_all(root.join("A/B")).unwrap();
        fs::create_dir_all(root.join("C\nD")).unwrap();
        for p in [
            "A/B/one\ntwo.mp3",
            "A/B/cr\rx.mp3",
            "A/B/ok.mp3",
            "C\nD/x.mp3",
        ] {
            fs::write(root.join(p), b"x").unwrap();
        }
        let paths: Vec<_> = scan(root, &HashMap::new())
            .into_iter()
            .map(|t| t.path)
            .collect();
        assert_eq!(paths, vec!["A/B/ok.mp3"]);
        assert!(!is_track_path("A/B/one\ntwo.mp3"));
    }

    #[test]
    fn track_path_rules() {
        assert!(is_track_path("A/B/c.OPUS"));
        assert!(!is_track_path("Playlists/x.mp3"));
        assert!(!is_track_path(".tunemesh/requests/x.mp3"));
        assert!(!is_track_path("A/.hidden/c.mp3"));
        assert!(!is_track_path("A/c.sync-conflict-20260101-000000-ABC.mp3"));
        assert!(!is_track_path("A/c.txt"));
        assert!(is_track_path("Sub/Playlists/c.mp3"));
    }

    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn scan_applies_exclusions_and_dir_cover() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for p in [
            "Art/Alb/one.mp3",
            "Art/Alb/cover.jpg",
            "Art/Alb/notes.txt",
            "Art/Alb/one.sync-conflict-20260101-010101-AAAAAAA.mp3",
            "Playlists/p.mp3",
            ".tunemesh/requests/r.mp3",
            ".hidden/h.mp3",
            "root.flac",
        ] {
            let path = root.join(p);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"not really audio").unwrap();
        }
        let tracks = scan(root, &HashMap::new());
        let paths: Vec<_> = tracks.iter().map(|t| t.path.as_str()).collect();
        assert_eq!(paths, vec!["Art/Alb/one.mp3", "root.flac"]);
        assert_eq!(
            tracks[0].cover,
            CoverSource::File("Art/Alb/cover.jpg".into())
        );
        assert_eq!(tracks[1].album, UNKNOWN_ALBUM);
        assert_eq!(tracks[1].artist, UNKNOWN_ARTIST);

        assert!(source_id_index(root).is_empty());
        fs::write(root.join("Art/Alb/x [vid42].opus"), b"").unwrap();
        fs::write(root.join("Art/Alb/a [vid42].opus"), b"").unwrap();
        fs::write(root.join("Playlists/p [vid43].opus"), b"").unwrap();
        let index = source_id_index(root);
        assert_eq!(index.len(), 1);
        assert_eq!(index["vid42"], "Art/Alb/a [vid42].opus");
    }

    /// A device swapping a scanned directory for a symlink to an outside
    /// directory (renameat2 RENAME_EXCHANGE) while the scan runs must never
    /// make it list or read a file from outside the root.
    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn scan_survives_directory_symlink_swaps() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.mp3"), b"outside").unwrap();
        fs::write(outside.path().join("secret [leak].opus"), b"outside").unwrap();
        let lib = tempfile::tempdir().unwrap();
        let root = lib.path().to_path_buf();
        fs::create_dir_all(root.join("swap/Album")).unwrap();
        fs::write(root.join("swap/real.mp3"), b"x").unwrap();
        fs::write(root.join("swap/Album/inner.mp3"), b"x").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let swapper = {
            let (stop, root) = (stop.clone(), root.clone());
            std::thread::spawn(move || {
                let dir = fs::File::open(&root).unwrap();
                let mut n = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    rustix::fs::renameat_with(
                        &dir,
                        "swap",
                        &dir,
                        "link",
                        rustix::fs::RenameFlags::EXCHANGE,
                    )
                    .unwrap();
                    n += 1;
                }
                n
            })
        };
        for _ in 0..400 {
            for t in scan(&root, &HashMap::new()) {
                assert!(!t.path.contains("secret"), "read outside file: {}", t.path);
            }
            for (_, rel) in source_id_index(&root) {
                assert!(!rel.contains("secret"), "indexed outside file: {rel}");
            }
        }
        stop.store(true, Ordering::Relaxed);
        assert!(swapper.join().unwrap() > 100);
    }

    /// A 1500-level tree with two branches, scanned with an open-file
    /// limit of 64: the walk stops at `MAX_DEPTH` with a log line, holds at
    /// most one descriptor per level, finds the shallow tracks, and leaves
    /// descriptors for everything else. Runs in a child process because
    /// the limit is per process.
    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn deep_trees_never_exhaust_descriptors() {
        const CHILD: &str = "TUNEMESH_DEEP_TREE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "library::tests::deep_trees_never_exhaust_descriptors",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                out.status.success(),
                "{stderr}{}",
                String::from_utf8_lossy(&out.stdout)
            );
            assert!(stderr.contains("directories deep"), "{stderr}");
            return;
        }
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // Built through handles: whole paths would exceed PATH_MAX.
        for branch in ["a", "b"] {
            let mut d = Dir::open(root).unwrap();
            for level in 0..1500 {
                if level == 10 {
                    d.write_atomic(&format!("{branch}.mp3"), b"x").unwrap();
                }
                d = d.sub(&format!("{branch}{level}"), true).unwrap();
            }
            d.write_atomic("deep.mp3", b"x").unwrap();
        }
        let limit = getrlimit(Resource::Nofile);
        setrlimit(
            Resource::Nofile,
            Rlimit {
                current: Some(MAX_DEPTH as u64 + 30),
                maximum: limit.maximum,
            },
        )
        .unwrap();
        let tracks = scan(root, &HashMap::new());
        let names: Vec<_> = tracks
            .iter()
            .map(|t| t.path.rsplit('/').next().unwrap())
            .collect();
        assert_eq!(names, ["a.mp3", "b.mp3"]);
        assert_eq!(source_id_index(root).len(), 0);
        // Descriptors are all back: another 20 files open fine.
        let open: Vec<_> = (0..20)
            .map(|_| std::fs::File::open(root).unwrap())
            .collect();
        assert_eq!(open.len(), 20);
        // Removing the tree takes one descriptor per level.
        drop(open);
        setrlimit(
            Resource::Nofile,
            Rlimit {
                current: limit.maximum,
                maximum: limit.maximum,
            },
        )
        .unwrap();
        dir.close().unwrap();
    }

    /// Ogg CRC-32 (polynomial 0x04c11db7, no reflection, init 0).
    fn ogg_crc(data: &[u8]) -> u32 {
        let mut crc = 0u32;
        for &b in data {
            crc ^= u32::from(b) << 24;
            for _ in 0..8 {
                crc = if crc & 0x8000_0000 != 0 {
                    (crc << 1) ^ 0x04c1_1db7
                } else {
                    crc << 1
                };
            }
        }
        crc
    }

    /// One Ogg page holding one packet (< 255 bytes).
    fn ogg_page(header_type: u8, granule: u64, seq: u32, packet: &[u8]) -> Vec<u8> {
        let mut p = b"OggS\0".to_vec();
        p.push(header_type);
        p.extend_from_slice(&granule.to_le_bytes());
        p.extend_from_slice(&1u32.to_le_bytes()); // serial
        p.extend_from_slice(&seq.to_le_bytes());
        p.extend_from_slice(&[0; 4]); // CRC, filled in below
        p.push(1);
        p.push(packet.len() as u8);
        p.extend_from_slice(packet);
        let crc = ogg_crc(&p);
        p[22..26].copy_from_slice(&crc.to_le_bytes());
        p
    }

    /// An Ogg Opus file whose OpusHead claims `channels` channels (byte 37
    /// of the file, as in an ffmpeg-made file).
    fn opus_with_channels(channels: u8) -> Vec<u8> {
        let mut head = b"OpusHead".to_vec();
        head.extend_from_slice(&[1, channels]);
        head.extend_from_slice(&312u16.to_le_bytes());
        head.extend_from_slice(&48_000u32.to_le_bytes());
        head.extend_from_slice(&[0, 0, 0]);
        let mut tags = b"OpusTags".to_vec();
        tags.extend_from_slice(&4u32.to_le_bytes());
        tags.extend_from_slice(b"test");
        tags.extend_from_slice(&0u32.to_le_bytes());
        let mut f = ogg_page(2, 0, 0, &head);
        f.extend(ogg_page(0, 0, 1, &tags));
        f.extend(ogg_page(4, 48_000, 2, &[0xf8, 0xff, 0xfe]));
        assert_eq!(f[37], channels);
        f
    }

    /// R1-opus-b-1: lofty 0.25.4 panics on an Opus header with 0 channels.
    /// The file reads as unreadable (empty tags, no cover) and the scan
    /// still returns the other tracks. Uses a hand-made file, and an
    /// ffmpeg-made one with byte 37 set to 0 when ffmpeg is on `PATH`.
    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn zero_channel_opus_does_not_stop_the_scan() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("A/B")).unwrap();
        fs::write(root.join("A/B/Good.opus"), opus_with_channels(2)).unwrap();
        fs::write(root.join("A/B/Bad.opus"), opus_with_channels(0)).unwrap();
        let ffmpeg_made = root.join("A/B/Made.opus");
        let made = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=330:duration=1",
            ])
            .args(["-c:a", "libopus"])
            .arg(&ffmpeg_made)
            .status()
            .is_ok_and(|s| s.success());
        if made {
            let mut bytes = fs::read(&ffmpeg_made).unwrap();
            assert_eq!(&bytes[28..36], b"OpusHead");
            bytes[37] = 0;
            fs::write(&ffmpeg_made, bytes).unwrap();
        } else {
            eprintln!("ffmpeg not on PATH: only the hand-made file is tested");
        }
        // The bug is still in lofty (when this fails, lofty no longer
        // panics and the guard is only a safety net).
        let raw =
            std::panic::catch_unwind(|| lofty::read_from_path(root.join("A/B/Bad.opus")).is_ok());
        assert!(raw.is_err(), "lofty no longer panics on 0 channels");
        for bad in ["A/B/Bad.opus", "A/B/Made.opus"]
            .iter()
            .filter(|p| root.join(p).exists())
        {
            let empty =
                |t: TagInfo| t.title.is_none() && t.artists.is_empty() && t.duration_ms == 0;
            assert!(empty(read_tags(&root.join(bad))));
            assert!(read_embedded_cover(&root.join(bad)).is_none());
            let mut f = fs::File::open(root.join(bad)).unwrap();
            assert!(empty(read_tags_from(&mut f)));
            let mut f = fs::File::open(root.join(bad)).unwrap();
            assert!(read_embedded_cover_from(&mut f).is_none());
        }
        let tracks = scan(root, &HashMap::new());
        let paths: Vec<_> = tracks.iter().map(|t| t.path.as_str()).collect();
        let mut expected = vec!["A/B/Bad.opus", "A/B/Good.opus"];
        if made {
            expected.push("A/B/Made.opus");
        }
        assert_eq!(paths, expected);
        assert_eq!(tracks[0].title, "Bad");
    }

    /// R1-astra-3: a same-size rewrite within one second (only the
    /// nanoseconds of the modification time differ) is read again.
    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn scan_cache_compares_nanoseconds() {
        use std::time::{Duration, SystemTime};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("A/B")).unwrap();
        let path = root.join("A/B/song.mp3");
        fs::write(&path, b"xxxx").unwrap();
        let second = SystemTime::UNIX_EPOCH + Duration::from_secs(1_792_470_994);
        let set = |nanos: u32| {
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(second + Duration::from_nanos(nanos.into()))
                .unwrap()
        };
        set(281_060_366);
        let stale = |tracks: Vec<Track>| -> HashMap<String, Track> {
            tracks
                .into_iter()
                .map(|mut t| {
                    t.title = "stale".into();
                    (t.path.clone(), t)
                })
                .collect()
        };
        let first = scan(root, &HashMap::new());
        assert_eq!(first[0].mtime_nsec, 281_060_366);
        // Unchanged: the cached track is reused.
        let previous = stale(first);
        assert_eq!(scan(root, &previous)[0].title, "stale");
        // Same size, same second, other nanoseconds: read again.
        set(123_456_789);
        let again = scan(root, &previous);
        assert_eq!(again[0].title, "song");
        assert_eq!(
            (again[0].mtime, again[0].mtime_nsec),
            (1_792_470_994, 123_456_789)
        );
        // A cache written before `mtime_nsec` existed does not parse.
        let mut old = serde_json::to_value(&again[0]).unwrap();
        old.as_object_mut().unwrap().remove("mtime_nsec");
        assert!(serde_json::from_value::<Track>(old).is_err());
    }

    /// R2-opus-2: grouping is O(n log n): one 40,000-track album with
    /// shuffled track numbers builds in well under a second (it took 8 s
    /// when each artist track looked up its album position linearly).
    #[test]
    #[cfg_attr(miri, ignore = "too slow under Miri")]
    fn huge_album_builds_quickly() {
        let n = 40_000u32;
        let mut numbers: Vec<u32> = (1..=n).collect();
        fastrand::Rng::with_seed(7).shuffle(&mut numbers);
        let tracks: Vec<Track> = numbers
            .iter()
            .enumerate()
            .map(|(i, &no)| {
                let info = TagInfo {
                    title: Some(format!("Song {i}")),
                    artists: vec!["One Artist".into()],
                    album: Some("One Album".into()),
                    track_number: Some(no),
                    ..TagInfo::default()
                };
                make_track(&format!("A/B/{i:05}.mp3"), info, None, (0, 0), 0)
            })
            .collect();
        let start = std::time::Instant::now();
        let lib = Library::new(tracks);
        let took = start.elapsed();
        // Generous for debug builds and busy machines (release: ~30 ms).
        assert!(
            took < std::time::Duration::from_secs(if cfg!(debug_assertions) { 3 } else { 1 }),
            "{took:?}"
        );
        assert_eq!(lib.albums.len(), 1);
        let album = &lib.albums[0].tracks;
        assert_eq!(lib.tracks[album[0]].track_number, Some(1));
        assert_eq!(lib.tracks[album[n as usize - 1]].track_number, Some(n));
        assert_eq!(lib.artists[0].tracks, *album);
    }

    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn scan_ignores_symlinks() {
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.mp3"), b"x").unwrap();
        fs::create_dir(outside.path().join("Dir")).unwrap();
        fs::write(outside.path().join("Dir/song.mp3"), b"x").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("Art/Alb")).unwrap();
        fs::write(root.join("Art/Alb/real.mp3"), b"x").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.mp3"),
            root.join("Art/Alb/link.mp3"),
        )
        .unwrap();
        std::os::unix::fs::symlink(outside.path().join("Dir"), root.join("Linked")).unwrap();
        let tracks = scan(root, &HashMap::new());
        let paths: Vec<_> = tracks.iter().map(|t| t.path.as_str()).collect();
        assert_eq!(paths, vec!["Art/Alb/real.mp3"]);
    }

    #[test]
    fn library_groups_albums_and_artists() {
        let mk = |path: &str, album_artist: Option<&str>, artists: &[&str], album: &str, n: u32| {
            let info = TagInfo {
                title: Some(format!("T{n}")),
                artists: artists.iter().map(|s| s.to_string()).collect(),
                album: Some(album.into()),
                album_artist: album_artist.map(str::to_owned),
                track_number: Some(n),
                ..Default::default()
            };
            make_track(path, info, None, (n as i64, 0), 0)
        };
        let lib = Library::new(vec![
            mk("a/2.mp3", Some("VA"), &["X"], "Comp", 2),
            mk("a/1.mp3", Some("VA"), &["Y"], "Comp", 1),
            mk("b/1.mp3", None, &["Z", "W"], "Solo", 1),
        ]);
        assert_eq!(lib.albums.len(), 2);
        let comp = &lib.albums[lib.album_index(&album_key("VA", "Comp")).unwrap()];
        let titles: Vec<_> = comp
            .tracks
            .iter()
            .map(|&i| lib.tracks[i].title.as_str())
            .collect();
        assert_eq!(titles, vec!["T1", "T2"]);
        let names: Vec<_> = lib.artists.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["VA", "Z"]);
        let r = lib.search(&Query::new("w solo"));
        assert_eq!(r.tracks.len(), 1);
    }

    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn cached_file_matches_raw_file_across_head_middle_and_tail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blob.bin");
        let total_len = HEAD_CACHE_BYTES + 40_000 + TAIL_CACHE_BYTES;
        let data: Vec<u8> = (0..total_len)
            .map(|i| ((i * 31 + 7) & 0xff) as u8)
            .collect();
        fs::write(&path, &data).unwrap();
        let file = fs::File::open(&path).unwrap();
        let mut scratch = FileScratch::default();
        let mut cached = CachedFile::new(&file, data.len() as u64, &mut scratch).unwrap();

        // Read across head -> middle -> tail boundary, plus seeks.
        for &(offset, len) in &[
            (0usize, 64usize),
            (HEAD_CACHE_BYTES - 16, 64),
            (HEAD_CACHE_BYTES + 12_345, 512),
            (total_len - TAIL_CACHE_BYTES - 32, 96),
            (total_len - 128, 128),
            (total_len - 10, 64),
        ] {
            assert_eq!(
                cached.seek(SeekFrom::Start(offset as u64)).unwrap(),
                offset as u64
            );
            let mut got = Vec::new();
            let mut want = len;
            while want > 0 {
                let mut tmp = vec![0u8; want];
                let n = cached.read(&mut tmp).unwrap();
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&tmp[..n]);
                want -= n;
            }
            let end = (offset + len).min(total_len);
            assert_eq!(got, data[offset..end], "offset={offset} len={len}");
        }
        assert_eq!(
            cached.seek(SeekFrom::End(-16)).unwrap(),
            (total_len - 16) as u64
        );
        assert!(cached.seek(SeekFrom::Start(0)).is_ok());
        assert!(cached.seek(SeekFrom::Current(-1)).is_err());
        assert_eq!(cached.stream_position().unwrap(), 0);
        assert!(cached.seek(SeekFrom::Start(u64::MAX)).is_err());
        assert_eq!(cached.stream_position().unwrap(), 0);
        assert!(cached.seek(SeekFrom::Start(i64::MAX as u64 + 1)).is_err());
        assert_eq!(cached.stream_position().unwrap(), 0);
        assert_eq!(cached.seek(SeekFrom::Start(16)).unwrap(), 16);
        assert!(cached.seek(SeekFrom::Current(i64::MAX)).is_err());
        assert_eq!(cached.stream_position().unwrap(), 16);
        assert_eq!(
            cached
                .seek(SeekFrom::Start(total_len as u64 + 100))
                .unwrap(),
            total_len as u64 + 100
        );
        let mut buf = [0u8; 8];
        assert_eq!(cached.read(&mut buf).unwrap(), 0);
    }

    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn cached_file_handles_concurrent_truncation_without_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shrink.bin");
        let total_len = HEAD_CACHE_BYTES + 40_000 + TAIL_CACHE_BYTES;
        let data: Vec<u8> = (0..total_len).map(|i| (i & 0xff) as u8).collect();
        fs::write(&path, &data).unwrap();
        let file = fs::File::open(&path).unwrap();
        let mut scratch = FileScratch::default();
        let mut cached = CachedFile::new(&file, data.len() as u64, &mut scratch).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(0)
            .unwrap();
        // Middle and unloaded tail return EOF cleanly after truncation.
        cached
            .seek(SeekFrom::Start(HEAD_CACHE_BYTES as u64 + 10))
            .unwrap();
        let mut buf = [0u8; 32];
        assert_eq!(cached.read(&mut buf).unwrap(), 0);
        cached
            .seek(SeekFrom::Start((total_len - 16) as u64))
            .unwrap();
        assert_eq!(cached.read(&mut buf).unwrap(), 0);
        // Captured head snapshot remains consistent with the open-time fstat.
        cached.seek(SeekFrom::Start(0)).unwrap();
        assert_eq!(cached.read(&mut buf).unwrap(), 32);
        assert_eq!(buf, data[..32]);
    }

    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn read_tags_from_respects_caller_file_position() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tagged.opus");
        let mut head = b"OpusHead".to_vec();
        head.extend_from_slice(&[1, 2]);
        head.extend_from_slice(&312u16.to_le_bytes());
        head.extend_from_slice(&48_000u32.to_le_bytes());
        head.extend_from_slice(&[0, 0, 0]);
        let mut tags = b"OpusTags".to_vec();
        tags.extend_from_slice(&4u32.to_le_bytes());
        tags.extend_from_slice(b"test");
        tags.extend_from_slice(&1u32.to_le_bytes());
        let comment = b"TITLE=Seek Check";
        tags.extend_from_slice(&(comment.len() as u32).to_le_bytes());
        tags.extend_from_slice(comment);
        let mut ogg = ogg_page(2, 0, 0, &head);
        ogg.extend(ogg_page(0, 0, 1, &tags));
        ogg.extend(ogg_page(4, 48_000, 2, &[0xf8, 0xff, 0xfe]));
        fs::write(&path, &ogg).unwrap();
        let mut file = fs::File::open(&path).unwrap();
        file.seek(SeekFrom::End(0)).unwrap();
        let at_eof = read_tags_from(&mut file);
        assert_eq!(at_eof.title, None);
        file.seek(SeekFrom::Start(0)).unwrap();
        let from_start = read_tags_from(&mut file);
        assert_eq!(from_start.title.as_deref(), Some("Seek Check"));
    }

    #[test]
    fn album_key_collision_keeps_distinct_folds_and_recent_artists() {
        let mk = |path: &str, title: &str, artist: &str, album: &str, mtime: i64| {
            let info = TagInfo {
                title: Some(title.into()),
                artists: vec![artist.into()],
                album: Some(album.into()),
                ..Default::default()
            };
            make_track(path, info, None, (mtime, 0), 10)
        };
        let lib = Library::new(vec![
            mk("a/1.mp3", "First", "Alpha", "Beta\u{1f}Gamma", 100),
            mk("b/2.mp3", "Second", "Alpha\u{1f}Beta", "Gamma", 200),
        ]);
        // Both collide on album_key("Alpha", "Beta\x1fGamma") == album_key("Alpha\x1fBeta", "Gamma").
        assert_eq!(lib.albums.len(), 1);
        assert_eq!(lib.artists.len(), 2);
        // Artist folding and sorting match each artist's own name.
        assert_eq!(lib.artists[0].name, "Alpha");
        assert_eq!(lib.artists[1].name, "Alpha\u{1f}Beta");
        let r_artist = lib.search(&Query::new("alpha\u{1f}beta"));
        assert_eq!(r_artist.artists.len(), 1);
        assert_eq!(lib.artists[r_artist.artists[0]].name, "Alpha\u{1f}Beta");
        // Track folding uses each track's own album, not the colliding album's name.
        let r_track = lib.search(&Query::new("second gamma"));
        assert_eq!(r_track.tracks.len(), 1);
        assert_eq!(lib.tracks[r_track.tracks[0]].title, "Second");
        let r_wrong = lib.search(&Query::new("second beta\u{1f}gamma"));
        assert!(r_wrong.tracks.is_empty());
        // Home recent_artists visits both artists from the colliding album.
        let recent = lib.recently_added_albums();
        assert!(lib.recent_artists(&recent, 0).is_empty());
        let artists: Vec<&str> = lib
            .recent_artists(&recent, 12)
            .into_iter()
            .map(|i| lib.artists[i].name.as_str())
            .collect();
        assert_eq!(artists, vec!["Alpha", "Alpha\u{1f}Beta"]);
        // Ordinary non-colliding album also honours limit == 0.
        let plain = Library::new(vec![mk("c/1.mp3", "Plain", "Solo", "Album", 300)]);
        assert!(
            plain
                .recent_artists(&plain.recently_added_albums(), 0)
                .is_empty()
        );
    }

    #[test]
    fn queued_batch_guards_settle_when_worker_unwinds() {
        let progress = (
            Mutex::new(PoolProgress {
                pending_batches: 0,
                failed: 0,
            }),
            Condvar::new(),
        );
        let (tx, rx) = mpsc::sync_channel::<BatchGuard<'_>>(SCAN_CHANNEL_CAPACITY);
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let (panic_tx, panic_rx) = mpsc::channel::<()>();

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            std::thread::scope(|scope| {
                scope.spawn(move || {
                    let _first = rx.recv().unwrap();
                    started_tx.send(()).unwrap();
                    panic_rx.recv().unwrap();
                    panic!("simulated worker unwind with queued batch");
                });
                tx.send(BatchGuard::new(&progress, 2)).unwrap();
                started_rx.recv().unwrap();
                tx.send(BatchGuard::new(&progress, 3)).unwrap();
                panic_tx.send(()).unwrap();
                // Keep `tx` alive while waiting, matching `drain_and_reclaim`
                // during `walk`: dropping `rx` on worker unwind must settle
                // both the active and queued batch guards.
                let (lock, cvar) = &progress;
                let mut state = lock.lock().unwrap();
                while state.pending_batches > 0 {
                    state = cvar.wait(state).unwrap();
                }
                drop(state);
                drop(tx);
            });
        }));
        let err = res.expect_err("worker unwind must propagate from scope");
        let msg = err.downcast_ref::<&str>().copied().unwrap_or_default();
        assert_eq!(msg, "simulated worker unwind with queued batch");
        let state = progress.0.lock().unwrap();
        assert_eq!(state.pending_batches, 0);
        assert_eq!(state.failed, 5);
    }

    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn failed_opens_near_limit_do_not_exclude_later_tracks() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        // Nest `sub` under `a` so DFS always visits `a` before `a/sub`
        // regardless of filesystem readdir order.
        let a = dir.path().join("a");
        let sub = a.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(a.join("01.mp3"), b"x").unwrap();
        fs::write(a.join("02.mp3"), b"x").unwrap();
        let unreadable = a.join("03.mp3");
        fs::write(&unreadable, b"x").unwrap();
        fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
        fs::write(sub.join("04.mp3"), b"x").unwrap();
        fs::write(sub.join("05.mp3"), b"x").unwrap();

        // Only verify when the OS actually denies opening mode 000 (non-root).
        let denied = fs::File::open(&unreadable).is_err();
        let tracks_boundary = scan_with_limit(dir.path(), &HashMap::new(), 3);
        let tracks_parallel = scan_with_limit(dir.path(), &HashMap::new(), 4);
        let _ = fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o600));
        if denied {
            let paths_boundary: Vec<&str> =
                tracks_boundary.iter().map(|t| t.path.as_str()).collect();
            assert_eq!(paths_boundary.len(), 3);
            assert!(paths_boundary.contains(&"a/01.mp3"));
            assert!(paths_boundary.contains(&"a/02.mp3"));
            assert!(
                paths_boundary.contains(&"a/sub/04.mp3")
                    || paths_boundary.contains(&"a/sub/05.mp3")
            );
            let paths_parallel: Vec<&str> =
                tracks_parallel.iter().map(|t| t.path.as_str()).collect();
            assert_eq!(
                paths_parallel,
                vec!["a/01.mp3", "a/02.mp3", "a/sub/04.mp3", "a/sub/05.mp3"]
            );
        } else {
            assert_eq!(tracks_boundary.len(), 3);
            assert_eq!(tracks_parallel.len(), 4);
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "spawns subprocess and lowers RLIMIT_NPROC")]
    fn scan_survives_thread_creation_failure() {
        const CHILD: &str = "TUNEMESH_NPROC_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let exe = std::env::current_exe().unwrap();
            let out = std::process::Command::new(exe)
                .env(CHILD, "1")
                .args([
                    "--exact",
                    "library::tests::scan_survives_thread_creation_failure",
                    "--nocapture",
                ])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}{}",
                String::from_utf8_lossy(&out.stderr),
                String::from_utf8_lossy(&out.stdout)
            );
            return;
        }
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("Artist").join("Album");
        fs::create_dir_all(&sub).unwrap();
        for i in 0..8 {
            fs::write(sub.join(format!("t{i:02}.mp3")), b"x").unwrap();
        }
        let limit = getrlimit(Resource::Nproc);
        let _ = setrlimit(
            Resource::Nproc,
            Rlimit {
                current: Some(1),
                maximum: limit.maximum,
            },
        );
        let tracks = scan(dir.path(), &HashMap::new());
        let _ = setrlimit(
            Resource::Nproc,
            Rlimit {
                current: limit.maximum,
                maximum: limit.maximum,
            },
        );
        assert_eq!(tracks.len(), 8);
    }

    #[test]
    #[cfg_attr(miri, ignore = "spawns subprocess and lowers RLIMIT_NOFILE")]
    fn parallel_deep_tree_never_exhausts_descriptors() {
        const CHILD: &str = "TUNEMESH_PARALLEL_NOFILE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let exe = std::env::current_exe().unwrap();
            let out = std::process::Command::new(exe)
                .env(CHILD, "1")
                .args([
                    "--exact",
                    "library::tests::parallel_deep_tree_never_exhausts_descriptors",
                    "--nocapture",
                ])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}{}",
                String::from_utf8_lossy(&out.stderr),
                String::from_utf8_lossy(&out.stdout)
            );
            return;
        }
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut expected = 0usize;
        for branch in ["a", "b"] {
            let mut d = Dir::open(root).unwrap();
            for level in 0..MAX_DEPTH {
                if level % 8 == 0 {
                    for k in 0..6 {
                        d.write_atomic(&format!("{branch}_{level}_{k}.mp3"), b"x")
                            .unwrap();
                        expected += 1;
                    }
                }
                d = d.sub(&format!("{branch}{level}"), true).unwrap();
            }
        }
        let limit = getrlimit(Resource::Nofile);
        setrlimit(
            Resource::Nofile,
            Rlimit {
                current: Some(MAX_DEPTH as u64 + 30),
                maximum: limit.maximum,
            },
        )
        .unwrap();
        let tracks = scan(root, &HashMap::new());
        assert_eq!(tracks.len(), expected);
        setrlimit(
            Resource::Nofile,
            Rlimit {
                current: limit.maximum,
                maximum: limit.maximum,
            },
        )
        .unwrap();
        dir.close().unwrap();
    }

    #[test]
    fn search_ranking_preserves_stable_order() {
        let mk = |path: &str, title: &str, album: &str| {
            let info = TagInfo {
                title: Some(title.into()),
                artists: vec!["Alpha".into()],
                album: Some(album.into()),
                ..Default::default()
            };
            make_track(path, info, None, (0, 0), 0)
        };
        let lib = Library::new(vec![
            mk("a/1.mp3", "Other", "Sun"),
            mk("a/2.mp3", "In The Sun", "Misc"),
            mk("a/3.mp3", "Sunrise", "Misc"),
            mk("a/4.mp3", "Sun", "Misc"),
            mk("a/5.mp3", "Sunset", "Misc"),
            mk("a/6.mp3", "My Sun", "Misc"),
        ]);
        let r = lib.search(&Query::new("sun"));
        let titles: Vec<&str> = r
            .tracks
            .iter()
            .map(|&i| lib.tracks[i].title.as_str())
            .collect();
        assert_eq!(
            titles,
            vec!["Sun", "Sunrise", "Sunset", "In The Sun", "My Sun", "Other"]
        );
    }
}
