//! Merging playlist conflict copies (contract: "Playlist conflict copies").
//!
//! When two devices change one playlist before Syncthing syncs either
//! change, Syncthing keeps one version and renames the other to
//! `<Name>.sync-conflict-<date>-<time>-<ID7>.m3u8`. `merge_conflicts` merges
//! such copies back with a three-way merge against this device's base
//! (`Bases`), so neither edit is lost and removals stay removed.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::fsx::Kind;
use crate::limits::MAX_PLAYLIST_BYTES;
use crate::playlist::{self, Entries, Playlist, PlaylistEntry, serialize};

/// A copy whose name is not this device's short ID is merged once it is
/// this old.
pub const MERGE_AFTER: Duration = Duration::from_secs(10 * 60);

/// At most this many copies of one playlist are merged in one pass; the
/// rest wait for the next pass.
pub const MAX_COPIES_PER_PASS: usize = 32;

/// FNV-1a, 64 bits: a stable hash for names and own-write markers.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A file name for per-device data about the library at `root`, kept
/// outside it (bases, the worker's unwritten statuses): a hash of its path.
pub fn library_key(root: &Path) -> String {
    format!("{:016x}", fnv(root.as_os_str().as_encoded_bytes()))
}

/// This device's bases of one library's playlists: the version each
/// playlist had before this device's own edits since it last saw another
/// device's version (contract: "Playlist conflict copies", Base). Kept
/// outside the library, never synced: `<state dir>/playlist-base/<library>/`
/// with `<Name>.m3u8` (the base) and `<Name>.own` (a hash of what this
/// device wrote last). Errors are ignored: without a base, a merge falls
/// back to a union.
#[derive(Debug, Clone)]
pub struct Bases {
    dir: Option<PathBuf>,
    root: PathBuf,
}

/// This user's per-device TuneMesh state directory outside any library:
/// `$XDG_STATE_HOME/tunemesh`, default `~/.local/state/tunemesh`; none
/// when neither variable is set.
pub fn state_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|h| h.join(".local/state"))
        })
        .map(|s| s.join("tunemesh"))
}

impl Bases {
    /// Bases under `state_dir()`, shared by the desktop app and a worker of
    /// the same user; none when there is no state directory.
    pub fn new(root: &Path) -> Self {
        match state_dir() {
            Some(s) => Self::in_dir(&s, root),
            None => Self::none(),
        }
    }

    /// Bases under `state_dir` (the app's per-device state directory).
    pub fn in_dir(state_dir: &Path, root: &Path) -> Self {
        Self {
            dir: Some(state_dir.join("playlist-base").join(library_key(root))),
            root: root.to_owned(),
        }
    }

    /// No bases: every merge falls back to a union.
    pub fn none() -> Self {
        Self {
            dir: None,
            root: PathBuf::new(),
        }
    }

    fn path(&self, name: &str, ext: &str) -> Option<PathBuf> {
        // Playlist names are file names (no `/`), as in `Playlists/`.
        if name.is_empty() || name.contains('/') || name.starts_with('.') {
            return None;
        }
        Some(self.dir.as_ref()?.join(format!("{name}.{ext}")))
    }

