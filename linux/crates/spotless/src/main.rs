//! Spotless desktop app: a GTK 4 + libadwaita player for a Syncthing music
//! library, playing through libmpv.

mod app;
mod config;
mod covers;
mod downloader;
mod mpris;
mod mpv;
mod player;
mod store;
mod syncthing;
mod ui;

#[cfg(test)]
mod alloc_count;
#[cfg(test)]
mod gui_tests;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::app::{APP_ID, App};
use crate::config::{Config, expand_home};

const USAGE: &str = "usage: spotless [--library <folder>] [--setup]

Options:
  --library <folder>  use this library folder for this session (the saved
                      setting in ~/.config/spotless/config.toml is unchanged)
  --setup             open the setup assistant
  --version           print the version and exit
  -h, --help          print this help and exit";

fn after_gtk_init() {
    // SAFETY: restore libmpv's numeric locale after GTK init, before starting the store and player.
    unsafe { libc::setlocale(libc::LC_NUMERIC, c"C".as_ptr()) };
    app::load_style();
}

fn main() -> glib::ExitCode {
    // Cap glibc to 2 arenas so GLib, mpv, and helper threads do not bloat RSS.
    // SAFETY: called before any other thread exists.
    unsafe { libc::mallopt(libc::M_ARENA_MAX, 2) };
    spotless_core::fsx::raise_fd_limit();
    let mut library = None;
    let mut setup = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--library" => match args.next() {
                Some(p) => library = Some(expand_home(&p)),
                None => {
                    eprintln!("{USAGE}");
                    return glib::ExitCode::FAILURE;
                }
            },
            "--setup" => setup = true,
            "--version" => {
                println!("spotless {}", env!("CARGO_PKG_VERSION"));
                return glib::ExitCode::SUCCESS;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return glib::ExitCode::SUCCESS;
            }
            other => {
                eprintln!("spotless: unknown argument {other:?}\n{USAGE}");
                return glib::ExitCode::FAILURE;
            }
        }
    }

    gio::resources_register_include!("spotless.gresource").expect("register resources");
    let application = adw::Application::builder().application_id(APP_ID).build();
    let instance: Rc<RefCell<Option<Rc<App>>>> = Rc::new(RefCell::new(None));

    application.connect_startup(|_| after_gtk_init());

    let inst = instance.clone();
    application.connect_activate(move |gtk_app| {
        if let Some(app) = inst.borrow().as_ref() {
            app.present();
            return;
        }
        let mut config = Config::load();
        let first_run = !config.setup_done;
        if let Some(path) = &library {
            config.library_path = path.clone();
        }
        let app = App::new(gtk_app, config);
        mpris::start(&app);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            let a = app.clone();
            glib_unix::unix_signal_add_local_once(signal, move || a.quit());
        }
        app.present();
        if setup || first_run {
            ui::setup::open(&app);
        }
        *inst.borrow_mut() = Some(app);
    });

    let inst = instance.clone();
    application.connect_shutdown(move |_| {
        if let Some(app) = inst.borrow().as_ref() {
            app.store.flush(store::FLUSH_WAIT);
            app.downloader.stop_blocking();
        }
    });

    application.run_with_args(&[std::env::args().next().unwrap_or_default()])
}
