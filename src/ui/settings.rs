// SPDX-License-Identifier: GPL-3.0-only
//! Settings (SettingsScreen.kt, BackupSection.kt, SettingsBackup.kt): notifications, appearance,
//! privacy and security (the app lock), the low-stock level, the currency, the camera, and backing up
//! the settings and server addresses to a file (never API keys, passwords or proxy logins).

use std::rc::Rc;

use adw::prelude::*;
use serde_json::{Value, json};

use crate::ui::backup_whole;
use crate::data::servers::{self, Kind, Server};
use crate::data::{fprint, lock, prefs};
use crate::i18n::{f, p, t};
use crate::rt;
use crate::ui::lock as lock_ui;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

thread_local! {
    /// The fingerprint row that shows now: this page is built anew every time it shows.
    static FP_ROW: std::cell::RefCell<gtk::glib::WeakRef<adw::SwitchRow>> = std::cell::RefCell::new(gtk::glib::WeakRef::new());
}

fn sync_fp_row() {
    if let Some(r) = FP_ROW.with(|r| r.borrow().upgrade()) {
        r.set_active(lock::biometric_enabled());
    }
}

pub fn open(win: &Window) {
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let fill: Rc<dyn Fn()> = {
        let (holder, win) = (holder.clone(), win.clone());
        Rc::new(move || {
            widgets::clear_box(&holder);
            holder.append(&content(&win));
        })
    };
    fill();
    let (page, _) = widgets::page(t("Settings"), &widgets::scroll(&holder));
    // The lock may have been turned on or off on a PIN screen: show it as it is now.
    let f2 = fill.clone();
    page.connect_showing(move |_| f2());
    win.push(&page);
}

fn mode_label(m: &str) -> &'static str {
    match m {
        prefs::MODE_POLL => t("Check every 15 minutes"),
        prefs::MODE_PUSH => t("Instantly, through ntfy"),
        _ => t("Off"),
    }
}

const CURRENCIES: [(&str, &str); 17] = [
    ("EUR", "Euro (€)"),
    ("USD", "US Dollar ($)"),
    ("GBP", "British Pound (£)"),
    ("CHF", "Swiss Franc (CHF)"),
    ("SEK", "Swedish Krona (kr)"),
    ("NOK", "Norwegian Krone (kr)"),
    ("DKK", "Danish Krone (kr.)"),
    ("PLN", "Polish Zloty (zł)"),
    ("CZK", "Czech Koruna (Kč)"),
    ("HUF", "Hungarian Forint (Ft)"),
    ("CAD", "Canadian Dollar (CA$)"),
    ("AUD", "Australian Dollar (A$)"),
    ("NZD", "New Zealand Dollar (NZ$)"),
    ("JPY", "Japanese Yen (¥)"),
    ("CNY", "Chinese Yuan (CN¥)"),
    ("INR", "Indian Rupee (₹)"),
    ("BRL", "Brazilian Real (R$)"),
];

