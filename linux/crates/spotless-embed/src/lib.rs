//! The desktop app's player, media keys and tag reader as a C library, for a
//! window that is not GTK. `spotless_start` starts one thread that owns the
//! player; every call only sends it a command.

// `player.rs`, `config.rs` and `mpris.rs` are the desktop app's own files and
// name GLib through `gtk`; here `gtk` is this crate.
extern crate self as gtk;
pub use gio::{self, prelude};
pub use glib;

mod app;
#[allow(dead_code)] // only its paths are used here
#[path = "../../spotless/src/config.rs"]
mod config;
mod covers;
#[path = "../../spotless/src/mpris.rs"]
mod mpris;
#[path = "../../spotless/src/mpv.rs"]
mod mpv;
#[allow(dead_code)] // the queue panel's queries
#[path = "../../spotless/src/player.rs"]
mod player;
mod tray;

use std::ffi::{CStr, CString, c_char};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread::JoinHandle;

use serde::{Deserialize, Serialize};

pub type OnEvent = extern "C" fn(*const c_char);
pub type OnPosition = extern "C" fn(i64);

#[derive(Debug, Deserialize)]
#[serde(tag = "command", rename_all = "camelCase")]
enum Command {
    Library {
        path: PathBuf,
    },
    Volume {
        value: f64,
    },
    Play {
        name: String,
        paths: Vec<String>,
        start: usize,
        shuffle: Option<bool>,
    },
    PlayNext {
        paths: Vec<String>,
    },
    AddToQueue {
        paths: Vec<String>,
    },
    Toggle,
    Next,
    Previous,
    Seek {
        seconds: f64,
    },
    JumpTo {
        index: usize,
    },
    RemoveAt {
        index: usize,
    },
    RemovePath {
        path: String,
    },
    Move {
        from: usize,
        to: usize,
    },
    CycleRepeat,
    ToggleShuffle,
    Raise,
    CloseWindow,
    Stop,
}

struct Running {
    commands: async_channel::Sender<Command>,
    thread: JoinHandle<()>,
    root: PathBuf,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

/// # Safety
/// `p` is a NUL-terminated string that outlives the call.
unsafe fn text<'a>(p: *const c_char) -> &'a str {
    // SAFETY: as this function's caller promises.
    unsafe { CStr::from_ptr(p) }
        .to_str()
        .expect("strings from the window are UTF-8")
}

/// Starts the player for the library at `root`. The callbacks run on the
/// player's thread.
///
/// # Safety
/// `root` is a NUL-terminated UTF-8 string; the callbacks stay valid until
/// `spotless_stop` returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spotless_start(
    root: *const c_char,
    on_event: OnEvent,
    on_position: OnPosition,
) {
    // SAFETY: the host has set its locale but has not started the player, scanner or UI.
    // libmpv requires the C numeric locale.
    unsafe { libc::setlocale(libc::LC_NUMERIC, c"C".as_ptr()) };
    // SAFETY: as this function's caller promises.
    let root = PathBuf::from(unsafe { text(root) });
    let (commands, inbox) = async_channel::unbounded();
    let own = commands.clone();
    let player_root = root.clone();
    let thread = std::thread::Builder::new()
        .name("spotless-player".into())
        .spawn(move || app::run(player_root, own, inbox, on_event, on_position))
        .expect("spawn the player thread");
    let mut running = RUNNING.lock().expect("no panic while it is held");
    assert!(running.is_none(), "the player is already running");
    *running = Some(Running {
        commands,
        thread,
        root,
    });
}

/// Sends one command (JSON, see `Command`).
///
/// # Safety
/// `command` is a NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spotless_send(command: *const c_char) {
    // SAFETY: as this function's caller promises.
    let command: Command =
        serde_json::from_str(unsafe { text(command) }).expect("a command of this library");
    if let Some(r) = RUNNING.lock().expect("no panic while it is held").as_mut() {
        if let Command::Library { path } = &command {
            r.root.clone_from(path);
        }
        let _ = r.commands.send_blocking(command);
    }
}

/// Saves the queue, stops playback and waits for the player's thread.
#[unsafe(no_mangle)]
pub extern "C" fn spotless_stop() {
    let running = RUNNING.lock().expect("no panic while it is held").take();
    if let Some(r) = running {
        let _ = r.commands.send_blocking(Command::Stop);
        let _ = r.thread.join();
    }
}

/// Exit after stopping the player without running X11 exit handlers.
#[unsafe(no_mangle)]
pub extern "C" fn spotless_exit() {
    // SAFETY: takes no pointers and does not return.
    unsafe { libc::_exit(0) }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Tags {
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    album_artist: Option<String>,
    track_number: Option<u32>,
    disc_number: Option<u32>,
    duration_ms: u64,
}

fn open_track(path: &Path) -> Option<std::fs::File> {
    let root = RUNNING.lock().ok()?.as_ref()?.root.clone();
    let rel = path.strip_prefix(&root).ok()?.to_str()?;
    spotless_core::fsx::Dir::open(&root)
        .ok()?
        .open_file(rel)
        .ok()
}

/// The tags of the audio file `path` as JSON. Free it with `spotless_free_text`.
///
/// # Safety
/// `path` is a NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spotless_tags(path: *const c_char) -> *mut c_char {
    // SAFETY: as this function's caller promises.
    let info = open_track(Path::new(unsafe { text(path) }))
        .map(|mut file| spotless_core::library::read_tags_from(&mut file))
        .unwrap_or_default();
    let tags = Tags {
        title: info.title,
        artist: (!info.artists.is_empty()).then(|| info.artists.join("; ")),
        album: info.album,
        album_artist: info.album_artist,
        track_number: info.track_number,
        disc_number: info.disc_number,
        duration_ms: info.duration_ms,
    };
    let json = serde_json::to_string(&tags).expect("strings and numbers");
    CString::new(json).expect("JSON has no NUL").into_raw()
}

/// # Safety
/// `text` came from `spotless_tags` and is freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spotless_free_text(text: *mut c_char) {
    // SAFETY: as this function's caller promises.
    drop(unsafe { CString::from_raw(text) });
}

/// The cover embedded in the audio file `path`: its bytes, with their number
/// in `len`, or null. Free it with `spotless_free_cover`.
///
/// # Safety
/// `path` is a NUL-terminated UTF-8 string and `len` can be written.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spotless_cover(path: *const c_char, len: *mut usize) -> *mut u8 {
    // SAFETY: as this function's caller promises.
    let path = Path::new(unsafe { text(path) });
    let Some(bytes) = open_track(path)
        .and_then(|mut file| spotless_core::library::read_embedded_cover_from(&mut file))
    else {
        return std::ptr::null_mut();
    };
    // SAFETY: as this function's caller promises.
    unsafe { *len = bytes.len() };
    Box::into_raw(bytes.into_boxed_slice()).cast()
}

/// # Safety
/// `bytes` and `len` came from one `spotless_cover` call and are freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spotless_free_cover(bytes: *mut u8, len: usize) {
    // SAFETY: as this function's caller promises.
    drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(bytes, len)) });
}