    fn read_limited(path: &Path, max: u64) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        File::open(path)
            .ok()?
            .take(max + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() as u64 <= max).then_some(bytes)
    }

    fn put(path: Option<PathBuf>, bytes: &[u8]) {
        if let Some(p) = path
            && let Err(e) = crate::atomic::write(&p, bytes)
        {
            eprintln!("tunemesh: keeping playlist base {}: {e}", p.display());
        }
    }

    /// The base of `name`, read with the playlist limits.
    pub fn base(&self, name: &str) -> Option<Entries> {
        let bytes = Self::read_limited(&self.path(name, "m3u8")?, MAX_PLAYLIST_BYTES)?;
        playlist::parse_bytes(&bytes, &self.root).ok()
    }

    fn own(&self, name: &str) -> Option<u64> {
        let bytes = Self::read_limited(&self.path(name, "own")?, 16)?;
        u64::from_str_radix(std::str::from_utf8(&bytes).ok()?, 16).ok()
    }

    /// Before an edit of `name`, which re-read `entries`: they become the
    /// base unless they are exactly what this device wrote last.
    pub(crate) fn before_edit(&self, name: &str, entries: &Entries) {
        if self.dir.is_none() {
            return;
        }
        let text = serialize(entries, &|_| None);
        if self.own(name) != Some(fnv(text.as_bytes())) {
            Self::put(self.path(name, "m3u8"), text.as_bytes());
        }
    }

    /// After this device wrote `text` as `name`.
    pub(crate) fn wrote(&self, name: &str, text: &str) {
        Self::put(
            self.path(name, "own"),
            format!("{:016x}", fnv(text.as_bytes())).as_bytes(),
        );
    }

    /// After a merge wrote `text`: it is the new base.
    fn merged(&self, name: &str, text: &str) {
        Self::put(self.path(name, "m3u8"), text.as_bytes());
        self.wrote(name, text);
    }

    pub(crate) fn rename(&self, old: &str, new: &str) {
        for ext in ["m3u8", "own"] {
            if let (Some(from), Some(to)) = (self.path(old, ext), self.path(new, ext)) {
                let _ = std::fs::rename(from, to);
            }
        }
    }

    pub(crate) fn remove(&self, name: &str) {
        for ext in ["m3u8", "own"] {
            if let Some(p) = self.path(name, ext) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

fn intern_entries<'a>(
    e: &'a Entries,
    slot: usize,
    ids: &mut HashMap<&'a str, u32>,
    counts: &mut Vec<[u32; 3]>,
) -> Vec<u32> {
    let mut out = Vec::with_capacity(e.len());
    for x in e.iter() {
        let k = x.key();
        let id = if let Some(&id) = ids.get(k) {
            id
        } else {
            let id = counts.len() as u32;
            ids.insert(k, id);
            counts.push([0, 0, 0]);
            id
        };
        counts[id as usize][slot] += 1;
        out.push(id);
    }
    out
}

const MAX_INTERN_INITIAL_CAP: usize = 65_536;

/// The three-way merge of the contract (steps 1 to 3): `winner` and `copy`
/// merged against `base` (`None`: no base, a union).
pub fn merge(base: Option<&Entries>, winner: &Entries, copy: &Entries) -> Entries {
    // Intern every unique entry key once into a dense u32 id so counting,
    // reorder checks and anchor matching all run on flat vectors instead of
    // re-hashing strings across multiple HashMaps.
    let cap = winner.len().max(copy.len()).min(MAX_INTERN_INITIAL_CAP);
    let mut ids: HashMap<&str, u32> = HashMap::with_capacity(cap);
    let mut counts: Vec<[u32; 3]> = Vec::with_capacity(cap); // [base, winner, copy]
    let w_ids = intern_entries(winner, 1, &mut ids, &mut counts);
    let c_ids = intern_entries(copy, 2, &mut ids, &mut counts);
    let b_ids = base.map(|b| intern_entries(b, 0, &mut ids, &mut counts));
    drop(ids);

    // Step 2: whether a side changed the order of the keys whose count it
    // kept.
    let reordered = |side_ids: &[u32], slot: usize| {
        let Some(b_ids) = b_ids.as_deref() else {
            return false;
        };
        let same = |&&id: &&u32| {
            let c = counts[id as usize];
            c[slot] == c[0]
        };
        !side_ids.iter().filter(same).eq(b_ids.iter().filter(same))
    };
    let from_copy = reordered(&c_ids, 2) && !reordered(&w_ids, 1);
    let (start, start_ids, other, other_ids) = if from_copy {
        (copy, &c_ids, winner, &w_ids)
    } else {
        (winner, &w_ids, copy, &c_ids)
    };
    drop(b_ids);

    // Step 1: how many entries each key gets, stored as remaining quota.
    let mut remaining: Vec<u32> = counts
        .into_iter()
        .map(|[b, w, c]| {
            if w >= b && c >= b {
                w.max(c)
            } else if w <= b && c <= b {
                w.min(c)
            } else {
                w.saturating_add(c).saturating_sub(b)
            }
        })
        .collect();
    let num_keys = remaining.len();

    // Kept entries from `start`, plus an intrusive FIFO queue per key id so
    // Step 3 matches occurrences in order without per-key Vec allocations.
    let mut kept: Vec<PlaylistEntry<'_>> = Vec::with_capacity(start.len());
    let mut pos_next: Vec<u32> = Vec::with_capacity(start.len());
    let mut pos_head: Vec<u32> = vec![u32::MAX; num_keys];
    let mut pos_tail: Vec<u32> = vec![u32::MAX; num_keys];
    let mut out_text_bytes = 0usize;
    for (e, &id) in start.iter().zip(start_ids.iter()) {
        let rem = &mut remaining[id as usize];
        if *rem > 0 {
            *rem -= 1;
            let idx = kept.len() as u32;
            kept.push(e);
            pos_next.push(u32::MAX);
            out_text_bytes += e.key().len() + e.label().map_or(0, str::len);
            let k = id as usize;
            if pos_head[k] == u32::MAX {
                pos_head[k] = idx;
                pos_tail[k] = idx;
            } else {
                pos_next[pos_tail[k] as usize] = idx;
                pos_tail[k] = idx;
            }
        }
    }
    drop(pos_tail);

    // Step 3: entries still missing, from the other side, each after its
    // anchor. Slot 0 is the top, slot i + 1 is after kept entry i.
    let mut inserted: Vec<(usize, PlaylistEntry<'_>)> = Vec::new();
    let mut anchor = 0usize;
    for (e, &id) in other.iter().zip(other_ids.iter()) {
        let k = id as usize;
        let head = pos_head[k];
        if head != u32::MAX {
            pos_head[k] = pos_next[head as usize];
            anchor = head as usize + 1;
        } else if remaining[k] > 0 {
            remaining[k] -= 1;
            out_text_bytes += e.key().len() + e.label().map_or(0, str::len);
            inserted.push((anchor, e));
        }
    }
    // Stable: entries inserted at one slot keep their order.
    inserted.sort_by_key(|(slot, _)| *slot);
    let mut out = Entries::with_capacity(out_text_bytes, kept.len() + inserted.len());
    let mut ins = inserted.into_iter().peekable();
    for slot in 0..=kept.len() {
        while let Some((_, e)) = ins.next_if(|(s, _)| *s == slot) {
            out.push_entry(e);
        }
        if let Some(e) = kept.get(slot) {
            out.push_entry(*e);
        }
    }
    out
}

/// The text a merge writes: the writers' format from the entries' own
/// `#EXTINF` data, without looking anything up, so every device writes the
/// same bytes.
pub fn merged_text(entries: &Entries) -> String {
    serialize(entries, &|_| None)
}

/// A conflict copy's playlist name and the short device ID in its name, if
/// `file` is exactly `<Name>.sync-conflict-<8 digits>-<6 digits>-<ID7>.m3u8`.
pub fn conflict_copy(file: &str) -> Option<(&str, &str)> {
    let rest = file.strip_suffix(".m3u8")?;
    let (name, suffix) = rest.rsplit_once(".sync-conflict-")?;
    let b = suffix.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    let ok = !name.is_empty()
        && b.len() == 8 + 1 + 6 + 1 + 7
        && digits(0..8)
        && b[8] == b'-'
        && digits(9..15)
        && b[15] == b'-'
        && b[16..]
            .iter()
            .all(|c| c.is_ascii_uppercase() || (b'2'..=b'7').contains(c));
    ok.then(|| (name, &suffix[16..]))
}

/// Merges the conflict copies in `Playlists/` that are due (contract: "Who
/// merges"): at once those naming `own_device_id`'s short form (the first 7
/// characters of this device's Syncthing ID, when known; Syncthing names a
/// copy after the device that made the winning version), others once their
/// modification time is `MERGE_AFTER` before `now`. Each playlist is merged
/// under the `Playlists/` lock, at most `MAX_COPIES_PER_PASS` of its copies
/// (the first in byte order) per call; returns the playlists merged into,
/// each with its result (an error leaves its files as they were).
pub fn merge_conflicts(
    root: &Path,
    bases: &Bases,
    own_device_id: Option<&str>,
    now: SystemTime,
) -> Vec<(String, io::Result<()>)> {
    let Ok(dir) = playlist::open_dir(root, false) else {
        return Vec::new();
    };
    let own = own_device_id.and_then(|id| id.get(..7));
    let old_enough = |file: &str| {
        dir.metadata(file).is_ok_and(|m| {
            let mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(m.mtime.max(0) as u64);
            now.duration_since(mtime)
                .is_ok_and(|age| age >= MERGE_AFTER)
        })
    };
    // Due copies by playlist name, each list in byte order.
    let mut due: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (file, kind) in dir.entries().unwrap_or_default() {
        if kind != Kind::File {
            continue;
        }
        let Some((name, id)) = conflict_copy(&file) else {
            continue;
        };
        if own == Some(id) || old_enough(&file) {
            due.entry(name.to_owned()).or_default().push(file.clone());
        }
    }
    due.into_iter()
        .map(|(name, mut copies)| {
            copies.sort();
            let later = copies.len() > MAX_COPIES_PER_PASS;
            copies.truncate(MAX_COPIES_PER_PASS);
            let result = merge_copies(root, bases, &name, &copies, later);
            (name, result)
        })
        .collect()
}

/// Merges `copies` (file names, in order) into the playlist `name`: each
/// into the result of the ones before it, in memory, then writes the
/// playlist once and deletes the copies merged. A copy that cannot be read,
/// or whose merge would be over the limits, is skipped and stays (until it
/// can be merged or someone deletes it); the first such error is returned.
/// The merged playlist becomes the base only when no copy stays (none was
/// skipped, and `later`, more copies left for the next pass, is false), so
/// the copies still to merge keep the same base.
fn merge_copies(
    root: &Path,
    bases: &Bases,
    name: &str,
    copies: &[String],
    later: bool,
) -> io::Result<()> {
    let _lock = playlist::lock(root)?;
    let dir = playlist::open_dir(root, false)?;
    let file_name = format!("{name}.m3u8");
    if !dir.is_file(&file_name) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("“{name}” no longer exists"),
        ));
    }
    let base = bases.base(name);
    let mut current = Playlist::read(root, name)?.entries;
    let mut merged: Vec<&str> = Vec::new();
    let mut text = None;
    let mut result = Ok(());
    for file in copies {
        // Merged meanwhile by another process on this machine.
        if !dir.is_file(file) {
            continue;
        }
        let copy_name = &file[..file.len() - ".m3u8".len()];
        let step = Playlist::read(root, copy_name).and_then(|copy| {
            let mut entries = merge(base.as_ref(), &current, &copy.entries);
            // What the next copy would have read back from the file.
            entries.drop_line_breaks();
            let t = playlist::checked_text(&entries, &|_| None)?;
            Ok((entries, t))
        });
        match step {
            Ok((entries, t)) => {
                current = entries;
                text = Some(t);
                merged.push(file);
            }
            Err(e) => {
                if result.is_ok() {
                    result = Err(e);
                }
            }
        }
    }
    if let Some(text) = text {
        dir.write_atomic(&file_name, text.as_bytes())?;
        for file in merged {
            // Gone already (another device merged it too and Syncthing
            // applied its deletion during this pass): deleted all the same.
            if let Err(e) = dir.remove_file(file)
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(e);
            }
        }
        if later || result.is_err() {
            bases.wrote(name, &text);
        } else {
            bases.merged(name, &text);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn vectors() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/test-vectors/playlist-merge")
    }

    fn entries(bytes: &[u8]) -> Entries {
        playlist::parse_bytes(bytes, Path::new("/r")).unwrap()
    }

    /// The shared cases in `docs/test-vectors/playlist-merge/`.
    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn shared_test_vectors() {
        let mut cases = 0;
        for case in fs::read_dir(vectors()).unwrap() {
            let case = case.unwrap().path();
            if !case.is_dir() {
                continue;
            }
            let read = |f: &str| fs::read(case.join(f)).ok().map(|b| entries(&b));
            let base = read("base.m3u8");
            let merged = merge(
                base.as_ref(),
                &read("winner.m3u8").unwrap(),
                &read("copy.m3u8").unwrap(),
            );
            let expected = fs::read_to_string(case.join("merged.m3u8")).unwrap();
            assert_eq!(merged_text(&merged), expected, "{}", case.display());
            cases += 1;
        }
        assert!(cases >= 8);
    }

    /// The shared cases in `docs/test-vectors/playlist-copies/`: passes over
    /// several copies, with the playlist, the base and the copies left
    /// after each.
    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn shared_copy_pass_vectors() {
        let cases = vectors().join("../playlist-copies");
        let mut n = 0;
        for case in fs::read_dir(&cases).unwrap() {
            let case = case.unwrap().path();
            if !case.is_dir() {
                continue;
            }
            let lib = tempfile::tempdir().unwrap();
            let state = tempfile::tempdir().unwrap();
            let root = lib.path();
            let bases = Bases::in_dir(state.path(), root);
            let lists = playlist::playlists_dir(root);
            fs::create_dir_all(&lists).unwrap();
            // Bytes only: `fs::copy` keeps the mode, and the vectors are
            // read-only in the Nix store.
            fs::write(
                lists.join("Mix.m3u8"),
                fs::read(case.join("Mix.m3u8")).unwrap(),
            )
            .unwrap();
            bases.merged("Mix", &fs::read_to_string(case.join("base.m3u8")).unwrap());
            for pass in 1.. {
                let copies = case.join(format!("pass-{pass}"));
                if !copies.is_dir() {
                    break;
                }
                for copy in fs::read_dir(&copies).unwrap() {
                    let copy = copy.unwrap();
                    // Replaces a copy left from the pass before.
                    fs::write(lists.join(copy.file_name()), fs::read(copy.path()).unwrap())
                        .unwrap();
                }
                merge_conflicts(root, &bases, Some("AAAAAAA"), SystemTime::now());
                let expected = case.join(format!("pass-{pass}-expected"));
                let what = format!("{} pass {pass}", case.display());
                assert_eq!(
                    fs::read_to_string(lists.join("Mix.m3u8")).unwrap(),
                    fs::read_to_string(expected.join("Mix.m3u8")).unwrap(),
                    "{what}: playlist"
                );
                assert_eq!(
                    fs::read_to_string(bases.path("Mix", "m3u8").unwrap()).unwrap(),
                    fs::read_to_string(expected.join("base.m3u8")).unwrap(),
                    "{what}: base"
                );
                let mut left: Vec<String> = fs::read_dir(&lists)
                    .unwrap()
                    .map(|e| e.unwrap().file_name().into_string().unwrap())
                    .filter(|f| f != "Mix.m3u8")
                    .collect();
                left.sort();
                let want = fs::read_to_string(expected.join("left.txt")).unwrap();
                assert_eq!(
                    left,
                    want.lines().collect::<Vec<_>>(),
                    "{what}: copies left"
                );
            }
            n += 1;
        }
        assert!(n >= 1);
    }

    fn lines(keys: &str) -> String {
        let mut s = String::from("#EXTM3U\n");
        for k in keys.chars() {
            s.push_str(&format!("#EXTINF:1,{k}\n../{k}.mp3\n"));
        }
        s
    }

    fn keys(e: &Entries) -> String {
        e.iter()
            .map(|x| x.key().trim_start_matches("Playlists/../"))
            .map(|k| k.trim_end_matches(".mp3"))
            .collect()
    }

    fn m(base: Option<&str>, w: &str, c: &str) -> String {
        let base = base.map(|b| entries(lines(b).as_bytes()));
        keys(&merge(
            base.as_ref(),
            &entries(lines(w).as_bytes()),
            &entries(lines(c).as_bytes()),
        ))
    }

    /// The cases the owner asked for, with either side as the winner.
    #[test]
    fn removals_win_and_both_sides_count() {
        // Unlike on A, like on B.
        assert_eq!(m(Some("abc"), "ac", "dabc"), "dac");
        assert_eq!(m(Some("abc"), "dabc", "ac"), "dac");
        // Removal on A, reorder on B.
        assert_eq!(m(Some("abcd"), "acd", "dabc"), "dac");
        assert_eq!(m(Some("abcd"), "dabc", "acd"), "dac");
        // Both add, different tracks and the same one.
        assert_eq!(m(Some("ab"), "abx", "ayb"), "aybx");
        assert_eq!(m(Some("ab"), "xab", "axb"), "xab");
        // One removes a duplicate, the other adds one more.
        assert_eq!(m(Some("aab"), "ab", "aaba"), "aab");
        // No base: a union, so a removal can come back.
        assert_eq!(m(None, "ax", "aby"), "abyx");
        // Nothing changed on one side: the other side's version.
        assert_eq!(m(Some("abc"), "abc", "cb"), "cb");
        assert_eq!(m(Some("abc"), "cb", "abc"), "cb");
        // Merging twice gives the same result.
        let once = m(Some("abc"), "ac", "dabc");
        assert_eq!(m(Some("abc"), &once, "dabc"), once);
    }

    #[test]
    fn conflict_copy_names() {
        assert_eq!(
            conflict_copy("Liked Songs.sync-conflict-20261019-101500-ABCDE27.m3u8"),
            Some(("Liked Songs", "ABCDE27"))
        );
        for bad in [
            ".sync-conflict-20261019-101500-ABCDE27.m3u8",
            "A.sync-conflict-20261019-101500-ABCDE2.m3u8",
            "A.sync-conflict-20261019-101500-abcde27.m3u8",
            "A.sync-conflict-2026101-101500-ABCDE27.m3u8",
            "A.sync-conflict-20261019-101500-ABCDE18.m3u8",
            "A.sync-conflict-20261019-101500-ABCDE27.m3u",
            "A.m3u8",
        ] {
            assert_eq!(conflict_copy(bad), None, "{bad}");
        }
    }

    fn write(root: &Path, file: &str, text: &str) {
        fs::create_dir_all(playlist::playlists_dir(root)).unwrap();
        fs::write(playlist::playlists_dir(root).join(file), text).unwrap();
    }

    fn read_keys(root: &Path, name: &str) -> String {
        keys(&Playlist::read(root, name).unwrap().entries)
    }

    /// The whole flow on two "devices": both edit from the same version,
    /// the copy is merged by the device it names, with its base.
    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn merges_due_copies_with_the_base() {
        let lib = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let root = lib.path();
        let bases = Bases::in_dir(state.path(), root);
        write(root, "Liked Songs.m3u8", &lines("abc"));
        // This device (B) likes d; its base becomes "abc".
        Playlist::edit(root, &bases, "Liked Songs", &|_| None, |p| {
            p.like("d.mp3");
            Ok(())
        })
        .unwrap();
        assert_eq!(keys(&bases.base("Liked Songs").unwrap()), "abc");
        // A second own edit keeps that base.
        Playlist::edit(root, &bases, "Liked Songs", &|_| None, |_| Ok(())).unwrap();
        assert_eq!(keys(&bases.base("Liked Songs").unwrap()), "abc");
        // Syncthing: A's unlike of b won, B's version became the copy.
        let ours = fs::read_to_string(playlist::playlist_path(root, "Liked Songs")).unwrap();
        write(
            root,
            "Liked Songs.sync-conflict-20261019-101500-BBBBBBB.m3u8",
            &ours,
        );
        write(root, "Liked Songs.m3u8", &lines("ac"));
        let now = SystemTime::now();
        // Another device's ID, and the copy is new: not due yet.
        assert!(merge_conflicts(root, &bases, Some("CCCCCCC-XXXX"), now).is_empty());
        let done = merge_conflicts(root, &bases, Some("BBBBBBB-XXXXXXX"), now);
        assert_eq!(done.len(), 1);
        assert!(done[0].1.is_ok());
        assert_eq!(read_keys(root, "Liked Songs"), "dac");
        assert_eq!(playlist::list_names(root), Vec::<String>::new());
        assert_eq!(
            fs::read_dir(playlist::playlists_dir(root)).unwrap().count(),
            1
        );
        // The merged playlist is the new base.
        assert_eq!(keys(&bases.base("Liked Songs").unwrap()), "dac");
        // Old enough: merged by any device.
        write(root, "P.m3u8", &lines("ab"));
        write(
            root,
            "P.sync-conflict-20261019-101500-DDDDDDD.m3u8",
            &lines("abx"),
        );
        let later = now + MERGE_AFTER + Duration::from_secs(60);
        let done = merge_conflicts(root, &Bases::none(), None, later);
        assert_eq!(done.len(), 1);
        assert_eq!(read_keys(root, "P"), "abx");
    }

    /// Two mergers on one machine: the lock makes the second find the copy
    /// gone, so it neither fails nor writes.
    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn concurrent_merges_merge_once() {
        let lib = tempfile::tempdir().unwrap();
        let root = lib.path();
        write(root, "P.m3u8", &lines("ab"));
        write(
            root,
            "P.sync-conflict-20261019-101500-AAAAAAA.m3u8",
            &lines("abx"),
        );
        let results = std::thread::scope(|s| {
            let run = || merge_conflicts(root, &Bases::none(), Some("AAAAAAA"), SystemTime::now());
            let (t1, t2) = (s.spawn(run), s.spawn(run));
            [t1.join().unwrap(), t2.join().unwrap()]
        });
        for r in results.iter().flatten() {
            assert!(r.1.is_ok(), "{:?}", r.1);
        }
        assert_eq!(read_keys(root, "P"), "abx");
        assert_eq!(
            fs::read_dir(playlist::playlists_dir(root)).unwrap().count(),
            1
        );
    }

    /// Many copies of one playlist: one pass merges at most
    /// `MAX_COPIES_PER_PASS` of them (the first in byte order) and writes
    /// the playlist once; the next pass merges the rest against the same
    /// base, so their entries are not taken for removals.
    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn copies_are_merged_in_bounded_passes() {
        let lib = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let root = lib.path();
        let bases = Bases::in_dir(state.path(), root);
        write(root, "P.m3u8", &lines("a"));
        bases.merged("P", &lines("a"));
        let n = MAX_COPIES_PER_PASS + 8;
        let copy = |i: usize| format!("P.sync-conflict-20261019-{i:06}-AAAAAAA.m3u8");
        for i in 0..n {
            write(
                root,
                &copy(i),
                &format!("#EXTM3U\n../a.mp3\n../n{i:03}.mp3\n"),
            );
        }
        let now = SystemTime::now();
        let left = || {
            fs::read_dir(playlist::playlists_dir(root))
                .unwrap()
                .filter(|e| e.as_ref().unwrap().file_name() != "P.m3u8")
                .count()
        };
        let done = merge_conflicts(root, &bases, Some("AAAAAAA"), now);
        assert!(done.len() == 1 && done[0].1.is_ok(), "{done:?}");
        assert_eq!(left(), n - MAX_COPIES_PER_PASS);
        assert_eq!(
            Playlist::read(root, "P").unwrap().entries.len(),
            1 + MAX_COPIES_PER_PASS
        );
        // The copies merged are the first ones in byte order, and the base
        // stays until the last copy is merged.
        assert!(!playlist::playlists_dir(root).join(copy(0)).exists());
        assert!(playlist::playlists_dir(root).join(copy(n - 1)).exists());
        assert_eq!(keys(&bases.base("P").unwrap()), "a");
        merge_conflicts(root, &bases, Some("AAAAAAA"), now);
        assert_eq!(left(), 0);
        let all = Playlist::read(root, "P").unwrap().entries;
        assert_eq!(all.len(), 1 + n);
        assert_eq!(bases.base("P").unwrap(), all);
    }

    /// R5-Opus-5: an entry with a CR inside its line, which writers leave
    /// out, is left out between copies too, so merging in memory still
    /// writes what writing after each copy writes.
    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn line_break_entries_are_dropped_between_copies() {
        let lib = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let root = lib.path();
        let bases = Bases::in_dir(state.path(), root);
        let start = "#EXTM3U\n../a.mp3\n../b.mp3\n";
        let copies = [
            "#EXTM3U\n../a.mp3\n../x\ry.mp3\n../b.mp3\n",
            "#EXTM3U\n../x\ry.mp3\n../n.mp3\n../a.mp3\n../b.mp3\n",
        ];
        write(root, "P.m3u8", start);
        bases.merged("P", start);
        let name = |i: usize| format!("P.sync-conflict-20261019-10150{i}-AAAAAAA.m3u8");
        for (i, c) in copies.iter().enumerate() {
            write(root, &name(i), c);
        }
        let base = bases.base("P").unwrap();
        let mut text = start.to_owned();
        for c in copies {
            let w = playlist::parse(&text, root).unwrap();
            text = merged_text(&merge(Some(&base), &w, &playlist::parse(c, root).unwrap()));
        }
        merge_conflicts(root, &bases, Some("AAAAAAA"), SystemTime::now());
        assert_eq!(
            fs::read_to_string(playlist::playlist_path(root, "P")).unwrap(),
            text
        );
    }

    /// Merging several copies in memory and writing once gives the bytes
    /// that writing the playlist after each copy and reading it back for the
    /// next gives (the contract's "each into the playlist as the one before
    /// left it"), with entries without `#EXTINF`, outside the root,
    /// duplicated and with CRLF endings. A copy over the limits is skipped:
    /// the others are merged, it stays, and so does the base.
    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn merging_in_memory_matches_writing_after_each_copy() {
        let lib = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let root = lib.path();
        let bases = Bases::in_dir(state.path(), root);
        let base = "#EXTM3U\n../a.mp3\n#EXTINF:12,  Bee \n../b.mp3\n/elsewhere/x.mp3\n../a.mp3\n";
        let winner = "#EXTM3U\r\n../b.mp3\r\n/elsewhere/x.mp3\r\n../c%20d.mp3\r\n../a.mp3\r\n";
        let copies = [
            "#EXTM3U\n../e.mp3\n../a.mp3\n#EXTINF:12,Bee\n../b.mp3\n/elsewhere/x.mp3\n../a.mp3\n",
            "#EXTM3U\n../a.mp3\n../b.mp3\n../f.mp3\n../a.mp3\n../a.mp3\n",
            "\u{feff}#EXTM3U\n#EXTINF:-1,G\n../g.mp3\n../b.mp3\n",
        ];
        write(root, "P.m3u8", winner);
        bases.merged("P", base);
        let name = |i: usize| format!("P.sync-conflict-20261019-10150{i}-AAAAAAA.m3u8");
        for (i, c) in copies.iter().enumerate() {
            write(root, &name(i), c);
        }
        // The reference: one copy at a time through the file.
        let base_entries = bases.base("P").unwrap();
        let mut text = winner.to_owned();
        for c in copies {
            let w = playlist::parse(&text, root).unwrap();
            let merged = merge(Some(&base_entries), &w, &playlist::parse(c, root).unwrap());
            text = merged_text(&merged);
        }
        let done = merge_conflicts(root, &bases, Some("AAAAAAA"), SystemTime::now());
        assert!(done.len() == 1 && done[0].1.is_ok(), "{done:?}");
        let written = fs::read_to_string(playlist::playlist_path(root, "P")).unwrap();
        assert_eq!(written, text);
        assert_eq!(
            fs::read_dir(playlist::playlists_dir(root)).unwrap().count(),
            1
        );
        assert_eq!(merged_text(&bases.base("P").unwrap()), text);

        // A copy over the limits between two good ones.
        let big = (0..crate::limits::MAX_PLAYLIST_ENTRIES)
            .fold(String::from("#EXTM3U\n"), |s, i| {
                s + &format!("../z{i}.mp3\n")
            });
        write(root, &name(0), &lines("h"));
        write(root, &name(1), &big);
        write(root, &name(2), &lines("i"));
        let done = merge_conflicts(root, &bases, Some("AAAAAAA"), SystemTime::now());
        assert!(playlist::is_too_large(done[0].1.as_ref().unwrap_err()));
        let after = read_keys(root, "P");
        assert!(after.contains('h') && after.contains('i'), "{after}");
        assert!(!playlist::playlists_dir(root).join(name(0)).exists());
        assert!(playlist::playlists_dir(root).join(name(1)).exists());
        assert!(!playlist::playlists_dir(root).join(name(2)).exists());
        assert_eq!(merged_text(&bases.base("P").unwrap()), text);
    }

    /// A merge that would be too large, or a copy without its playlist,
    /// leaves the files alone.
    #[test]
    #[cfg_attr(miri, ignore = "file system")]
    fn refused_merges_leave_files_alone() {
        let lib = tempfile::tempdir().unwrap();
        let root = lib.path();
        let copy = "Gone.sync-conflict-20261019-101500-AAAAAAA.m3u8";
        write(root, copy, &lines("a"));
        let done = merge_conflicts(root, &Bases::none(), Some("AAAAAAA"), SystemTime::now());
        assert!(done[0].1.is_err());
        assert!(playlist::playlists_dir(root).join(copy).exists());

        let n = crate::limits::MAX_PLAYLIST_ENTRIES / 2 + 1;
        let many = |prefix: &str| {
            let mut s = String::from("#EXTM3U\n");
            for i in 0..n {
                s.push_str(&format!("../{prefix}{i}.mp3\n"));
            }
            s
        };
        write(root, "Big.m3u8", &many("w"));
        let copy = "Big.sync-conflict-20261019-101500-AAAAAAA.m3u8";
        write(root, copy, &many("c"));
        let done = merge_conflicts(root, &Bases::none(), Some("AAAAAAA"), SystemTime::now());
        assert!(playlist::is_too_large(done[0].1.as_ref().unwrap_err()));
        assert!(playlist::playlists_dir(root).join(copy).exists());
        assert_eq!(Playlist::read(root, "Big").unwrap().entries.len(), n);
    }
}