fn content(win: &Window) -> gtk::Box {
    let body = widgets::column();
    let s = prefs::load();

    let g = Group::new(None);
    let w = win.clone();
    g.add(&widgets::nav_row(t("Notifications"), Some(mode_label(&s.notify_mode)), Some("preferences-system-notifications-symbolic"), move || crate::ui::notifications::open(&w)));
    body.append(&g.root);

    let g = Group::new(Some(t("Appearance")));
    g.add(&widgets::choice_row(
        win,
        t("Theme"),
        Some("weather-clear-night-symbolic"),
        vec![("SYSTEM".to_string(), t("Follow system").to_string()), ("LIGHT".into(), t("Light").into()), ("DARK".into(), t("Dark").into()), ("BLACK".into(), t("Pure black").into())],
        s.theme.clone(),
        |v| {
            let p = prefs::update(|p| p.theme = v.clone());
            crate::theme::apply(p.theme_key());
        },
    ));
    g.add(&widgets::switch_row(t("Colour from wallpaper"), Some(t("Use your wallpaper's colour as the accent instead of this app's own")), None, s.wallpaper_colour, |on| {
        let p = prefs::update(|p| p.wallpaper_colour = on);
        crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency);
    }));
    g.add(&widgets::switch_row(t("Reduce transparency"), Some(t("Solid panels instead of glass, nothing blurred")), None, s.reduce_transparency, |on| {
        let p = prefs::update(|p| p.reduce_transparency = on);
        crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency);
    }));
    body.append(&g.root);

    body.append(&privacy_group(win, &s));

    let g = Group::new(Some(t("Spools"))).with_footer(t("Spools with less filament left than this are marked in the Spools tab."));
    g.add(&widgets::choice_row(win, t("Warn below"), None, [50u32, 100, 150, 200, 250, 300, 500].iter().map(|v| (*v, f("{a0} g", &[("a0", v)]))).collect(), s.low_stock_grams, |v| {
        prefs::update(|p| p.low_stock_grams = v);
    }));
    body.append(&g.root);

    let g = Group::new(Some(t("Costs"))).with_footer(t("The currency print costs are shown in. Bambuddy works out the costs from the prices you entered there, so this only changes the symbol, it doesn't convert amounts. To change it everywhere, set the currency in Bambuddy's settings."));
    let mut options = vec![(String::new(), t("Same as Bambuddy").to_string())];
    options.extend(CURRENCIES.iter().map(|(c, n)| (c.to_string(), n.to_string())));
    g.add(&widgets::choice_row(win, t("Currency"), None, options, s.currency.clone(), |v| {
        prefs::update(|p| p.currency = v);
    }));
    body.append(&g.root);

    let g = Group::new(Some(t("Camera"))).with_footer(t("The picture comes from Bambuddy, which shares one camera connection to the printer with everyone watching. The A1 and P1 cameras send about one picture a second whatever you pick here."));
    g.add(&widgets::choice_row(win, t("Frame rate"), None, [1u32, 2, 5, 10].iter().map(|v| (*v, p("{a0} frame a second", "{a0} frames a second", *v as i64, &[("a0", v)]))).collect(), s.camera_fps, |v| {
        prefs::update(|p| p.camera_fps = v);
    }));
    g.add(&widgets::switch_row(t("Keep the screen on in full-screen camera"), None, None, s.keep_screen_on_camera, |on| {
        prefs::update(|p| p.keep_screen_on_camera = on);
    }));
    body.append(&g.root);

    body.append(&backup_group(win));
    body
}

