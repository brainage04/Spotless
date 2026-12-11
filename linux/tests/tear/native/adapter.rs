#![allow(dead_code)]
extern crate self as gtk;
pub use glib;

#[path = "../../../crates/tunemesh/src/config.rs"]
mod config;
#[path = "../../../crates/tunemesh/src/mpv.rs"]
mod mpv;
#[path = "../../../crates/tunemesh/src/player.rs"]
mod player;
#[path = "../../../crates/tunemesh/src/store.rs"]
mod store;

use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{self, BufRead, Write},
    path::Path,
    time::{Duration, SystemTime},
};
use tunemesh_core::{
    Playlist, library,
    merge::{self, Bases},
};

const WAIT: Duration = Duration::from_secs(5);
const NAME: &str = "Tear";
const DEVICE: &str = "AAAAAAA";
const COPY: &str = "Tear.sync-conflict-20261211-000000-AAAAAAA.m3u8";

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
        "observe" | "restart" => {}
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

fn stable_tracks(tracks: &[tunemesh_core::Track]) -> Vec<Value> {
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
    let mut cached = tracks.clone();
    cached.sort_by(|a, b| a.path.cmp(&b.path));
    let list = Playlist::read(root, NAME).unwrap();
    let likes: Vec<_> = list.entries.iter().map(|e| e.key().to_owned()).collect();
    json!({"tracks": stable_tracks(&cached), "cold": stable_tracks(&cold), "likes": likes,
        "copy": root.join("Playlists").join(COPY).exists(),
        "root": s.root() == root})
}

fn daemon(root: &Path, mode: &str) {
    let ctx = glib::MainContext::default();
    let _guard = ctx.acquire().unwrap();
    fs::create_dir_all(root.join("a")).unwrap();
    fs::create_dir_all(root.join("b")).unwrap();
    let mut active = root.join("a");
    Playlist::create(&active, NAME).unwrap();
    Playlist::create(&root.join("b"), NAME).unwrap();
    let mut p = if mode == "queue" {
        Some(player::Player::new(active.clone()))
    } else {
        None
    };
    if let Some(p) = &p {
        assert!(
            p.init_error.is_none(),
            "libmpv initialization failed: {:?}",
            p.init_error
        );
    }
    let s = if mode == "library" {
        Some(store::Store::new(active.clone()))
    } else {
        None
    };
    if let Some(s) = &s {
        settle(s);
        s.stop_watching();
    }
    for line in io::stdin().lock().lines() {
        let a: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let op = a["op"].as_str().unwrap();
        let before;
        let after;
        if let Some(current) = p.as_ref() {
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
                    p = Some(player::Player::new(active.clone()));
                }
                "observe" => {}
                _ => panic!("unknown queue operation {op}"),
            }
            after = queue_snapshot(p.as_ref().unwrap());
        } else {
            let s = s.as_ref().unwrap();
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
                    let copy = active.join("Playlists").join(COPY);
                    fs::write(
                        copy,
                        format!("#EXTM3U\n../{}\n", a["track"].as_str().unwrap()),
                    )
                    .unwrap();
                    let bases = Bases::in_dir(&root.join("merge-state"), &active);
                    for (_, result) in merge::merge_conflicts(
                        &active,
                        &bases,
                        Some(DEVICE),
                        SystemTime::UNIX_EPOCH,
                    ) {
                        result.unwrap();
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
    if let Some(p) = p {
        p.shutdown();
    }
    let home = config::state_dir()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_owned();
    if home.exists() {
        fs::remove_dir_all(home).unwrap();
    }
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
