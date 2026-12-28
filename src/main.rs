// SPDX-License-Identifier: GPL-3.0-only
//! PrintCtrl for Linux phones: your Bambu Lab printers through Bambuddy, and your Spoolman spools,
//! on GTK4/libadwaita.

mod plain;
mod api;
mod nethost;
mod app;
mod data;
mod fmt;
mod haptic;
mod i18n;
// (Shared by the Ctrl apps: not every app uses all of it.)
#[allow(dead_code)]
mod intact;
mod live;
mod notify;
mod ntfyctrl;
mod picsize;
mod rt;
mod saved;
mod theme;
mod ui;

use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;
use gtk::gio;

/// Started at login with --background: check and notify without opening the window.
static BACKGROUND: AtomicBool = AtomicBool::new(false);

pub const APP_ID: &str = "com.vknxworks.PrintCtrl";

/// The application id: PRINTCTRL_TEST=1 runs a separate test instance (its own id and keyring items),
/// so a test never talks to the running PrintCtrl or its saved keys.
pub fn app_id() -> &'static str {
    if crate::test_env("PRINTCTRL_TEST").as_deref() == Ok("1") { "com.vknxworks.PrintCtrl.Test" } else { APP_ID }
}

/// Debug output with PRINTCTRL_DEBUG set (never anything secret).
pub fn debug(msg: &str) {
    if crate::test_env_os("PRINTCTRL_DEBUG").is_some() {
        eprintln!("printctrl: {msg}");
    }
}


/// Test runs only (the `testhooks` feature, and unit tests): an environment hook. Release builds
/// never read these (and don't contain their names).
#[allow(dead_code)]
pub fn test_env(name: &str) -> Result<String, std::env::VarError> {
    if cfg!(any(test, feature = "testhooks")) { std::env::var(name) } else { Err(std::env::VarError::NotPresent) }
}

/// [test_env] for `var_os`.
#[allow(dead_code)]
pub fn test_env_os(name: &str) -> Option<std::ffi::OsString> {
    if cfg!(any(test, feature = "testhooks")) { std::env::var_os(name) } else { None }
}

