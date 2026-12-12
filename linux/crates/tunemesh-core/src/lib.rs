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
pub const TUNEMESH_DIR: &str = ".tunemesh";

pub fn now_rfc3339() -> String {
    humantime::format_rfc3339_seconds(std::time::SystemTime::now()).to_string()
}