/// Privacy and security: the shared Ctrl series app lock, then the two Hide switches.
fn privacy_group(win: &Window, s: &prefs::Prefs) -> gtk::Box {
    let lock_on = lock::enabled();
    let footer = if lock_on && s.background_use() {
        t("Notifications or the progress notification are on, so they can still reach your printers while PrintCtrl is locked: your API key and logins are then only encrypted with a key in the phone's keyring, as without the app lock. Turn notifications and the progress notification off to keep them sealed with your PIN too. Pause and Resume in the progress notification keep working after you unlock your phone. PrintCtrl has no analytics or tracking.")
    } else {
        t("PrintCtrl has no analytics or tracking. It only talks to your own Bambuddy and Spoolman servers. With push through ntfy on, it also connects to the ntfy server you chose.")
    };
    let g = Group::new(Some(t("Privacy and security"))).with_footer(footer);
    let w = win.clone();
    let sw = widgets::switch_row(t("App lock"), Some(t("Ask for an app PIN (and optionally your fingerprint) when opening PrintCtrl. While locked, your API key and logins stay encrypted with the PIN")), Some("system-lock-screen-symbolic"), lock_on, move |on| {
        if on == lock::enabled() {
            return;
        }
        lock_ui::pin_request(&w, if on { lock_ui::Request::Enable } else { lock_ui::Request::Disable }, || {});
    });
    g.add(&sw);
    // Back on Settings without finishing the PIN screen: the switch shows the real state.
    sw.connect_map(|r| r.set_active(lock::enabled()));
    if lock_on {
        let w = win.clone();
        g.add(&widgets::nav_row(t("Change app PIN"), Some(&f("At least {a0} digits, separate from your phone's PIN", &[("a0", &lock::PIN_MIN)])), Some("dialog-password-symbolic"), move || lock_ui::pin_request(&w, lock_ui::Request::Change, || {})));
        let w = win.clone();
        let bio = widgets::switch_row(t("Unlock with fingerprint"), Some(t("Your fingerprint, checked by the phone itself. The PIN is still needed after a restart and every 72 hours.")), Some("auth-fingerprint-symbolic"), lock::biometric_enabled(), move |on| {
            if on == lock::biometric_enabled() {
                return;
            }
            if !on {
                lock::disable_biometric();
                return;
            }
            let w = w.clone();
            rt::spawn_local(async move {
                if !fprint::available().await {
                    w.toast(t("Set up a fingerprint on this phone first"));
                    return sync_fp_row();
                }
                // (Left without the PIN: the row is right again when this page shows, below.)
                let w2 = w.clone();
                lock_ui::pin_request(&w, lock_ui::Request::Fingerprint, move || {
                    let (w, at, front) = (w2.clone(), lock::locks(), w2.widget().clone());
                    w.toast(t("Touch the fingerprint sensor"));
                    let stays = lock_ui::page_stays(&w);
                    rt::spawn_local(async move {
                        let matched = fprint::ask(None, || lock::locks() == at && front.is_active() && stays()).await == fprint::Answer::Match;
                        // (No answer about the fingers: nothing to compare with at the next lock.)
                        let fingers = if matched { fprint::fingers().await.filter(|f| !f.is_empty()) } else { None };
                        let ok = lock::locks() == at && fingers.is_some_and(|f| lock::enable_biometric(&f));
                        if !ok && lock::locks() == at {
                            w.toast(t("Couldn't set up fingerprint unlock"));
                        }
                        sync_fp_row();
                    });
                });
            });
        });
        FP_ROW.with(|r| r.replace(bio.downgrade()));
        bio.connect_map(|r| r.set_active(lock::biometric_enabled()));
        g.add(&bio);
        let b2 = bio.clone();
        rt::spawn_local(async move {
            if !fprint::available().await && !lock::biometric_enabled() {
                b2.set_subtitle(t("Set up a fingerprint on this phone first"));
            }
        });
        g.add(&widgets::choice_row(
            win,
            t("Lock again"),
            Some("alarm-symbolic"),
            vec![
                ("IMMEDIATELY".to_string(), t("As soon as you leave the app").to_string()),
                ("MINUTE_1".into(), t("After 1 minute away").into()),
                ("MINUTES_5".into(), t("After 5 minutes away").into()),
                ("MINUTES_15".into(), t("After 15 minutes away").into()),
                ("HOUR_1".into(), t("After 1 hour away").into()),
                ("RESTART".into(), t("Only when the app restarts").into()),
            ],
            s.lock_timeout.clone(),
            |v| {
                prefs::update(|p| p.lock_timeout = v);
            },
        ));
    }
    // Phosh can't keep an app out of screenshots or the app switcher; the switches are kept for
    // the settings file and say so.
    g.add(&widgets::switch_row(t("Hide in screenshots"), Some(&format!("{}\n{}", t("Screenshots and screen recordings show a blank screen"), t("Not possible on Phosh"))), Some("view-conceal-symbolic"), s.hide_screenshots, |on| {
        prefs::update(|p| p.hide_screenshots = on);
    }));
    g.add(&widgets::switch_row(t("Hide in recent apps"), Some(&format!("{}\n{}", t("The recent apps view shows a blank card instead of the app"), t("Not possible on Phosh"))), Some("view-dual-symbolic"), s.hide_recents, |on| {
        prefs::update(|p| p.hide_recents = on);
    }));
    g.root
}

// ---------------------------------------------------------------- back up and restore

const FORMAT: &str = "printctrl-settings";
const VERSION: i64 = 1;
const MAX_BYTES: u64 = 256 * 1024;

fn server_json(s: &Server) -> Value {
    json!({
        "addresses": s.addresses,
        "active": s.active_index(),
        "pins": s.pins,
        "hadApiKey": s.has_key,
        "hadLogin": !s.username.is_empty() || s.has_password,
    })
}

