//! The Spotless library format (`docs/library-format.md`): folder layout,
//! track identity and metadata, playlists, download requests and status.

pub mod atomic;
pub mod bounded;
pub mod fsx;
#[cfg(any(test, feature = "hostile"))]
pub mod hostile;
pub mod library;
pub mod limits;
#[cfg(test)]
mod memory_tests;
pub mod merge;
pub mod playlist;
pub mod request;
pub mod sanitize;
pub mod search;
pub mod stignore;
pub mod worker;

pub use library::{CoverSource, Library, Track};
pub use playlist::{LIKED_SONGS, Playlist, PlaylistEntry};
pub use request::{Request, RequestState, Status};

pub const PLAYLISTS_DIR: &str = "Playlists";
/// Directory below the root holding requests and status files (part of the
/// library format, `docs/library-format.md`).
pub const STATE_DIR: &str = ".spotless";

pub fn now_rfc3339() -> String {
    humantime::format_rfc3339_seconds(std::time::SystemTime::now()).to_string()
}
