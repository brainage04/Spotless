#![allow(dead_code)] // The adapter includes whole app modules and drives only part of them.
#[cfg(not(test))]
compile_error!("adapter requires cfg(test)");
extern crate self as gtk;
pub use glib;

#[path = "../../../crates/spotless/src/config.rs"]
mod config;
#[path = "../../../crates/spotless/src/mpv.rs"]
mod mpv;
#[path = "../../../crates/spotless/src/player.rs"]
mod player;
#[path = "../../../crates/spotless/src/store.rs"]
mod store;

use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};
use spotless_core::{Playlist, library, merge::Bases};

const WAIT: Duration = Duration::from_secs(5);
const NAME: &str = "Tear";
const DEVICE: &str = "AAAAAAA";
const COPY: &str = "Liked Songs.sync-conflict-20261211-000000-AAAAAAA.m3u8";

struct Session {
    home: PathBuf,
    player: Option<Rc<player::Player>>,
    store: Option<Rc<store::Store>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(player) = self.player.take() {
            player.shutdown();
            drop(player);
        }
        if let Some(store) = self.store.take() {
            assert!(store.flush(WAIT), "Tear cleanup: Store writer did not flush");
            store.settle_for(WAIT);
            drop(store);
        }
        assert!(self.home.starts_with(std::env::temp_dir()));
        assert!(
            self.home
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("spotless-test-home-")
        );
        if self.home.exists() {
            fs::remove_dir_all(&self.home).expect("remove isolated test home");
        }
    }
}

fn playlist(root: &Path, a: &Value) -> Value {
    let bases = Bases::in_dir(&root.join("state"), root);
    let op = a["op"].as_str().expect("operation");
    let before: Vec<String> = if op == "create" {
        vec![]
    } else {
        Playlist::read(root, NAME)
            .unwrap()
            .entries
            .iter()
            .map(|e| e.key().to_owned())
            .collect()
    };
    match op {
        "create" => {
            Playlist::create(root, NAME).unwrap();
        }
        "append" | "like" | "unlike" | "move" | "remove" => {
            Playlist::edit(root, &bases, NAME, &|_| None, |p| {
                match op {
                    "append" => p.append([a["track"].as_str().unwrap()]),
                    "like" => p.like(a["track"].as_str().unwrap()),
                    "unlike" => p.unlike(a["track"].as_str().unwrap()),
                    "move" => p.move_entry(
                        a["from"].as_u64().unwrap() as usize,
                        a["to"].as_u64().unwrap() as usize,
                    ),
                    "remove" => p.remove_positions(&[a["index"].as_u64().unwrap() as usize]),
                    _ => unreachable!(),
                }
                Ok(())
            })
            .unwrap();
        }
        "observe" => {}
        _ => panic!("unknown playlist operation {op}"),
    }
    let p = Playlist::read(root, NAME).unwrap();
    let tracks: Vec<_> = p.entries.iter().map(|e| e.key().to_owned()).collect();
    let s = Playlist::summary(root, NAME, usize::MAX).unwrap();
    json!({"tracks": tracks, "before": before, "count": s.count, "first": s.first_tracks})
}

fn queue_snapshot(p: &player::Player) -> Value {
    let (len, current, user) = p.queue_shape();
    let items: Vec<_> = (0..len).map(|i| p.item(i).unwrap()).collect();
    json!({"items": items, "current": current, "user": user, "path": p.current_path(), "repeat": p.repeat()})
}

fn settle(s: &store::Store) {
    s.settle_for(WAIT);
    assert!(!s.is_scanning(), "library scan did not settle");
}

fn stable_tracks(tracks: &[spotless_core::Track]) -> Vec<Value> {
    tracks
        .iter()
        .map(|track| {
            json!({
                "path": track.path, "title": track.title, "artist": track.artist,
                "album": track.album, "cover": track.cover, "size": track.size,
            })
        })
        .collect()
}

fn library_snapshot(s: &store::Store, root: &Path) -> Value {
    let tracks = s.library().tracks.clone();
    let cold = library::scan(root, &HashMap::new());
    let list = s.liked();
    let likes: Vec<_> = list.entries.iter().map(|e| e.key().to_owned()).collect();
    json!({"tracks": stable_tracks(&tracks), "cold": stable_tracks(&cold), "likes": likes,
        "copy": root.join("Playlists").join(COPY).exists(),
        "root": s.root() == root})
}