/// The backup file (SettingsBackups.export): settings and server addresses, never secrets.
fn export(p: &prefs::Prefs) -> String {
    let now = gtk::glib::DateTime::now_local().ok().and_then(|d| d.format_iso8601().ok()).map(|s| s.to_string()).unwrap_or_default();
    let mut v = json!({
        "format": FORMAT,
        "version": VERSION,
        "appVersion": env!("CARGO_PKG_VERSION"),
        "createdAt": now,
        "settings": {
            "theme": p.theme,
            "dynamicColor": p.dynamic_color,
            "cameraFps": p.camera_fps,
            "keepScreenOnCamera": p.keep_screen_on_camera,
            "notifyMode": p.notify_mode,
            "progressNotification": p.progress_notification,
            "events": p.events.iter().collect::<Vec<_>>(),
            "lowStockGrams": p.low_stock_grams,
            "lowStockAlerts": p.low_stock_alerts,
            "firstLayerCheck": p.first_layer_check,
            "dryingDone": p.drying_done,
            "currency": p.currency,
        },
    });
    if let Some(b) = servers::get(Kind::Bambuddy) {
        v["bambuddy"] = server_json(&b);
    }
    if let Some(s) = servers::get(Kind::Spoolman) {
        v["spoolman"] = server_json(&s);
    }
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// Reads and checks a backup file. Err(true) for a newer version, Err(false) when it isn't one.
fn parse(text: &str) -> Result<Value, bool> {
    let v: Value = serde_json::from_str(text).map_err(|_| false)?;
    if v.get("format").and_then(|f| f.as_str()) != Some(FORMAT) {
        return Err(false);
    }
    if v.get("version").and_then(|x| x.as_i64()).unwrap_or(1) > VERSION {
        return Err(true);
    }
    for k in ["bambuddy", "spoolman"] {
        if let Some(s) = v.get(k).filter(|s| !s.is_null()) {
            let addrs = s.get("addresses").and_then(|a| a.as_array()).cloned().unwrap_or_default();
            if addrs.is_empty() || addrs.iter().any(|a| !a.as_str().is_some_and(servers::has_scheme)) {
                return Err(false);
            }
        }
    }
    Ok(v)
}

fn addresses_of(v: &Value) -> Vec<String> {
    v.get("addresses").and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).take(2).collect()).unwrap_or_default()
}

/// The http:// addresses in the file that aren't set up here yet.
fn new_http(v: &Value) -> Vec<String> {
    let known: Vec<String> = [Kind::Bambuddy, Kind::Spoolman].iter().filter_map(|k| servers::get(*k)).flat_map(|s| s.addresses).collect();
    let mut out: Vec<String> = vec![];
    for k in ["bambuddy", "spoolman"] {
        if let Some(s) = v.get(k).filter(|s| !s.is_null()) {
            for a in addresses_of(s) {
                if a.to_lowercase().starts_with("http://") && !known.contains(&a) && !out.contains(&a) {
                    out.push(a);
                }
            }
        }
    }
    out
}

/// Applies the file. Servers in it replace the ones here; secrets stay only when the file adds no
/// address this server doesn't already have. Pins from the file are never trusted. Returns the servers
/// whose key, login or certificate has to be entered again, and whether one was a certificate.
fn restore(v: &Value) -> anyhow::Result<(Vec<Kind>, bool)> {
    let s = v.get("settings").cloned().unwrap_or(json!({}));
    prefs::update(|p| {
        if let Some(x) = s.get("theme").and_then(|x| x.as_str()).filter(|x| ["SYSTEM", "LIGHT", "DARK", "BLACK"].contains(x)) {
            p.theme = x.into();
        }
        if let Some(x) = s.get("dynamicColor").and_then(|x| x.as_bool()) {
            p.dynamic_color = x;
        }
        if let Some(x) = s.get("cameraFps").and_then(|x| x.as_i64()).filter(|x| (1..=30).contains(x)) {
            p.camera_fps = x as u32;
        }
        if let Some(x) = s.get("keepScreenOnCamera").and_then(|x| x.as_bool()) {
            p.keep_screen_on_camera = x;
        }
        if let Some(x) = s.get("notifyMode").and_then(|x| x.as_str()).filter(|x| [prefs::MODE_OFF, prefs::MODE_POLL, prefs::MODE_PUSH].contains(x)) {
            p.notify_mode = x.into();
        }
        if let Some(x) = s.get("progressNotification").and_then(|x| x.as_bool()) {
            p.progress_notification = x;
        }
        if let Some(list) = s.get("events").and_then(|x| x.as_array()) {
            p.events = list.iter().filter_map(|e| e.as_str()).filter(|e| prefs::EVENTS.contains(e)).map(str::to_string).collect();
        }
        if let Some(x) = s.get("lowStockGrams").and_then(|x| x.as_i64()).filter(|x| (0..=5000).contains(x)) {
            p.low_stock_grams = x as u32;
        }
        if let Some(x) = s.get("lowStockAlerts").and_then(|x| x.as_bool()) {
            p.low_stock_alerts = x;
        }
        if let Some(x) = s.get("firstLayerCheck").and_then(|x| x.as_bool()) {
            p.first_layer_check = x;
        }
        if let Some(x) = s.get("dryingDone").and_then(|x| x.as_bool()) {
            p.drying_done = x;
        }
        if let Some(x) = s.get("currency").and_then(|x| x.as_str()) {
            p.currency = x.to_string();
        }
    });
    let mut missing = vec![];
    let mut trust_again = false;
    for (kind, key) in [(Kind::Bambuddy, "bambuddy"), (Kind::Spoolman, "spoolman")] {
        let Some(b) = v.get(key).filter(|b| !b.is_null()) else { continue };
        let here = servers::get(kind);
        let addresses = addresses_of(b);
        let same = here.as_ref().is_some_and(|h| addresses.iter().all(|a| h.addresses.contains(a)));
        let origins: Vec<String> = addresses.iter().filter_map(|a| servers::origin(a)).collect();
        let kept_pins = here.as_ref().map(|h| h.pins.iter().filter(|(o, _)| origins.contains(o)).map(|(a, b)| (a.clone(), b.clone())).collect()).unwrap_or_default();
        let active = b.get("active").and_then(|x| x.as_u64()).unwrap_or(0) as usize;
        let server = Server {
            active: active.min(addresses.len().saturating_sub(1)).min(1),
            addresses: addresses.clone(),
            username: if same { here.as_ref().map(|h| h.username.clone()).unwrap_or_default() } else { String::new() },
            pins: if same { here.as_ref().map(|h| h.pins.clone()).unwrap_or_default() } else { kept_pins },
            has_key: false,
            has_password: false,
        };
        let pins_after = server.pins.clone();
        if same {
            servers::save(kind, server, None)?;
        } else {
            servers::save(kind, server, Some(&servers::Secrets::default()))?;
        }
        let had_key = b.get("hadApiKey").and_then(|x| x.as_bool()).unwrap_or(false);
        let had_login = b.get("hadLogin").and_then(|x| x.as_bool()).unwrap_or(false);
        let key_gone = had_key && !same;
        let login_gone = had_login && !same;
        let file_pins: Vec<String> = b.get("pins").and_then(|p| p.as_object()).map(|m| m.keys().cloned().collect()).unwrap_or_default();
        let pin_gone = file_pins.iter().any(|o| origins.contains(o) && !pins_after.contains_key(o));
        if pin_gone {
            trust_again = true;
        }
        if key_gone || login_gone || pin_gone {
            missing.push(kind);
        }
    }
    Ok((missing, trust_again))
}

