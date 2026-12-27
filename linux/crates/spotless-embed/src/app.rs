//! What the desktop app's `mpris.rs` needs of an app: the player, the current
//! track and somewhere to send "show the window" and "quit".

use std::cell::{Cell, RefCell};
use std::ffi::CString;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use async_channel::{Receiver, Sender};
use gio::prelude::*;
use serde::Serialize;
use spotless_core::fsx::Dir;
use spotless_core::library::{make_track, read_tags_from};
use spotless_core::{Library, Track};

use crate::player::{Change, Changes, Player, Repeat};
use crate::{Command, OnEvent, OnPosition, mpris, tray};

pub const APP_ID: &str = "io.github.brainage04.Spotless";

pub struct Store {
    root: RefCell<PathBuf>,
    /// Only the current track: the window has its own index.
    current: RefCell<Arc<Library>>,
}

impl Store {
    pub fn root(&self) -> PathBuf {
        self.root.borrow().clone()
    }

    pub fn library(&self) -> Arc<Library> {
        self.current.borrow().clone()
    }
}

type Listener = Rc<dyn Fn(Changes)>;

pub struct App {
    pub player: Rc<Player>,
    pub store: Store,
    /// Holds the "quit" action, as the desktop app does.
    pub gtk_app: gio::SimpleActionGroup,
    commands: Sender<Command>,
    listeners: RefCell<Vec<Listener>>,
    pending: Cell<Option<Changes>>,
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "camelCase")]
enum Event {
    #[serde(rename_all = "camelCase")]
    State {
        /// Only when it changed since the last event.
        queue: Option<Vec<String>>,
        current: Option<usize>,
        playing: bool,
        volume: f64,
        duration_ms: i64,
        shuffle: bool,
        repeat: Repeat,
    },
    Raise,
    CloseWindow,
}

fn send(on_event: OnEvent, event: &Event) {
    let json = serde_json::to_string(event).expect("strings and numbers");
    let json = CString::new(json).expect("JSON has no NUL");
    on_event(json.as_ptr());
}

fn ms(seconds: f64) -> i64 {
    (seconds * 1000.0) as i64
}

impl App {
    pub fn connect_player(&self, f: impl Fn(Changes) + 'static) {
        self.listeners.borrow_mut().push(Rc::new(f));
    }

    pub fn present(&self) {
        let _ = self.commands.send_blocking(Command::Raise);
    }

    pub fn current_track(&self) -> Option<Track> {
        self.store.library().tracks.first().cloned()
    }

    /// The player reports a new track as four changes in a row; listeners get
    /// them once, together.
    fn changed(self: &Rc<Self>, change: Change) {
        let waiting = self.pending.get();
        let mut changes = waiting.unwrap_or_default();
        changes.add(change);
        self.pending.set(Some(changes));
        if waiting.is_none() {
            let app = self.clone();
            glib::spawn_future_local(async move { app.report() });
        }
    }

    fn report(&self) {
        let changes = self.pending.take().unwrap_or_default();
        if changes.has(Change::Track) {
            *self.store.current.borrow_mut() = Arc::new(Library::new(self.read_current()));
        }
        let listeners = self.listeners.borrow().clone();
        for l in listeners {
            l(changes);
        }
    }

    fn read_current(&self) -> Vec<Track> {
        self.player
            .current_path()
            .and_then(|rel| {
                let dir = Dir::open(&self.store.root.borrow()).ok()?;
                let mut file = dir.open_file(&rel).ok()?;
                let meta = file.metadata().ok()?;
                let tags = read_tags_from(&mut file);
                let cover = if tags.has_picture {
                    None
                } else {
                    crate::covers::folder_cover(&dir, &rel)
                };
                Some(make_track(
                    &rel,
                    tags,
                    cover.as_deref(),
                    (meta.mtime(), meta.mtime_nsec() as u32),
                    meta.len(),
                ))
            })
            .into_iter()
            .collect()
    }