fn daemon(root: &Path, mode: &str) {
    let ctx = glib::MainContext::default();
    let _guard = ctx.acquire().unwrap();
    let mut session = Session {
        home: config::state_dir()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_owned(),
        player: None,
        store: None,
    };
    fs::create_dir_all(root.join("a")).unwrap();
    fs::create_dir_all(root.join("b")).unwrap();
    let mut active = root.join("a");
    session.player = if mode == "queue" {
        Some(player::Player::new(active.clone()))
    } else {
        None
    };
    if let Some(p) = &session.player {
        assert!(
            p.init_error.is_none(),
            "libmpv initialization failed: {:?}",
            p.init_error
        );
    }
    session.store = if mode == "library" {
        Some(store::Store::new(active.clone()))
    } else {
        None
    };
    if let Some(s) = &session.store {
        settle(s);
        s.stop_watching();
    }
    for line in io::stdin().lock().lines() {
        let a: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let op = a["op"].as_str().unwrap();
        let before;
        let after;
        if let Some(current) = session.player.as_ref() {
            before = queue_snapshot(current);
            let path = a["track"].as_str().map(str::to_owned);
            match op {
                "context" => current.play_tracks(
                    "Tear",
                    vec!["a.wav".into(), "b.wav".into(), "c.wav".into()],
                    0,
                    Some(false),
                ),
                "enqueue" => current.add_to_queue(&[path.unwrap()]),
                "play-next" => current.play_next(&[path.unwrap()]),
                "next" => current.next(),
                "previous" => {
                    current.seek(0.0);
                    current.previous();
                }
                "jump" => current.jump_to(a["index"].as_u64().unwrap() as usize),
                "remove" => current.remove_at(a["index"].as_u64().unwrap() as usize),
                "move" => current.move_item(
                    a["from"].as_u64().unwrap() as usize,
                    a["to"].as_u64().unwrap() as usize,
                ),
                "delete" => current.remove_paths(&[path.unwrap()]),
                "repeat" => current.cycle_repeat(),
                "restart" => {
                    current.shutdown();
                    let restored = player::Player::new(active.clone());
                    assert!(
                        restored.init_error.is_none(),
                        "libmpv restart failed: {:?}",
                        restored.init_error
                    );
                    session.player = Some(restored);
                }
                "observe" => {}
                _ => panic!("unknown queue operation {op}"),
            }
            after = queue_snapshot(session.player.as_ref().unwrap());
        } else {
            let s = session.store.as_ref().unwrap();
            before = library_snapshot(s, &active);
            match op {
                "put" => {
                    fs::write(
                        active.join(a["track"].as_str().unwrap()),
                        a["data"].as_str().unwrap(),
                    )
                    .unwrap();
                    s.rescan();
                }
                "erase" => {
                    let file = active.join(a["track"].as_str().unwrap());
                    if file.exists() {
                        fs::remove_file(file).unwrap();
                    }
                    s.rescan();
                }
                "rescan" => {
                    s.rescan();
                    s.rescan();
                }
                "switch" => {
                    active = root.join(if active.ends_with("a") { "b" } else { "a" });
                    s.set_root(active.clone());
                    settle(s);
                    s.stop_watching();
                }
                "switch-busy" => {
                    s.rescan();
                    active = root.join(if active.ends_with("a") { "b" } else { "a" });
                    s.set_root(active.clone());
                    settle(s);
                    s.stop_watching();
                }
                "reopen" => {
                    s.set_root(active.clone());
                    settle(s);
                    s.stop_watching();
                }
                "conflict" => {
                    let remote_base: Vec<_> = s
                        .liked()
                        .entries
                        .iter()
                        .map(|e| e.key().to_owned())
                        .collect();
                    let local = a["local"].as_str().unwrap().to_owned();
                    store::wait_for(|done| s.set_liked_paths(&[local], true, done)).unwrap();
                    let mut remote = String::from("#EXTM3U\n");
                    for track in remote_base
                        .iter()
                        .map(String::as_str)
                        .chain([a["track"].as_str().unwrap()])
                    {
                        remote.push_str(&format!("../{track}\n"));
                    }
                    fs::write(active.join("Playlists").join(COPY), remote).unwrap();
                    s.set_device_id(DEVICE.into());
                    assert!(s.flush(WAIT), "conflict merge did not flush");
                    while ctx.pending() {
                        ctx.iteration(false);
                    }
                }
                "observe" => {}
                _ => panic!("unknown library operation {op}"),
            }
            settle(s);
            after = library_snapshot(s, &active);
        }
        println!("{}", json!({"before": before, "after": after}));
        io::stdout().flush().unwrap();
    }
    drop(session);
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let root = Path::new(&args[1]);
    if args[2] == "queue" || args[2] == "library" {
        daemon(root, &args[2]);
    } else {
        println!(
            "{}",
            playlist(root, &serde_json::from_str(&args[2]).unwrap())
        );
    }
}