fn apply_restore(win: &Window, v: &Value) {
    match restore(v) {
        Ok((missing, trust_again)) => {
            let p = prefs::load();
            crate::theme::apply(p.theme_key());
            crate::theme::set_options(p.wallpaper_colour, p.reduce_transparency);
            crate::app::background_changed();
            // The page behind still shows the choices from before.
            win.nav().visible_page().map(|p| p.emit_by_name::<()>("showing", &[]));
            if missing.is_empty() {
                win.toast(t("Settings restored"));
                return;
            }
            let d = adw::AlertDialog::new(Some(t("Settings restored")), Some(if trust_again {
                t("API keys, logins and trusted certificates aren't restored from settings files. Open the server, enter its key or login again and check its certificate's fingerprint, so PrintCtrl can connect.")
            } else {
                t("API keys and logins aren't in settings files. Enter them again so PrintCtrl can connect.")
            }));
            d.connect_map(|d| crate::ui::widgets::whole_buttons(d.upcast_ref()));
            let first = missing[0];
            d.add_responses(&[("later", t("Later")), ("open", if first == Kind::Bambuddy { t("Set up Bambuddy") } else { t("Set up Spoolman") })]);
            d.set_response_appearance("open", adw::ResponseAppearance::Suggested);
            d.set_close_response("later");
            let w = win.clone();
            d.connect_response(None, move |_, r| {
                if r == "open" {
                    crate::ui::setup::open(&w, first);
                }
            });
            d.present(Some(win.widget()));
        }
        Err(_) => win.toast(t("Couldn't restore the settings")),
    }
}

