//! The tray icon (StatusNotifierItem over D-Bus).

use std::rc::Rc;

use async_channel::Sender;
use ksni::menu::StandardItem;
use ksni::{MenuItem, ToolTip, TrayMethods};

use crate::Command;
use crate::app::{APP_ID, App};
use crate::player::Change;

struct Tray {
    commands: Sender<Command>,
    track: Option<(String, String)>,
    playing: bool,
}

impl Tray {
    fn send(&self, command: Command) {
        let _ = self.commands.send_blocking(command);
    }

    fn item(label: &str, enabled: bool, command: fn() -> Command) -> MenuItem<Self> {
        StandardItem {
            label: label.into(),
            enabled,
            activate: Box::new(move |t: &mut Self| t.send(command())),
            ..Default::default()
        }
        .into()
    }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        APP_ID.into()
    }

    fn title(&self) -> String {
        "Spotless".into()
    }

    fn icon_name(&self) -> String {
        APP_ID.into()
    }

    fn tool_tip(&self) -> ToolTip {
        let (title, description) = self
            .track
            .clone()
            .unwrap_or_else(|| ("Spotless".into(), String::new()));
        ToolTip {
            title,
            description,
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Command::Raise);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let has_track = self.track.is_some();
        let play = if self.playing { "Pause" } else { "Play" };
        vec![
            Self::item(play, has_track, || Command::Toggle),
            Self::item("Next", has_track, || Command::Next),
            Self::item("Previous", has_track, || Command::Previous),
            MenuItem::Separator,
            Self::item("Quit", true, || Command::CloseWindow),
        ]
    }
}

fn track(app: &App) -> Option<(String, String)> {
    app.current_track().map(|t| (t.title, t.artist))
}

pub fn start(app: &Rc<App>, commands: Sender<Command>) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        let tray = Tray {
            commands,
            track: track(&app),
            playing: app.player.is_playing(),
        };
        let handle = match tray.spawn().await {
            Ok(h) => h,
            Err(e) => {
                eprintln!("spotless: no tray icon: {e}");
                return;
            }
        };
        let weak = Rc::downgrade(&app);
        app.connect_player(move |changes| {
            let Some(app) = weak.upgrade() else { return };
            if !changes.has(Change::Track) && !changes.has(Change::Playing) {
                return;
            }
            let (handle, track, playing) = (handle.clone(), track(&app), app.player.is_playing());
            glib::spawn_future_local(async move {
                handle
                    .update(|t| {
                        t.track = track;
                        t.playing = playing;
                    })
                    .await;
            });
        });
    });
}
