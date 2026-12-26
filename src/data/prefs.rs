// SPDX-License-Identifier: GPL-3.0-only
//! The app's settings (AppSettings.kt): a JSON file in ~/.config/printctrl. Nothing secret: logins
//! live in servers.rs, the lock's keys in lock.rs.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

/// Things worth a notification (PrintEvent), each with its own switch.
pub const EVENTS: [&str; 7] = ["FINISHED", "FAILED", "PAUSED", "HMS", "RUNOUT", "AMS", "AI"];
/// Notification modes (NotifyMode).
pub const MODE_OFF: &str = "OFF";
pub const MODE_POLL: &str = "POLL";
pub const MODE_PUSH: &str = "PUSH";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Prefs {
    /// "SYSTEM", "LIGHT", "DARK" or "BLACK".
    pub theme: String,
    /// The old "colour from the system" setting (AppSettings.dynamicColor): kept in backups as on
    /// Android, where it no longer changes anything.
    pub dynamic_color: bool,
    /// "Colour from wallpaper" (on by default since Ctrl Island): the tones come from the phone's accent
    /// colour instead of PrintCtrl's teal. A new key, so the old switch (off by default) doesn't carry
    /// over, as on Android.
    pub wallpaper_colour: bool,
    /// Solid panels instead of glass.
    pub reduce_transparency: bool,
    /// Frames per second asked of Bambuddy's camera stream.
    pub camera_fps: u32,
    /// Keep the screen on while the full-screen camera is open.
    pub keep_screen_on_camera: bool,
    /// "OFF", "POLL" (every 15 minutes) or "PUSH" (ntfy, with an hourly check).
    pub notify_mode: String,
    /// "Run in the background": PrintCtrl keeps running after its window closes (alerts, a followed
    /// print, drying timers) and starts at login (NtfyCtrl may wake it). Off: only while it's open.
    pub run_in_background: bool,
    /// Ongoing notification with progress while a print runs.
    pub progress_notification: bool,
    /// PrintEvent names that are on.
    pub events: BTreeSet<String>,
    /// Grams; spools with less left get a warning.
    pub low_stock_grams: u32,
    pub low_stock_alerts: bool,
    pub first_layer_check: bool,
    pub drying_done: bool,
    /// ISO code to show costs in; empty means Bambuddy's.
    pub currency: String,
    /// App lock: "IMMEDIATELY", "MINUTE_1", "MINUTES_5", "MINUTES_15", "HOUR_1" or "RESTART".
    pub lock_timeout: String,
    /// "Hide in screenshots". Kept for the settings file; Phosh can't hide windows.
    pub hide_screenshots: bool,
    /// "Hide in recent apps". Kept for the settings file; Phosh can't hide windows.
    pub hide_recents: bool,
    /// Your ntfy server, e.g. https://ntfy.example.com (Android: the ntfy app's default server).
    pub push_server: String,
    /// The topic PrintCtrl listens on ("up" + random letters, as ntfy's UnifiedPush topics).
    pub push_topic: String,
    /// Spools tab: sort ("MATERIAL", "LEAST", "MOST", "RECENT", "NEWEST").
    pub spool_sort: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: "SYSTEM".into(),
            dynamic_color: false,
            wallpaper_colour: true,
            reduce_transparency: false,
            camera_fps: 5,
            keep_screen_on_camera: true,
            notify_mode: MODE_OFF.into(),
            run_in_background: true,
            progress_notification: true,
            events: EVENTS.iter().map(|s| s.to_string()).collect(),
            low_stock_grams: 150,
            low_stock_alerts: true,
            first_layer_check: true,
            drying_done: true,
            currency: String::new(),
            lock_timeout: "IMMEDIATELY".into(),
            hide_screenshots: false,
            hide_recents: false,
            push_server: String::new(),
            push_topic: String::new(),
            spool_sort: "MATERIAL".into(),
        }
    }
}