/// What the file is made of, each with what is said when some of it couldn't be read.
fn made_of() -> [(std::path::PathBuf, &'static str); 2] {
    [(crate::data::prefs::path(), t("Settings: some are back to what they were at the start. Check them.")), (crate::data::servers::path(), t("Servers: some may be missing. Add them again."))]
}

/// False, with the reason shown, while something of it can't be opened.
fn can(win: &Window, title: &str) -> bool {
    backup_whole::can(win.widget(), title, &made_of(), false)
}

fn backup_group(win: &Window) -> gtk::Box {
    let g = Group::new(Some(t("Backup"))).with_footer(t("The file holds your settings and server addresses, but no API keys, passwords or proxy logins: after restoring on another phone you enter those again. On this phone, a server at the same address keeps its key."));
    let w = win.clone();
    g.add(&widgets::nav_row(t("Back up settings"), Some(t("Save them as a file, for example in Downloads or a cloud folder")), Some("document-save-symbolic"), move || {
        if !can(&w, t("No file was written")) {
            return;
        }
        let day = gtk::glib::DateTime::now_local().ok().and_then(|d| d.format("%Y-%m-%d").ok()).map(|s| s.to_string()).unwrap_or_default();
        let d = gtk::FileDialog::builder().title(t("Back up settings")).initial_name(format!("printctrl-settings-{day}.json")).build();
        lock_ui::expect_return();
        let w2 = w.clone();
        d.save(Some(w.widget()), gtk::gio::Cancellable::NONE, move |r| {
            let Ok(file) = r else { return };
            let text = export(&prefs::load());
            if !can(&w2, t("No file was written")) {
                return;
            }
            let ok = file.path().is_some_and(|p| crate::data::save_as::write(&p, text.as_bytes()).is_ok());
            if ok && backup_whole::said_missing(w2.widget(), &made_of()) {
                return;
            }
            w2.toast(if ok { t("Settings saved") } else { t("Couldn't save the file") });
        });
    }));
    let w = win.clone();
    g.add(&widgets::nav_row(t("Restore settings"), Some(t("Load a settings file saved before")), Some("document-open-symbolic"), move || {
        if !can(&w, t("Nothing was restored")) {
            return;
        }
        let d = gtk::FileDialog::builder().title(t("Restore settings")).build();
        lock_ui::expect_return();
        let w2 = w.clone();
        d.open(Some(w.widget()), gtk::gio::Cancellable::NONE, move |r| {
            let Ok(file) = r else { return };
            // A settings file is a few kilobytes; anything far bigger isn't one.
            let text = file.path().and_then(|p| {
                if std::fs::metadata(&p).map(|m| m.len()).unwrap_or(u64::MAX) > MAX_BYTES {
                    return None;
                }
                std::fs::read_to_string(p).ok()
            });
            let parsed = match text {
                Some(t2) => parse(&t2),
                None => Err(false),
            };
            let v = match parsed {
                Ok(v) => v,
                Err(newer) => {
                    w2.toast(if newer { t("This file is from a newer PrintCtrl. Update the app first.") } else { t("That isn't a PrintCtrl settings file") });
                    return;
                }
            };
            let mut lines = vec![];
            for (k, name) in [("bambuddy", "Bambuddy"), ("spoolman", "Spoolman")] {
                if let Some(s) = v.get(k).filter(|s| !s.is_null()) {
                    lines.push(format!("{name}: {}", addresses_of(s).join(", ")));
                }
            }
            let created: String = v.get("createdAt").and_then(|c| c.as_str()).unwrap_or("?").chars().take(10).collect();
            let servers_text = if lines.is_empty() { t("No servers in this file.").to_string() } else { lines.join("\n") };
            let w3 = w2.clone();
            widgets::confirm(&w2, t("Restore these settings?"), Some(&f("Settings saved on {a0} replace the ones here.\n\n{a1}\n\nServers in the file replace the ones set up here; a server the file doesn't have stays as it is.", &[("a0", &created), ("a1", &servers_text)])), t("Restore"), false, move || {
                // Plain HTTP to an address that isn't set up here yet: the usual warning first.
                let http = new_http(&v);
                if http.is_empty() {
                    apply_restore(&w3, &v);
                    return;
                }
                let (w4, v2) = (w3.clone(), v.clone());
                let d = adw::AlertDialog::new(Some(t("Use an unencrypted connection?")), Some(&f("This settings file has servers at addresses that use an unencrypted connection:\n\n{a0}\n\nIf you restore it, your API key and everything else is sent to them unencrypted and anyone on the network can read it. Only do this on a network you trust.", &[("a0", &http.join("\n"))])));
                d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Use HTTP"))]);
                d.set_close_response("cancel");
                d.connect_response(None, move |_, r| {
                    if r == "ok" {
                        apply_restore(&w4, &v2);
                    } else {
                        w4.toast(t("Nothing was restored."));
                    }
                });
                d.present(Some(w3.widget()));
            });
        });
    }));
    g.root
}
