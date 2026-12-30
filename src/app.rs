// SPDX-License-Identifier: GPL-3.0-only
//! What ties the app together (AppContainer.kt): live printer updates while the window is on screen
//! or the progress notification needs them, locking and unlocking, and forgetting what was kept from
//! a server that was removed.

use crate::data::{prefs, servers};

/// A short vibration through feedbackd (Android's haptic feedback). Does nothing without feedbackd.
pub fn haptic(event: &'static str) {
    crate::haptic::haptic(crate::app_id(), event);
}

/// Called once at start-up.
pub fn start(app: &adw::Application) {
    seed_for_testing();
    // NtfyCtrl wakes PrintCtrl for a push or a due check (see ntfyctrl.rs).
    crate::ntfyctrl::install_action(app, crate::notify::on_wake);
    crate::notify::start(app);
}

/// Testing hook: PRINTCTRL_SEED="bambuddy|<address>|<key>;spoolman|<address>|" saves those servers when
/// none is set up yet, so screens can be checked on a device against a test server without typing.
fn seed_for_testing() {
    let Ok(seed) = crate::test_env("PRINTCTRL_SEED") else { return };
    for part in seed.split(';') {
        let f: Vec<&str> = part.split('|').collect();
        let (Some(kind), Some(addr)) = (f.first().and_then(|k| servers::Kind::of(k)), f.get(1)) else { continue };
        if servers::get(kind).is_some() {
            continue;
        }
        let server = servers::Server { addresses: vec![addr.to_string()], ..Default::default() };
        let _ = servers::save(kind, server, Some(&servers::Secrets { api_key: f.get(2).unwrap_or(&"").to_string(), password: String::new() }));
    }
}

/// The window is on screen: live updates run.
pub fn on_shown() {
    crate::live::acquire("ui");
}

thread_local! {
    static COVERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Nobody can see the window (behind another app, or the screen is off): the lists' own timers skip
/// their turn.
pub fn covered() -> bool {
    COVERED.with(|c| c.get())
}

/// PrintCtrl is behind another app or the screen is off (`away`), or back in front. Nothing is
/// drawn while away: the camera streams stop, and so does the window's hold on the live printer
/// state unless notifications are on (a print followed by the progress notification keeps its own
/// hold). Back in front both start again with a fresh full state.
pub fn on_covered(away: bool) {
    thread_local! {
        static LIVE_PAUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    COVERED.with(|c| c.set(away));
    if away {
        crate::ui::camera::pause();
        if crate::live::held_by("ui") && !crate::data::prefs::load().notify_on() {
            crate::live::release("ui");
            LIVE_PAUSED.with(|p| p.set(true));
        }
    } else {
        crate::ui::camera::resume();
        if LIVE_PAUSED.with(|p| p.replace(false)) {
            crate::live::acquire("ui");
        }
    }
}

/// The window went away (hidden or closed).
pub fn on_hidden() {
    crate::live::release("ui");
}

/// Locked: the key is gone from memory; with a sealed API key the clients drop it too. Pictures and
/// timelapses cached on disk are removed.
pub fn on_locked() {
    if servers::seal_policy() {
        crate::live::restart();
        crate::ui::camera::reset();
    }
    let _ = std::fs::remove_dir_all(prefs::cache_dir());
}

pub fn on_unlocked() {
    crate::api::forget_clients();
    crate::live::restart();
    crate::notify::apply();
}

/// After a server is removed: drops what the app kept from it on the phone, so no printer or job
/// names, pictures, timelapses or notifications from it stay behind.
pub fn forget_server_data(kind: servers::Kind) {
    crate::ui::images::clear();
    crate::ui::camera::reset();
    match kind {
        servers::Kind::Bambuddy => {
            crate::notify::forget_printers();
            let _ = std::fs::remove_dir_all(prefs::cache_dir());
        }
        servers::Kind::Spoolman => crate::notify::forget_low_stock(),
    }
}

/// Settings that change what runs in the background were changed: reseal the key and apply.
pub fn background_changed() {
    if crate::data::lock::is_open() || !crate::data::lock::enabled() {
        // (On a thread of its own: it asks the keyring, and the window doesn't wait for that.)
        std::thread::spawn(|| {
            let _ = servers::reseal_all();
        });
    }
    crate::notify::apply();
}