impl Prefs {
    /// Seconds away before the app lock asks again; None = only after a restart.
    pub fn lock_timeout_secs(&self) -> Option<i64> {
        match self.lock_timeout.as_str() {
            "MINUTE_1" => Some(60),
            "MINUTES_5" => Some(300),
            "MINUTES_15" => Some(900),
            "HOUR_1" => Some(3600),
            "RESTART" => None,
            _ => Some(0),
        }
    }
    /// The push address Bambuddy posts to: <server>/<topic>?up=1 (as ntfy hands out for UnifiedPush).
    pub fn push_endpoint(&self) -> Option<String> {
        if self.push_server.is_empty() || self.push_topic.is_empty() {
            return None;
        }
        Some(format!("{}/{}?up=1", self.push_server.trim_end_matches('/'), self.push_topic))
    }
    pub fn event_on(&self, e: &str) -> bool {
        self.events.contains(e)
    }
    pub fn notify_on(&self) -> bool {
        self.notify_mode != MODE_OFF
    }
    /// Something talks to the servers while PrintCtrl is in the background: notifications or the
    /// progress notification (AppSettings.backgroundUse).
    pub fn background_use(&self) -> bool {
        self.notify_on() || self.progress_notification
    }
    /// The theme name theme.rs understands.
    pub fn theme_key(&self) -> &'static str {
        match self.theme.as_str() {
            "LIGHT" => "light",
            "DARK" => "dark",
            "BLACK" => "black",
            _ => "system",
        }
    }
    fn clamp(mut self) -> Self {
        self.camera_fps = self.camera_fps.clamp(1, 30);
        self.low_stock_grams = self.low_stock_grams.min(5000);
        if ![MODE_OFF, MODE_POLL, MODE_PUSH].contains(&self.notify_mode.as_str()) {
            self.notify_mode = MODE_OFF.into();
        }
        self
    }
}

pub fn dir() -> PathBuf {
    // The unit tests have a folder of their own, on any machine.
    #[cfg(test)]
    let base = std::env::temp_dir().join(format!("printctrl-tests-{}", std::process::id()));
    #[cfg(not(test))]
    let base = gtk::glib::user_config_dir();
    base.join("printctrl")
}

/// What the notification checks remember, cached pictures (Android's noBackupFilesDir).
pub fn data_dir() -> PathBuf {
    gtk::glib::user_data_dir().join("printctrl")
}

/// Pictures and timelapses fetched for showing (Android's cacheDir).
pub fn cache_dir() -> PathBuf {
    gtk::glib::user_cache_dir().join("printctrl")
}

pub fn path() -> PathBuf {
    dir().join("settings.json")
}

/// The settings as they are now, one copy for all threads: a thread with an old copy of its own would write that whole
/// over what was changed since (a protection that was turned on, for example).
static CACHE: Mutex<Option<Prefs>> = Mutex::new(None);
/// One change at a time.
static CHANGING: Mutex<()> = Mutex::new(());

fn cache() -> MutexGuard<'static, Option<Prefs>> {
    CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    static WATCHERS: RefCell<Vec<(gtk::glib::WeakRef<gtk::Widget>, std::rc::Weak<dyn Fn(&Prefs)>)>> = const { RefCell::new(Vec::new()) };
}

/// The settings (any thread may call it).
pub fn load() -> Prefs {
    if let Some(p) = cache().clone() {
        return p;
    }
    let p = read();
    // (Changed while it was read: that counts.)
    cache().get_or_insert(p).clone()
}

/// Reads the file again (the background process and the window share it).
pub fn reload() -> Prefs {
    let _one = CHANGING.lock();
    *cache() = None;
    load()
}

/// Reads the file directly, without any cache (Tokio threads).
pub fn read() -> Prefs {
    read_from(&path())
}

