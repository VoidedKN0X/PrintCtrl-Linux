// SPDX-License-Identifier: GPL-3.0-only
pub mod backup_whole;
pub mod calm;
pub mod inview;
pub mod number;
pub mod passing;
pub mod room;
pub mod title_slot;
pub mod touchtext;
pub mod slider;
pub mod fit;
pub mod unreadable;
#[cfg(feature = "testhooks")]
pub mod frametest;
pub mod flat;
pub mod glow;
pub mod blurbar;
pub mod archive;
pub mod camera;
pub mod charts;
pub mod home;
// (A timelapse only needs its rules.)
#[allow(dead_code)]
pub mod hwseek;
pub mod still;
pub mod images;
pub mod inventory;
pub mod library;
pub mod cover;
pub mod covered;
pub mod lock;
pub mod month;
pub mod near;
pub mod notifications;
pub mod printer;
pub mod printers;
pub mod projects;
pub mod pull;
pub mod qr;
pub mod queue;
pub mod send;
pub mod settings;
pub mod setup;
pub mod sheet;
pub mod spools;
pub mod release;
#[cfg(feature = "testhooks")]
pub mod soak;
pub mod util;
pub mod hint;
pub mod widgets;
pub mod window;
pub mod you;

use crate::data::servers::{self, Kind};
use window::Window;

/// Opens what a notification, the command line or PRINTCTRL_PAGE points at: a tab name ("printers",
/// "queue", "archive", "spools"), "printer/<id>", "stop/<id>" (asks whether to stop the print),
/// "spool/<id>", "inventory-spool/<id>", "open-file:<path>", or a screen name for testing.
pub fn open_target(win: &Window, target: &str) {
    if crate::data::lock::enabled() && !crate::data::lock::is_open() {
        lock::open_after_unlock(target);
        return;
    }
    if let Some(path) = target.strip_prefix("open-file:") {
        send::shared_file(win, path.into());
        return;
    }
    let parts: Vec<&str> = target.split('/').collect();
    let id = parts.get(1).and_then(|x| x.parse::<i64>().ok());
    match parts[0] {
        "printers" | "queue" | "archive" | "spools" if parts.len() == 1 => win.select_tab(parts[0]),
        "printer" => {
            if let Some(id) = id {
                win.select_tab("printers");
                printer::open(win, id, false);
            }
        }
        "stop" => {
            if let Some(id) = id {
                win.select_tab("printers");
                printer::open(win, id, true);
            }
        }
        "camera" => {
            if let Some(id) = id {
                camera::open(win, id);
            }
        }
        "files" => {
            if let Some(id) = id {
                printer::open_files(win, id);
            }
        }
        "charts" => {
            if let Some(id) = id {
                charts::open(win, id);
            }
        }
        "kprofiles" => {
            if let Some(id) = id {
                printer::open_kprofiles(win, id);
            }
        }
        "spool" => {
            win.select_tab("spools");
            if let Some(id) = id {
                if servers::get(Kind::Spoolman).is_some() {
                    spools::open_spool(win, id);
                } else {
                    inventory::open_spool(win, id);
                }
            }
        }
        "inventory-spool" => {
            win.select_tab("spools");
            if let Some(id) = id {
                inventory::open_spool(win, id);
            }
        }
        "add-spool" => spools::open_add(win),
        "add-inventory-spool" => inventory::open_add(win),
        "filaments" => spools::open_filaments(win),
        "scan" => spools::open_scan(win),
        "assign" => {
            if let Some(id) = id {
                spools::open_assign(win, id);
            }
        }
        "library" => library::open(win),
        "trash" => library::open_trash(win),
        "review" => queue::open_review(win),
        "send" => {
            if let Some(id) = id {
                send::open(win, id, false);
            }
        }
        "reprint" => {
            if let Some(id) = id {
                send::open(win, id, true);
            }
        }
        "archive-detail" => {
            if let Some(id) = id {
                archive::open_detail(win, id);
            }
        }
        "stats" => archive::open_stats(win),
        "projects" => projects::open(win),
        "project" => {
            if let Some(id) = id {
                projects::open_project(win, id);
            }
        }
        "you" => you::open(win),
        #[cfg(feature = "testhooks")]
        "toast" => win.toast("A message that is long enough to wrap over two lines"),
        "settings" => settings::open(win),
        "notifications" => notifications::open(win),
        "app-lock" => lock::pin_request(win, lock::Request::Enable, || {}),
        "setup" => {
            if let Some(k) = parts.get(1).and_then(|k| Kind::of(k)) {
                setup::open(win, k);
            }
        }
        _ => {}
    }
}