fn main() -> gtk::glib::ExitCode {
    // The main thread owns the main context from here on: a thread that is ready before run() starts would take it otherwise, and the app
    // wouldn't open.
    let context = gtk::glib::MainContext::default();
    let _main = context.acquire();
    data::guard::harden_process();
    let _ = rt::rt();
    // How the lock's file is, before anything is written.
    data::lock::init();
    data::refused::keep_in(data::prefs::data_dir().join("refused"));
    // "Forgot PIN?" that was cut off is finished before anything shows.
    data::reset::finish();
    // The app lock's state in the keyring and in the app's files are brought in line, off the start
    // path (it asks the keyring). A lock that was taken off by deleting a file comes back on.
    std::thread::spawn(|| {
        let turned_on = data::lock::reconcile();
        gtk::glib::MainContext::default().invoke(move || ui::lock::settled(turned_on));
    });
    gio::resources_register_include!("printctrl.gresource").expect("bundled resources");
    let app = adw::Application::builder().application_id(app_id()).flags(gio::ApplicationFlags::HANDLES_OPEN | gio::ApplicationFlags::HANDLES_COMMAND_LINE).build();
    app.connect_startup(|app| {
        // The phone locks its screen or goes to sleep: PrintCtrl locks with it.
        data::guard::on_screen_lock(|| {
            if data::lock::enabled() && data::lock::is_open() {
                ui::lock::lock_now();
            }
        });
        // Icons ship inside the binary, so the phone's icon theme needn't have them.
        if let Some(d) = gtk::gdk::Display::default() {
            gtk::IconTheme::for_display(&d).add_resource_path("/com/vknxworks/PrintCtrl/icons");
        }
        let p = data::prefs::load();
        // Test hook: PRINTCTRL_TEST_FONT / CTRL_FONT_SCALE=1.25 scales every text like the phone's text size setting.
        #[cfg(feature = "testhooks")]
        ui::soak::font("PRINTCTRL_TEST_FONT");
        theme::init("/com/vknxworks/PrintCtrl", p.theme_key(), p.wallpaper_colour, p.reduce_transparency);
        let quit = gio::SimpleAction::new("quit", None);
        let a = app.clone();
        quit.connect_activate(move |_, _| a.quit());
        app.add_action(&quit);
        // A tapped notification: "printer/<id>", "stop/<id>", "spool/<id>", "spools", …
        let open = gio::SimpleAction::new("open", Some(gtk::glib::VariantTy::STRING));
        let a = app.clone();
        open.connect_activate(move |_, v| {
            if let Some(target) = v.and_then(|v| v.str().map(str::to_owned)) {
                activate(&a, true);
                if let Some(w) = ui::window::Window::current() {
                    ui::open_target(&w, &target);
                }
            }
        });
        app.add_action(&open);
        // Pause and resume from the progress notification, without opening the window.
        for (name, pause) in [("pause", true), ("resume", false)] {
            let act = gio::SimpleAction::new(name, Some(gtk::glib::VariantTy::INT64));
            act.connect_activate(move |_, v| {
                if let Some(id) = v.and_then(|v| v.get::<i64>()) {
                    notify::control(id, pause);
                }
            });
            app.add_action(&act);
        }
        app::start(app);
    });
    app.connect_command_line(|app, cl| {
        let args: Vec<String> = cl.arguments().iter().map(|a| a.to_string_lossy().to_string()).collect();
        let background = args.iter().any(|a| a == "--background");
        activate(app, !background && !BACKGROUND.swap(false, Ordering::SeqCst));
        let mut files = vec![];
        let mut i = 1;
        while i < args.len() {
            let a = &args[i];
            if a == "--open" {
                if let Some(t) = args.get(i + 1) {
                    activate(app, true);
                    if let Some(w) = ui::window::Window::current() {
                        ui::open_target(&w, t);
                    }
                }
                i += 2;
                continue;
            }
            if !a.starts_with("--") {
                files.push(cl.create_file_for_arg(a));
            }
            i += 1;
        }
        if !files.is_empty() {
            app.open(&files, "");
        }
        0.into()
    });
    app.connect_activate(|app| activate(app, !BACKGROUND.swap(false, Ordering::SeqCst)));
    // A 3MF, G-code or STL opened with PrintCtrl (Android: shared to PrintCtrl): uploaded only after
    // you confirm.
    app.connect_open(|app, files, _| {
        activate(app, true);
        let Some(w) = ui::window::Window::current() else { return };
        for f in files {
            if let Some(p) = f.path() {
                ui::open_target(&w, &format!("open-file:{}", p.display()));
            }
        }
    });
    let mut args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--background") {
        args.remove(i);
        BACKGROUND.store(true, Ordering::SeqCst);
    }
    app.run_with_args(&args)
}

fn activate(app: &adw::Application, show: bool) {
    // Started at login while NtfyCtrl does the background work: start-up already handed over
    // (registration up to date, own autostart entry gone); PrintCtrl runs again when it's woken.
    // Same with "Run in the background" off (start-up removed the autostart entry): end.
    if !show && ui::window::Window::current().is_none() && (ntfyctrl::in_use() || !data::prefs::load().run_in_background) {
        return;
    }
    if show {
        // (Each saved sign-in may go out once more.)
        data::refused::start_anew();
        notify::sign_in_again();
    }
    if let Some(w) = ui::window::Window::current() {
        if show {
            w.present();
        }
        return;
    }
    let win = ui::window::Window::new(app);
    win.start();
    if show {
        win.present();
    } else {
        // Started for notifications only: no window on screen, so the app lock counts as away.
        ui::lock::on_background();
    }
}