/// Settings that are back at their start don't start anything in the background: what they said about it isn't
/// known, and with the app lock on that also decides whether the logins are sealed with it. What could still be
/// read of a damaged file counts.
fn read_from(path: &std::path::Path) -> Prefs {
    /// The one that is on at the start (notifications and push are off).
    #[derive(Serialize, Deserialize, Default)]
    #[serde(default)]
    struct Said {
        progress_notification: Option<bool>,
    }
    let (mut p, state) = crate::intact::load_checked::<Prefs>(path);
    if state.suspect() {
        p.progress_notification = crate::intact::load::<Said>(path).progress_notification == Some(true);
    }
    p.clamp()
}

/// False: it couldn't be written (which is said, saved.rs); the change then lasts until the app stops.
fn write(p: &Prefs) -> bool {
    let ok = crate::saved::json(p, |b| crate::intact::write(&path(), b));
    *cache() = Some(p.clone());
    ok
}

fn tell_watchers(p: &Prefs) {
    let list: Vec<_> = WATCHERS
        .try_with(|w| {
            let mut w = w.borrow_mut();
            w.retain(|(r, f)| r.upgrade().is_some() && f.strong_count() > 0);
            w.iter().filter_map(|(_, f)| f.upgrade()).collect()
        })
        .unwrap_or_default();
    for f in list {
        f(p);
    }
}

/// Changes the settings with `f` and saves them.
pub fn update(f: impl FnOnce(&mut Prefs)) -> Prefs {
    let one = CHANGING.lock();
    let mut p = load();
    f(&mut p);
    let p = p.clamp();
    write(&p);
    // (Before the watchers: they may change something themselves.)
    drop(one);
    tell_watchers(&p);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A thread that has read the settings before a change doesn't bring the old ones back with a change of its own.
    #[test]
    fn a_change_on_another_thread_keeps_what_was_changed_since() {
        assert!(path().starts_with(std::env::temp_dir()), "only in a test folder");
        // (Open to the tests that aren't root.)
        std::fs::create_dir_all(dir()).unwrap();
        update(|p| p.reduce_transparency = false);
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (ready, is_ready) = std::sync::mpsc::channel::<()>();
        let other = std::thread::spawn(move || {
            assert!(!load().reduce_transparency);
            ready.send(()).unwrap();
            wait.recv().unwrap();
            assert!(load().reduce_transparency);
            update(|p| p.theme = "BLACK".into());
        });
        is_ready.recv().unwrap();
        update(|p| p.reduce_transparency = true);
        go.send(()).unwrap();
        other.join().unwrap();
        for p in [load(), crate::intact::load::<Prefs>(&path())] {
            assert!(p.reduce_transparency && p.theme == "BLACK");
        }
    }

    #[test]
    fn damaged_settings_run_nothing_in_the_background() {
        let d = std::env::temp_dir().join(format!("printctrl-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("settings.json");
        let background = |json: &str| {
            std::fs::write(&f, json).unwrap();
            read_from(&f).background_use()
        };
        // Nothing of it could be read, or not these two.
        for damaged in ["", r#"{"notify_mode":"POLL","progress_noti"#, r#"{"theme":5}"#, r#"{"theme":5,"notify_mode":"OFF"}"#, r#"{"theme":5,"notify_mode":7,"progress_notification":"tr"}"#, r#"{"progress_notification":null}"#, r#"{"theme":5,"progress_notification":false}"#] {
            assert!(!background(damaged), "{damaged}");
        }
        // It still says that they are on.
        assert!(background(r#"{"theme":5,"progress_notification":true}"#) && background(r#"{"theme":5,"notify_mode":"PUSH"}"#));
        // A good file, also one from before there was this setting.
        assert!(background("{}") && background(r#"{"progress_notification":true}"#) && !background(r#"{"progress_notification":false}"#));
        // Saved again after the damage: still off, and that is a good file.
        std::fs::write(&f, "{").unwrap();
        std::fs::write(&f, serde_json::to_vec(&read_from(&f)).unwrap()).unwrap();
        assert!(!read_from(&f).background_use());
        // There, but it can't be opened.
        std::fs::remove_file(&f).unwrap();
        std::fs::create_dir(&f).unwrap();
        assert!(!read_from(&f).background_use());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