    fn tell_window(self: &Rc<Self>, on_event: OnEvent, on_position: OnPosition) {
        let app = self.clone();
        let sent_queue = Cell::new(None);
        let sent_duration = Cell::new(-1);
        let tell = move |changes: Changes| {
            let p = &app.player;
            on_position(ms(p.position()));
            // The file's length also arrives as a change of position.
            let duration_ms = ms(p.duration());
            let ticked = changes.has(Change::Position)
                && ![
                    Change::Track,
                    Change::Playing,
                    Change::Queue,
                    Change::Options,
                ]
                .iter()
                .any(|c| changes.has(*c));
            if ticked && sent_duration.replace(duration_ms) == duration_ms {
                return;
            }
            sent_duration.set(duration_ms);
            let (len, current, _) = p.queue_shape();
            let version = p.queue_version();
            let queue = (sent_queue.replace(Some(version)) != Some(version))
                .then(|| (0..len).filter_map(|i| p.item(i)).map(|i| i.path).collect());
            let state = Event::State {
                queue,
                current,
                playing: p.is_playing(),
                volume: p.volume(),
                duration_ms,
                shuffle: p.shuffle(),
                repeat: p.repeat(),
            };
            send(on_event, &state);
        };
        tell(Changes::default());
        self.connect_player(tell);
    }

    fn obey(&self, command: Command) {
        let p = &self.player;
        match command {
            Command::Library { path } => {
                p.set_root(path.clone());
                self.store.root.replace(path);
            }
            Command::Volume { value } => p.set_volume(value),
            Command::Play {
                name,
                paths,
                start,
                shuffle,
            } => p.play_tracks(&name, paths, start, shuffle),
            Command::PlayNext { paths } => p.play_next(&paths),
            Command::AddToQueue { paths } => p.add_to_queue(&paths),
            Command::Toggle => p.toggle(),
            Command::Next => p.next(),
            Command::Previous => p.previous(),
            Command::Seek { seconds } => p.seek(seconds),
            Command::JumpTo { index } => p.jump_to(index),
            Command::RemoveAt { index } => p.remove_at(index),
            Command::RemovePath { path } => p.remove_paths(&[path]),
            Command::Move { from, to } => p.move_item(from, to),
            Command::CycleRepeat => p.cycle_repeat(),
            Command::ToggleShuffle => p.set_shuffle(!p.shuffle()),
            Command::Raise | Command::CloseWindow | Command::Stop => {
                unreachable!("handled by the loop")
            }
        }
    }
}

/// The player's thread, until `Command::Stop`.
pub fn run(
    root: PathBuf,
    commands: Sender<Command>,
    inbox: Receiver<Command>,
    on_event: OnEvent,
    on_position: OnPosition,
) {
    // The player's timers (`glib::timeout_add_local`) always go to the default context.
    let context = glib::MainContext::default();
    context
        .with_thread_default(|| {
            let quit = gio::SimpleAction::new("quit", None);
            let c = commands.clone();
            quit.connect_activate(move |_, _| {
                let _ = c.send_blocking(Command::CloseWindow);
            });
            let actions = gio::SimpleActionGroup::new();
            actions.add_action(&quit);
            let app = Rc::new(App {
                player: Player::new(root.clone()),
                store: Store {
                    root: RefCell::new(root),
                    current: RefCell::new(Arc::new(Library::new(Vec::new()))),
                },
                gtk_app: actions,
                commands: commands.clone(),
                listeners: RefCell::new(Vec::new()),
                pending: Cell::new(None),
            });
            let a = Rc::downgrade(&app);
            app.player.connect(move |c| {
                if let Some(app) = a.upgrade() {
                    app.changed(c);
                }
            });
            *app.store.current.borrow_mut() = Arc::new(Library::new(app.read_current()));
            app.tell_window(on_event, on_position);
            mpris::start(&app);
            tray::start(&app, commands);
            context.block_on(async {
                while let Ok(command) = inbox.recv().await {
                    match command {
                        Command::Raise => send(on_event, &Event::Raise),
                        Command::CloseWindow => send(on_event, &Event::CloseWindow),
                        Command::Stop => break,
                        command => app.obey(command),
                    }
                }
            });
            app.player.shutdown();
        })
        .expect("nothing else in the process runs GLib's default context");
}
