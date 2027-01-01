// SPDX-License-Identifier: GPL-3.0-only
//! Notifications (Notifier.kt, EventDetector.kt, PollWorker.kt, PushMessages.kt, PrintMonitorService.kt,
//! FirstLayerCheck.kt, DryingWatch.kt, LowStock.kt, KnownPrinters.kt).
//!
//! - Every printer update (live while PrintCtrl runs, or a background check) is compared with the last
//!   state seen, which is kept sealed on disk, and turned into events: finished, failed, paused, runout,
//!   printer errors, AMS problems and AI detection.
//! - "Check every 15 minutes" checks the printers and spools itself; "Instantly, through ntfy" listens
//!   on your own ntfy server's topic over HTTP streaming (Bambuddy's webhook posts there) and still
//!   checks every hour as a fallback. With either on, PrintCtrl keeps running with the window closed and
//!   starts at login with --background.
//! - The progress notification shows while a print runs, with progress, layers, time left, a camera
//!   picture and Pause/Resume and Stop. While it's needed PrintCtrl keeps its live connection open.
//! - With the app lock on, notifications name no printer, job, file or spool and show no picture.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Mutex;

use adw::prelude::*;
use base64::Engine;
use futures_util::StreamExt;
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::bambuddy::{HmsError, Phase, PrinterStatus};
use crate::api::{self, J};
use crate::data::servers::Kind;
use crate::data::{cache, lock, prefs, refused, servers};
use crate::i18n::{f, p, t};
use crate::live::{self, LivePrinter};
use crate::rt;

// ---------------------------------------------------------------- what the checks remember

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
struct Seen {
    phase: String,
    hms: BTreeSet<String>,
    job: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
struct Memory {
    /// EventDetector: per printer id.
    events: BTreeMap<String, Seen>,
    /// FirstLayerCheck: the print already checked per printer ("<archive>|<job>").
    first_layer: BTreeMap<String, String>,
    /// DryingWatch: AMS units drying per printer.
    drying: BTreeMap<String, BTreeSet<i64>>,
    /// Units the user stopped from PrintCtrl ("<printer>:<ams>"): no "finished" for them.
    drying_stopped: BTreeSet<String>,
    /// KnownPrinters: id and name only.
    known: Vec<(i64, String)>,
    /// LowStock: spools low at the last check, and the threshold, per source.
    low: BTreeMap<String, (BTreeSet<i64>, u32)>,
}

static MEMORY: Mutex<()> = Mutex::new(());

fn read_memory() -> Memory {
    cache::read_json::<Memory>("notify", "state").unwrap_or_default()
}

fn write_memory(m: &Memory) {
    cache::write_json("notify", "state", m);
}

/// Changes what the checks remember (any thread, one at a time).
fn remember<T>(f: impl FnOnce(&mut Memory) -> T) -> T {
    // (Its key is asked for first: nobody waits for the turn behind the keyring's question.)
    crate::data::keys::get(crate::data::keys::DATA, true);
    let _g = MEMORY.lock();
    let mut m = read_memory();
    let before = serde_json::to_string(&m).unwrap_or_default();
    let out = f(&mut m);
    // A sealed copy looks different every time: only written when something changed.
    if serde_json::to_string(&m).unwrap_or_default() != before {
        write_memory(&m);
    }
    out
}

/// Forgets every printer (Bambuddy was removed).
pub fn forget_printers() {
    remember(|m| {
        m.events.clear();
        m.first_layer.clear();
        m.drying.clear();
        m.drying_stopped.clear();
        m.known.clear();
    });
    if let Some(app) = app() {
        for id in SHOWN.with(|s| s.borrow().keys().cloned().collect::<Vec<_>>()) {
            crate::ntfyctrl::withdraw(&app, &format!("progress-{id}"));
        }
        SHOWN.with(|s| s.borrow_mut().clear());
    }
}

pub fn forget_low_stock() {
    remember(|m| m.low.retain(|k, _| k.starts_with("inventory")));
}

/// The user stopped drying `ams` from PrintCtrl: no "finished" notification for it.
pub fn drying_stopped_by_user(printer: i64, ams: i64) {
    let key = format!("{printer}:{ams}");
    rt::rt().spawn(async move {
        remember(|m| m.drying_stopped.insert(key));
    });
}

// ---------------------------------------------------------------- posts

#[derive(Clone, Debug)]
struct Post {
    id: String,
    title: String,
    body: String,
    priority: gio::NotificationPriority,
    /// What a tap opens ("printer/3", "spool/7", "spools").
    open: String,
    /// (label, action, printer id) buttons; action "app.pause", "app.resume" or "app.open" ("stop/<id>").
    buttons: Vec<(String, String, Value)>,
    picture: Option<Vec<u8>>,
}

fn post(title: String, body: String, priority: gio::NotificationPriority, id: String, open: String) -> Post {
    Post { id, title, body, priority, open, buttons: vec![], picture: None }
}

/// With the app lock on, notifications leave out printer and job names, file and spool names and
/// camera pictures.
fn hide_names() -> bool {
    lock::enabled()
}

fn send(app: &adw::Application, p: &Post) {
    crate::debug(&format!("notify: post {} \"{}\"", p.id, p.title));
    let mut n = crate::ntfyctrl::Note::new(&p.title);
    if !p.body.is_empty() {
        n.set_body(Some(&p.body));
    }
    n.set_priority(p.priority);
    match &p.picture {
        Some(b) => n.set_icon(&gio::BytesIcon::new(&glib::Bytes::from(b))),
        None => n.set_icon(&gio::ThemedIcon::new(crate::APP_ID)),
    }
    n.set_default_action_and_target_value("app.open", Some(&p.open.to_variant()));
    for (label, action, target) in &p.buttons {
        let v = match target {
            Value::Number(x) => x.as_i64().unwrap_or(0).to_variant(),
            Value::String(s) => s.to_variant(),
            _ => continue,
        };
        n.add_button_with_target_value(label, action, Some(&v));
    }
    crate::ntfyctrl::send(app, Some(&p.id), &n);
}

fn event_title(event: &str, printer: &str, hide: bool) -> String {
    if hide {
        return match event {
            "FINISHED" => t("Print finished"),
            "FAILED" => t("Print failed"),
            "PAUSED" => t("Print paused"),
            "HMS" => t("A printer has an error"),
            "RUNOUT" => t("Filament ran out"),
            "AMS" => t("AMS needs attention"),
            _ => t("Possible print failure"),
        }
        .to_string();
    }
    let a = [("a0", &printer as &dyn std::fmt::Display)];
    match event {
        "FINISHED" => f("{a0} finished", &a),
        "FAILED" => f("{a0}: print failed", &a),
        "PAUSED" => f("{a0} paused", &a),
        "HMS" => f("{a0} has an error", &a),
        "RUNOUT" => f("{a0}: filament ran out", &a),
        "AMS" => f("{a0}: AMS needs attention", &a),
        _ => f("{a0}: possible print failure", &a),
    }
}

fn event_post(printer_id: i64, printer: &str, event: &str, detail: Option<String>) -> Post {
    let hide = hide_names();
    let problem = event != "FINISHED";
    let idx = prefs::EVENTS.iter().position(|e| *e == event).unwrap_or(0);
    post(
        event_title(event, printer, hide),
        if hide { String::new() } else { detail.unwrap_or_default() },
        if problem { gio::NotificationPriority::High } else { gio::NotificationPriority::Normal },
        format!("event-{}", 20_000 + printer_id * 16 + idx as i64),
        if printer_id >= 0 { format!("printer/{printer_id}") } else { "printers".into() },
    )
}

/// HMS codes start with the module: 07 is the AMS, 12 the AMS lite, 0C the camera's AI detectors.
fn classify(e: &HmsError) -> &'static str {
    let code = e.key().unwrap_or_default();
    if code.starts_with("07") || code.starts_with("12") {
        "AMS"
    } else if code.starts_with("0C") {
        "AI"
    } else {
        "HMS"
    }
}

/// EventDetector.observe: what changed since the state seen before, as notifications.
fn observe_events(m: &mut Memory, id: i64, name: &str, st: &PrinterStatus, p: &prefs::Prefs) -> Vec<Post> {
    let key = id.to_string();
    let now = Seen { phase: st.phase().name().into(), hms: st.hms_errors.iter().filter_map(|e| e.key()).collect(), job: st.job_name() };
    let before = m.events.insert(key.clone(), now.clone());
    let Some(before) = before else { return vec![] };
    if !p.notify_on() {
        return vec![];
    }
    let phase = st.phase();
    // Offline and unknown say nothing about the print, so they never count as a change.
    if phase == Phase::Offline || phase == Phase::Unknown {
        m.events.insert(key, before);
        return vec![];
    }
    // With push on, Bambuddy reports most events itself: only pauses and runout from here.
    let local: &[&str] = if p.notify_mode == prefs::MODE_POLL { &prefs::EVENTS } else { &["PAUSED", "RUNOUT"] };
    let mut out = vec![];
    let mut emit = |event: &str, detail: Option<String>| {
        if p.event_on(event) && local.contains(&event) {
            out.push(event_post(id, name, event, detail));
        }
    };
    let was = Phase::from_name(&before.phase).unwrap_or(Phase::Unknown);
    let job = st.job_name().or(before.job.clone());
    if was.is_active() && phase == Phase::Finished {
        emit("FINISHED", job.clone());
    }
    if was.is_active() && phase == Phase::Failed {
        emit("FAILED", job.clone());
    }
    if was != Phase::Paused && phase == Phase::Paused {
        if st.expected_tray.is_some() {
            emit("RUNOUT", Some(f("{a0} is paused until you load filament.", &[("a0", &job.clone().unwrap_or_default())])));
        } else {
            emit("PAUSED", job.clone());
        }
    }
    for e in &st.hms_errors {
        let Some(k) = e.key() else { continue };
        if before.hms.contains(&k) || !(1..=2).contains(&e.severity) {
            continue;
        }
        let detail = e.description.clone().filter(|d| !d.trim().is_empty()).unwrap_or(k);
        emit(classify(e), Some(detail));
    }
    out
}

const EARLY_LAYERS: i64 = 4;
const EARLY_PERCENT: f64 = 15.0;

/// FirstLayerCheck.observe: Some(job name) when a picture should be posted now.
fn observe_first_layer(m: &mut Memory, id: i64, st: &PrinterStatus, p: &prefs::Prefs) -> Option<(String, Option<String>)> {
    let key = id.to_string();
    let phase = st.phase();
    if phase == Phase::Offline || phase == Phase::Unknown {
        return None;
    }
    if !phase.is_active() {
        if m.first_layer.remove(&key).is_some() {
            WITHDRAW.with(|w| w.borrow_mut().push(format!("first-layer-{id}")));
        }
        return None;
    }
    let layer = st.layer_num?;
    if phase == Phase::Preparing || layer == 1 {
        m.first_layer.remove(&key);
        return None;
    }
    if layer < 2 || phase != Phase::Printing {
        return None;
    }
    let job = format!("{}|{}", st.current_archive_id.map(|a| a.to_string()).unwrap_or_default(), st.job_name().unwrap_or_default());
    if m.first_layer.get(&key) == Some(&job) {
        return None;
    }
    m.first_layer.insert(key, job.clone());
    if !p.first_layer_check {
        return None;
    }
    let total = st.total_layers.unwrap_or(0);
    let early = layer <= EARLY_LAYERS.max(total / 10) && st.progress.unwrap_or(0.0) <= EARLY_PERCENT;
    if !early {
        return None;
    }
    Some((job, st.job_name()))
}

/// DryingWatch.observe: units that finished (or failed) drying, and the longest time left.
fn observe_drying(m: &mut Memory, id: i64, name: &str, st: &PrinterStatus, p: &prefs::Prefs) -> (Vec<Post>, i64) {
    let phase = st.phase();
    if phase == Phase::Offline || phase == Phase::Unknown {
        return (vec![], 0);
    }
    let Some(units) = &st.ams else { return (vec![], 0) };
    let key = id.to_string();
    let now: BTreeSet<i64> = units.iter().filter(|u| u.drying()).map(|u| u.id).collect();
    let before = m.drying.insert(key, now.clone());
    let longest = units.iter().filter(|u| u.drying()).map(|u| u.dry_time).max().unwrap_or(0);
    let Some(before) = before else { return (vec![], longest) };
    let mut out = vec![];
    for ams in before.difference(&now) {
        let stopped = m.drying_stopped.remove(&format!("{id}:{ams}"));
        if stopped || !p.drying_done || !p.notify_on() {
            continue;
        }
        let unit = units.iter().find(|u| u.id == *ams);
        let failed = unit.is_some_and(|u| u.dry_status == 5);
        let hide = hide_names();
        let ams_name = crate::fmt::ams_unit_name(*ams);
        let title = if hide {
            if failed { t("AMS stopped drying").to_string() } else { t("AMS finished drying").to_string() }
        } else if failed {
            f("{a0}: {a1} stopped drying", &[("a0", &name), ("a1", &ams_name)])
        } else {
            f("{a0}: {a1} finished drying", &[("a0", &name), ("a1", &ams_name)])
        };
        let body = if failed {
            t("The AMS reported an error and ended the cycle. Check the printer.").to_string()
        } else {
            match unit.and_then(|u| u.dry_filament.clone()).filter(|x| !x.trim().is_empty() && !hide) {
                Some(fil) => f("{a0} is dry and ready to print.", &[("a0", &fil)]),
                None => t("The filament is dry and ready to print.").to_string(),
            }
        };
        out.push(post(title, body, if failed { gio::NotificationPriority::High } else { gio::NotificationPriority::Normal }, format!("drying-{id}-{ams}"), format!("printer/{id}")));
    }
    (out, longest)
}

/// Everything one set of printer states asks for (any thread).
fn observe_all(list: &[(i64, String, PrinterStatus)], p: &prefs::Prefs) -> (Vec<Post>, Vec<(i64, String, Option<String>)>, Vec<(i64, i64)>) {
    remember(|m| {
        let mut posts = vec![];
        let mut first = vec![];
        let mut drying = vec![];
        for (id, name, st) in list {
            posts.extend(observe_events(m, *id, name, st, p));
            if let Some((job, job_name)) = observe_first_layer(m, *id, st, p) {
                first.push((*id, job, job_name));
            }
            let (d, longest) = observe_drying(m, *id, name, st, p);
            posts.extend(d);
            if longest > 0 {
                drying.push((*id, longest));
            }
        }
        let known: Vec<(i64, String)> = list.iter().map(|(id, n, _)| (*id, n.clone())).collect();
        if !known.is_empty() && known != m.known {
            m.known = known;
        }
        (posts, first, drying)
    })
}

fn first_layer_post(id: i64, printer: &str, job: Option<String>, picture: Option<Vec<u8>>) -> Post {
    let hide = hide_names();
    let body = match job.filter(|j| !j.trim().is_empty() && !hide) {
        Some(j) => f("Have a look at {a0} before it goes on: is it sticking and evenly laid down?", &[("a0", &j)]),
        None => t("Have a look before it goes on: is it sticking and evenly laid down?").to_string(),
    };
    let title = if hide { t("First layer done").to_string() } else { f("First layer done on {a0}", &[("a0", &printer)]) };
    let mut p = post(title, body, gio::NotificationPriority::Normal, format!("first-layer-{id}"), format!("printer/{id}"));
    p.picture = picture.filter(|_| !hide);
    p.buttons = vec![pause_button(id, true), (t("Stop").to_string(), "app.open".into(), Value::String(format!("stop/{id}")))];
    p
}

/// Pause or resume from a notification; with the app lock on it opens the printer page instead.
fn pause_button(id: i64, pause: bool) -> (String, String, Value) {
    let label = if pause { t("Pause") } else { t("Resume") }.to_string();
    if hide_names() {
        (label, "app.open".into(), Value::String(format!("printer/{id}")))
    } else {
        (label, if pause { "app.pause" } else { "app.resume" }.into(), Value::from(id))
    }
}

// ---------------------------------------------------------------- the progress notification

fn progress_post(p: &LivePrinter, picture: Option<Vec<u8>>) -> Post {
    let s = p.status.clone().unwrap_or_default();
    let phase = s.phase();
    let percent = s.progress.map(|x| x.round() as i64).unwrap_or(0).clamp(0, 100);
    let hide = hide_names();
    let name = p.name();
    let title = match (hide, phase) {
        (true, Phase::Paused) => f("Print paused at {a0}%", &[("a0", &percent)]),
        (true, Phase::Preparing) => t("Print getting ready").to_string(),
        (true, _) => f("Print running · {a0}%", &[("a0", &percent)]),
        (false, Phase::Paused) => f("{a0} · paused at {a1}%", &[("a0", &name), ("a1", &percent)]),
        (false, Phase::Preparing) => f("{a0} · getting ready", &[("a0", &name)]),
        _ => f("{a0} · {a1}%", &[("a0", &name), ("a1", &percent)]),
    };
    let mut facts = vec![];
    if let (Some(l), Some(tot)) = (s.layer_num, s.total_layers.filter(|t| *t > 0)) {
        facts.push(f("Layer {a0} of {a1}", &[("a0", &l), ("a1", &tot)]));
    }
    if let Some(left) = s.remaining_time.filter(|l| *l > 0) {
        facts.push(f("{a0} left", &[("a0", &crate::fmt::minutes(left))]));
        facts.push(f("Done {a0}", &[("a0", &crate::fmt::at(crate::fmt::now_ms() + left * 60_000))]));
    }
    let job = s.job_name().filter(|_| !hide);
    let body = [job, Some(facts.join("  ·  ")).filter(|x| !x.is_empty())].into_iter().flatten().collect::<Vec<_>>().join("\n");
    let mut out = post(title, body, gio::NotificationPriority::Low, format!("progress-{}", p.id()), format!("printer/{}", p.id()));
    out.picture = picture.filter(|_| !hide);
    if phase == Phase::Paused {
        out.buttons.push(pause_button(p.id(), false));
    } else if phase == Phase::Printing {
        out.buttons.push(pause_button(p.id(), true));
    }
    // Stopping can't be undone, so it opens the app and asks first.
    out.buttons.push((t("Stop").to_string(), "app.open".into(), Value::String(format!("stop/{}", p.id()))));
    out
}

thread_local! {
    static APP: RefCell<Option<adw::Application>> = const { RefCell::new(None) };
    /// Progress notifications on screen: printer id → what they say.
    static SHOWN: RefCell<HashMap<i64, String>> = RefCell::new(HashMap::new());
    static PICTURES: RefCell<HashMap<i64, (i64, Option<Vec<u8>>)>> = RefCell::new(HashMap::new());
    static WITHDRAW: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static IDLE_SINCE: Cell<i64> = const { Cell::new(0) };
    static LAST_ACTIVE: RefCell<BTreeSet<i64>> = const { RefCell::new(BTreeSet::new()) };
    static OBSERVING: Cell<bool> = const { Cell::new(false) };
    static PENDING: RefCell<Option<live::State>> = const { RefCell::new(None) };
    static TIMER: RefCell<Option<(u32, glib::SourceId)>> = const { RefCell::new(None) };
    static DRY_TIMERS: RefCell<HashMap<i64, (i64, glib::SourceId)>> = RefCell::new(HashMap::new());
    static PUSH: RefCell<Option<(String, rt::TaskGuard)>> = const { RefCell::new(None) };
    static PUSH_STATE: Cell<PushState> = const { Cell::new(PushState::Off) };
    static CHECKING: Cell<bool> = const { Cell::new(false) };
    static HELD: RefCell<Option<gio::ApplicationHoldGuard>> = const { RefCell::new(None) };
    static WATCHERS: RefCell<Vec<(glib::WeakRef<gtk::Widget>, std::rc::Weak<dyn Fn()>)>> = const { RefCell::new(Vec::new()) };
}

fn app() -> Option<adw::Application> {
    APP.with(|a| a.borrow().clone())
}

/// Keeps the progress notifications in step with the printers.
fn render_progress(state: &live::State) {
    let Some(app) = app() else { return };
    let p = prefs::load();
    let active: Vec<LivePrinter> = if p.progress_notification { state.printers.iter().filter(|x| x.phase().is_active()).cloned().collect() } else { vec![] };
    let ids: BTreeSet<i64> = active.iter().map(|x| x.id()).collect();
    for lp in &active {
        ensure_picture(lp.id());
        let picture = PICTURES.with(|m| m.borrow().get(&lp.id()).and_then(|(_, b)| b.clone()));
        let post = progress_post(lp, picture.clone());
        let sig = format!("{}|{}|{:?}|{}", post.title, post.body, post.buttons.iter().map(|b| &b.0).collect::<Vec<_>>(), picture.as_ref().map(|b| b.len()).unwrap_or(0));
        if SHOWN.with(|s| s.borrow().get(&lp.id()) != Some(&sig)) {
            send(&app, &post);
            SHOWN.with(|s| s.borrow_mut().insert(lp.id(), sig));
        }
    }
    let gone: Vec<i64> = SHOWN.with(|s| s.borrow().keys().filter(|k| !ids.contains(k)).cloned().collect());
    for id in gone {
        crate::ntfyctrl::withdraw(&app, &format!("progress-{id}"));
        SHOWN.with(|s| s.borrow_mut().remove(&id));
        PICTURES.with(|m| m.borrow_mut().remove(&id));
    }
    // Keep the live connection while a print runs; let it go a minute after the last one ends.
    if !ids.is_empty() {
        IDLE_SINCE.with(|i| i.set(0));
        if p.progress_notification && !live::held_by("monitor") {
            live::acquire("monitor");
            apply_hold();
        }
    } else if live::held_by("monitor") {
        let now = crate::fmt::now_ms();
        let since = IDLE_SINCE.with(|i| if i.get() == 0 { i.set(now); now } else { i.get() });
        if now - since > 60_000 || !p.progress_notification {
            live::release("monitor");
            IDLE_SINCE.with(|i| i.set(0));
            apply_hold();
        } else {
            glib::timeout_add_seconds_local_once(61, || render_progress(&live::state()));
        }
    }
}

/// A camera picture for the progress notification, refreshed every two minutes.
fn ensure_picture(id: i64) {
    let now = crate::fmt::now_ms();
    let due = PICTURES.with(|m| m.borrow().get(&id).is_none_or(|(at, _)| now - at > 120_000));
    if !due || hide_names() {
        return;
    }
    PICTURES.with(|m| {
        let old = m.borrow().get(&id).and_then(|(_, b)| b.clone());
        m.borrow_mut().insert(id, (now, old));
    });
    rt::spawn_local(async move {
        let pic = rt::run(async move {
            let api = api::client(Kind::Bambuddy)?;
            api::camera::snapshot(&api, id).await.and_then(|b| crate::ui::images::shrink_jpeg(&b, 256))
        })
        .await;
        if pic.is_some() {
            PICTURES.with(|m| m.borrow_mut().insert(id, (crate::fmt::now_ms(), pic)));
            SHOWN.with(|s| s.borrow_mut().remove(&id));
            render_progress(&live::state());
        }
    });
}

/// Every printer update feeds the notifications (AppContainer.onPrinters).
fn on_printers(state: &live::State) {
    render_progress(state);
    let active_now: BTreeSet<i64> = state.printers.iter().filter(|x| x.phase().is_active()).map(|x| x.id()).collect();
    let ended = LAST_ACTIVE.with(|l| l.replace(active_now.clone())).difference(&active_now).count() > 0;
    // A print just ended: check the spools for low stock straight away.
    if ended && prefs::load().notify_on() {
        glib::timeout_add_seconds_local_once(5, check_now);
    }
    if !state.loaded || state.error.is_some() {
        return;
    }
    // One observation at a time; the newest state waits its turn.
    if OBSERVING.with(|o| o.replace(true)) {
        PENDING.with(|p| p.replace(Some(state.clone())));
        return;
    }
    let list: Vec<(i64, String, PrinterStatus)> = state.printers.iter().filter_map(|x| x.status.clone().map(|s| (x.id(), x.name(), s))).collect();
    rt::spawn_local(async move {
        process(list).await;
        OBSERVING.with(|o| o.set(false));
        if let Some(next) = PENDING.with(|p| p.take()) {
            on_printers_observe_only(&next);
        }
    });
}

fn on_printers_observe_only(state: &live::State) {
    if OBSERVING.with(|o| o.replace(true)) {
        PENDING.with(|p| p.replace(Some(state.clone())));
        return;
    }
    let list: Vec<(i64, String, PrinterStatus)> = state.printers.iter().filter_map(|x| x.status.clone().map(|s| (x.id(), x.name(), s))).collect();
    rt::spawn_local(async move {
        process(list).await;
        OBSERVING.with(|o| o.set(false));
        if let Some(next) = PENDING.with(|p| p.take()) {
            on_printers_observe_only(&next);
        }
    });
}

/// Observes `list` off the main thread and posts what it asks for.
async fn process(list: Vec<(i64, String, PrinterStatus)>) {
    let p = prefs::reload();
    let p2 = p.clone();
    let (posts, first, drying) = rt::run(async move { observe_all(&list, &p2) }).await;
    let Some(application) = app() else { return };
    for w in WITHDRAW.with(|w| w.take()) {
        crate::ntfyctrl::withdraw(&application, &w);
    }
    for x in &posts {
        send(&application, x);
    }
    for (id, job, job_name) in first {
        let name = live::printer(id).map(|x| x.name()).unwrap_or_default();
        rt::spawn_local(async move {
            let pic = rt::run(async move {
                let api = api::client(Kind::Bambuddy)?;
                api::camera::snapshot(&api, id).await.and_then(|b| crate::ui::images::shrink_jpeg(&b, 512))
            })
            .await;
            // Not if the print ended (or another started) while the picture was on its way.
            let still = rt::run(async move { read_memory().first_layer.get(&id.to_string()) == Some(&job) }).await;
            if still {
                if let Some(app) = app() {
                    send(&app, &first_layer_post(id, &name, job_name, pic));
                }
            }
        });
    }
    // While a cycle runs, a check is planned for just after it should end, so the notification comes
    // on time even with the window closed.
    if p.drying_done && p.notify_on() {
        for (id, minutes) in drying {
            plan_drying_check(id, minutes);
        }
    }
}

fn plan_drying_check(id: i64, minutes: i64) {
    let end = crate::fmt::now_ms() + (minutes + 3) * 60_000;
    let replan = DRY_TIMERS.with(|d| d.borrow().get(&id).is_none_or(|(at, _)| (at - end).abs() >= 10 * 60_000));
    if !replan {
        return;
    }
    let src = glib::timeout_add_seconds_local_once(((minutes + 3) * 60) as u32, move || {
        DRY_TIMERS.with(|d| d.borrow_mut().remove(&id));
        check_now();
        apply_hold();
    });
    if let Some((_, old)) = DRY_TIMERS.with(|d| d.borrow_mut().insert(id, (end, src))) {
        old.remove();
    }
    // Woken by NtfyCtrl: stay until the cycle's end is checked.
    apply_hold();
}

// ---------------------------------------------------------------- low stock

struct StockItem {
    id: i64,
    name: String,
    material: Option<String>,
    left: f64,
}

fn evaluate_low(m: &mut Memory, key: &str, items: Vec<StockItem>, p: &prefs::Prefs, spoolman: bool) -> Vec<Post> {
    let threshold = p.low_stock_grams;
    let low: Vec<&StockItem> = items.iter().filter(|i| i.left < threshold as f64).collect();
    let ids: BTreeSet<i64> = low.iter().map(|i| i.id).collect();
    let known = m.low.insert(key.to_string(), (ids, threshold));
    // First run, or the threshold changed: just take note, so a new threshold doesn't flood the phone.
    let Some((known, before)) = known else { return vec![] };
    if before != threshold || !p.low_stock_alerts {
        return vec![];
    }
    let fresh: Vec<&&StockItem> = low.iter().filter(|i| !known.contains(&i.id)).collect();
    let hide = hide_names();
    if fresh.len() > 4 {
        return vec![post(
            p_count(fresh.len() as i64),
            f("Each has less than {a0} g left. Tap to see your spools.", &[("a0", &threshold)]),
            gio::NotificationPriority::Normal,
            "low-stock".into(),
            "spools".into(),
        )];
    }
    fresh
        .into_iter()
        .map(|i| {
            let name = match &i.material {
                Some(mat) if !i.name.to_lowercase().contains(&mat.to_lowercase()) => format!("{} {mat}", i.name),
                _ => i.name.clone(),
            };
            let title = if hide { t("Filament running low").to_string() } else { f("{a0} is running low", &[("a0", &name)]) };
            post(
                title,
                f("{a0} g left (you're told below {a1} g).", &[("a0", &(i.left.round() as i64)), ("a1", &threshold)]),
                gio::NotificationPriority::Normal,
                format!("low-stock-{}", i.id),
                if spoolman { format!("spool/{}", i.id) } else { format!("inventory-spool/{}", i.id) },
            )
        })
        .collect()
}

fn p_count(n: i64) -> String {
    p("{a0} spool is running low", "{a0} spools are running low", n, &[("a0", &n)])
}

async fn check_low_stock(p: &prefs::Prefs) -> Vec<Post> {
    if api::client(Kind::Spoolman).is_some() {
        let Some(sm) = may_ask(Kind::Spoolman) else { return vec![] };
        let mut said = vec![];
        let Some((spools, _)) = answered(Kind::Spoolman, sm.spools(0, 1000, "id:asc", false, None, None, None).await, &mut said) else { return said };
        let items = spools
            .into_iter()
            .filter(|s| !s.archived)
            .filter_map(|s| {
                let left = s.remaining_weight?;
                let name = s.filament.display_name();
                Some(StockItem { id: s.id, name: if name.is_empty() { format!("#{}", s.id) } else { name }, material: s.filament.material.clone(), left })
            })
            .collect();
        let p = p.clone();
        return remember(move |m| evaluate_low(m, "spoolman", items, &p, true));
    }
    if let Some(api) = may_ask(Kind::Bambuddy) {
        let Ok(inv) = api.inventory(true).await else { return vec![] };
        let Ok(spools) = inv.spools(false).await else { return vec![] };
        let items = spools
            .into_iter()
            .filter(|s| !s.archived())
            .map(|s| {
                let name = s.display_name();
                StockItem { id: s.id, name: if name.is_empty() { format!("#{}", s.id) } else { name }, material: Some(s.material.clone()).filter(|m| !m.trim().is_empty()), left: s.remaining() }
            })
            .collect();
        let key = if inv.via_spoolman { "inventory_spoolman" } else { "inventory_own" };
        let p = p.clone();
        return remember(move |m| evaluate_low(m, key, items, &p, false));
    }
    vec![]
}

// ---------------------------------------------------------------- checks

/// One check now (the timer, a push, a drying reminder), even with the window open. Never overlaps.
pub fn check_now() {
    check_now_then(|| {});
}

/// The client for a check without a tap; none for a sign-in the server refused, maybe in a process before this one.
fn may_ask(kind: Kind) -> Option<api::Api> {
    let api = api::client(kind)?;
    (!refused::is(kind.name(), &servers::stored_sign_in(kind))).then_some(api)
}

/// Bambuddy says no in its own JSON; the page of a proxy or VPN in between says nothing about the key. Spoolman has no sign-in
/// of its own: there the proxy is what refuses the saved name and password.
fn refuses(kind: Kind, e: &api::ApiError, has_password: bool) -> bool {
    match (kind, e) {
        (Kind::Bambuddy, api::ApiError::Status(401, said)) => said.is_some(),
        (Kind::Spoolman, api::ApiError::SpoolmanRefused(401, _)) => has_password,
        _ => false,
    }
}

/// What came of it. A refused sign-in is kept and said, once.
fn answered<T>(kind: Kind, r: Result<T, api::ApiError>, posts: &mut Vec<Post>) -> Option<T> {
    if r.as_ref().is_err_and(|e| refuses(kind, e, servers::read(kind).is_some_and(|s| s.has_password))) {
        refused::remember(kind.name(), &servers::stored_sign_in(kind));
        if prefs::read().notify_on() {
            let e = r.as_ref().err().map(|e| e.message()).unwrap_or_default();
            posts.push(post(f("Can't sign in to {a0}", &[("a0", &kind.name())]), e, gio::NotificationPriority::Normal, format!("sign-in-{}", kind.name()), "printers".into()));
        }
    }
    r.ok()
}

/// PrintCtrl is open again: what was said about a refused sign-in goes.
pub fn sign_in_again() {
    if let Some(app) = app() {
        for k in [Kind::Bambuddy, Kind::Spoolman] {
            crate::ntfyctrl::withdraw(&app, &format!("sign-in-{}", k.name()));
        }
    }
}

/// `check_now`, then `done` (also when a check was already running).
fn check_now_then(done: impl FnOnce() + 'static) {
    if CHECKING.with(|c| c.replace(true)) {
        done();
        return;
    }
    crate::debug("notify: check");
    changed();
    rt::spawn_local(async move {
        let p = prefs::reload();
        let blocked = api::blocked();
        let p2 = p.clone();
        let result = rt::run(async move {
            if blocked {
                return (None, vec![]);
            }
            let mut posts = vec![];
            let printers = match may_ask(Kind::Bambuddy) {
                Some(api) => answered(Kind::Bambuddy, live::fetch_all(&api).await, &mut posts),
                None => None,
            };
            if p2.notify_on() {
                posts.extend(check_low_stock(&p2).await);
            }
            (printers, posts)
        })
        .await;
        CHECKING.with(|c| c.set(false));
        let (printers, stock) = result;
        crate::debug(&format!("notify: checked, printers {:?}, blocked {blocked}", printers.as_ref().map(|l| l.len())));
        if let Some(list) = printers {
            let any_active = list.iter().any(|(_, s)| s.as_ref().is_some_and(|s| s.phase().is_active()));
            let obs: Vec<(i64, String, PrinterStatus)> = list.into_iter().filter_map(|(pr, s)| s.map(|s| (pr.id, if pr.name.trim().is_empty() { s.name.clone() } else { pr.name.clone() }, s))).collect();
            // With the live connection running, its own updates are observed already.
            if !live::held_by("ui") && !live::held_by("monitor") {
                process(obs).await;
            }
            if any_active && p.progress_notification && !live::held_by("monitor") {
                live::acquire("monitor");
                apply_hold();
            }
        }
        if let Some(app) = app() {
            for x in &stock {
                send(&app, x);
            }
        }
        changed();
        done();
    });
}

/// NtfyCtrl woke PrintCtrl: a message from Bambuddy on its topic (handled as its own stream did) or a
/// due check (every 15 minutes, or hourly besides push).
pub fn on_wake(trigger: crate::ntfyctrl::Trigger, work: crate::ntfyctrl::Work) {
    match trigger {
        crate::ntfyctrl::Trigger::Push { text, .. } => handle_push_then(&text, move || work.finish()),
        _ => check_now_then(move || work.finish()),
    }
}

/// What NtfyCtrl does for PrintCtrl: the push topic and the check interval (as `apply`). A print
/// followed by the progress notification keeps PrintCtrl running by itself.
fn registration(p: &prefs::Prefs) -> crate::ntfyctrl::Registration {
    let push = p.notify_mode == prefs::MODE_PUSH && !p.push_server.is_empty() && !p.push_topic.is_empty();
    let every = match p.notify_mode.as_str() {
        prefs::MODE_POLL => 15,
        prefs::MODE_PUSH => 60,
        _ => 0,
    };
    crate::ntfyctrl::Registration {
        name: "PrintCtrl",
        enabled: p.notify_on(),
        topics: if push { vec![(p.push_server.clone(), p.push_topic.clone())] } else { vec![] },
        check_every_min: every,
        // At login PrintCtrl checked 20 seconds after it had started.
        first_check_after_s: 20,
        push_min_gap_s: 0,
        extra_checks: vec![],
        resident: false,
        background_args: vec![],
        categories: vec![],
        settings_action: String::new(),
    }
}

/// Pause or resume from a notification button.
pub fn control(id: i64, pause: bool) {
    if lock::enabled() && !lock::is_open() {
        // Locked: the change is made on the printer's page, behind the PIN.
        if let Some(app) = app() {
            app.activate_action("open", Some(&format!("printer/{id}").to_variant()));
        }
        return;
    }
    // Kept running while the printer is asked (a process NtfyCtrl started for the tap ends soon).
    let hold = app().map(|a| a.hold());
    rt::spawn_local(async move {
        let _hold = hold;
        let r = rt::run(async move {
            let api = api::bambuddy()?;
            if pause { api.pause(id).await } else { api.resume(id).await }
        })
        .await;
        match r {
            Ok(()) => live::refresh(),
            Err(e) => {
                if let Some(app) = app() {
                    send(&app, &post(t("Printer update").to_string(), e.message(), gio::NotificationPriority::Normal, format!("control-{id}"), format!("printer/{id}")));
                }
            }
        }
    });
}

// ---------------------------------------------------------------- push (PushMessages.kt)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushState {
    Off,
    Connecting,
    Connected,
    Unavailable,
}

pub fn push_state() -> PushState {
    if crate::ntfyctrl::in_use() {
        // NtfyCtrl holds the stream: its state, in the same words.
        let p = prefs::load();
        if !(p.notify_mode == prefs::MODE_PUSH && !p.push_server.is_empty() && !p.push_topic.is_empty()) {
            return PushState::Off;
        }
        return match crate::ntfyctrl::stream_state(&p.push_server, &p.push_topic).as_deref() {
            Some("connected") => PushState::Connected,
            Some("waiting") | Some("failed") => PushState::Unavailable,
            _ => PushState::Connecting,
        };
    }
    PUSH_STATE.with(|p| p.get())
}

/// Calls `f` when the push state or a check changes, while `owner` is alive.
pub fn watch(owner: &impl IsA<gtk::Widget>, f: impl Fn() + 'static) {
    let weak = owner.upcast_ref::<gtk::Widget>().downgrade();
    WATCHERS.with(|w| w.borrow_mut().push((weak, crate::ui::release::tie(owner, std::rc::Rc::new(f) as std::rc::Rc<dyn Fn()>))));
}

fn changed() {
    let list: Vec<_> = WATCHERS.with(|w| {
        let mut w = w.borrow_mut();
        w.retain(|(r, f)| r.upgrade().is_some() && f.strong_count() > 0);
        w.iter().filter_map(|(_, f)| f.upgrade()).collect()
    });
    for f in list {
        f();
    }
}

/// Whether PrintCtrl keeps running with the window closed: notifications on, or a print is being
/// followed by the progress notification.
pub fn keeps_running() -> bool {
    // Handed over to NtfyCtrl, only a print followed by the progress notification (or a drying
    // cycle waiting for its end) keeps PrintCtrl running.
    // "Run in the background" off: nothing keeps it running once the window closes.
    let p = prefs::load();
    p.run_in_background && ((p.notify_on() && !crate::ntfyctrl::in_use()) || live::held_by("monitor") || DRY_TIMERS.with(|d| !d.borrow().is_empty()))
}

/// A new random ntfy topic ("up" + 12 letters and digits, as ntfy's own UnifiedPush topics).
pub fn new_topic() -> String {
    use rand::Rng;
    let chars: Vec<char> = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".chars().collect();
    let mut r = rand::thread_rng();
    format!("up{}", (0..22).map(|_| chars[r.gen_range(0..chars.len())]).collect::<String>())
}

/// Bambuddy's event names and the switch each falls under.
fn event_for(name: &str) -> Option<&'static str> {
    Some(match name {
        "print_complete" => "FINISHED",
        "print_failed" | "print_stopped" => "FAILED",
        "printer_error" => "HMS",
        "ai_failure_detection" => "AI",
        "ams_humidity_high" | "ams_temperature_high" | "ams_drying_suspended" | "ams_ht_humidity_high" | "ams_ht_temperature_high" | "print_missing_spool_assignment" => "AMS",
        "filament_low" => "RUNOUT",
        _ => return None,
    })
}

/// A message from Bambuddy's generic webhook, delivered through ntfy. Anyone who knows the push
/// address can post to it, so what's shown is kept short.
fn handle_push(text: &str) {
    handle_push_then(text, || {});
}

/// `handle_push`, with `done` once the check it starts is over.
fn handle_push_then(text: &str, done: impl FnOnce() + 'static) {
    let p = prefs::reload();
    if p.notify_mode != prefs::MODE_PUSH {
        done();
        return;
    }
    let obj: Option<Value> = serde_json::from_str::<Value>(text).ok().filter(|v| v.is_object());
    let str_of = |k: &str| obj.as_ref().and_then(|o| o.s(k)).filter(|s| !s.trim().is_empty()).map(|s| s.chars().take(500).collect::<String>());
    let event_name = str_of("event");
    let title = str_of("title");
    let message = str_of("message").or_else(|| if obj.is_none() { Some(text.chars().take(500).collect()) } else { None });
    let printer = str_of("printer");
    let printer_id = printer.as_ref().and_then(|name| {
        live::state().printers.iter().find(|x| x.name().eq_ignore_ascii_case(name)).map(|x| x.id()).or_else(|| read_memory().known.iter().find(|(_, n)| n.eq_ignore_ascii_case(name)).map(|(id, _)| *id))
    });
    // Every message is also a hint to look at the printers now (progress notification).
    check_now_then(done);
    if event_name.as_deref() == Some("print_start") {
        return;
    }
    let Some(app) = app() else { return };
    match event_name.as_deref().and_then(event_for) {
        Some(ev) => {
            if p.event_on(ev) {
                send(&app, &event_post(printer_id.unwrap_or(-1), &printer.clone().or(title.clone()).unwrap_or_default(), ev, message.or_else(|| str_of("filename"))));
            }
        }
        None => {
            if title.is_some() || message.is_some() {
                // Bambuddy's test message, or any other event: shown as it came, so a setup can be checked.
                let hide = hide_names();
                let shown_title = if hide { t("Printer update").to_string() } else { title.unwrap_or_else(|| "Bambuddy".into()) };
                let body = if hide { String::new() } else { message.unwrap_or_default() };
                let id = format!("push-{}", glib::compute_checksum_for_string(glib::ChecksumType::Sha1, &format!("{shown_title}{body}")).map(|s| s.to_string()).unwrap_or_default());
                send(&app, &post(shown_title, body, gio::NotificationPriority::Normal, id, printer_id.map(|i| format!("printer/{i}")).unwrap_or_else(|| "printers".into())));
            }
        }
    }
}

enum PushEvent {
    Open,
    Message(String),
    Down,
}

/// Listens on the ntfy topic over HTTP streaming (ntfy's /json endpoint).
fn start_push(server: String, topic: String) {
    let key = format!("{server}/{topic}");
    if PUSH.with(|p| p.borrow().as_ref().map(|(k, _)| k == &key)).unwrap_or(false) {
        return;
    }
    PUSH_STATE.with(|p| p.set(PushState::Connecting));
    let url = format!("{}/{}/json", server.trim_end_matches('/'), topic);
    let guard = rt::forward(
        move || subscribe(url),
        |ev: PushEvent| {
            match ev {
                PushEvent::Open => PUSH_STATE.with(|p| p.set(PushState::Connected)),
                PushEvent::Down => PUSH_STATE.with(|p| p.set(PushState::Unavailable)),
                PushEvent::Message(body) => {
                    PUSH_STATE.with(|p| p.set(PushState::Connected));
                    handle_push(&body);
                }
            }
            changed();
        },
    );
    PUSH.with(|p| p.replace(Some((key, guard))));
}

/// Follows the ntfy topic, reconnecting with a growing pause, for as long as somebody asks.
async fn listen(url: &str, tx: &async_channel::Sender<PushEvent>) {
    let client = reqwest::Client::builder()
        .referer(false)
        .use_preconfigured_tls(crate::api::tls::client_config(None))
        .user_agent(crate::api::USER_AGENT)
        .connect_timeout(std::time::Duration::from_secs(15))
        // ntfy sends a keepalive every 45 s.
        .read_timeout(std::time::Duration::from_secs(120))
        .build();
    let Ok(client) = client else { return };
    let mut pause = 5u64;
    loop {
        if let Ok(r) = client.get(url).send().await {
            if r.status().is_success() {
                pause = 5;
                let mut body = r.bytes_stream();
                let mut buf = Vec::new();
                while let Some(Ok(chunk)) = body.next().await {
                    buf.extend_from_slice(&chunk);
                    if buf.len() > 1024 * 1024 {
                        buf.clear();
                    }
                    while let Some(i) = buf.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = buf.drain(..=i).collect();
                        let Ok(v) = serde_json::from_slice::<Value>(&line) else { continue };
                        let out = match v.s("event").as_deref() {
                            Some("open") => Some(PushEvent::Open),
                            Some("message") => {
                                let msg = v.s("message").unwrap_or_default();
                                let text = if v.s("encoding").as_deref() == Some("base64") {
                                    base64::engine::general_purpose::STANDARD.decode(msg.trim()).ok().map(|b| String::from_utf8_lossy(&b).to_string()).unwrap_or_default()
                                } else {
                                    msg
                                };
                                Some(PushEvent::Message(text))
                            }
                            _ => None,
                        };
                        if let Some(o) = out {
                            if tx.send(o).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            }
        }
        if tx.send(PushEvent::Down).await.is_err() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_secs(pause)).await;
        pause = (pause * 2).min(300);
    }
}

/// The ntfy subscription as a stream of events; its connection goes when nobody listens any more (turned off, or
/// another address).
fn subscribe(url: String) -> async_channel::Receiver<PushEvent> {
    let (tx, rx) = async_channel::unbounded::<PushEvent>();
    rt::rt().spawn(async move {
        tokio::select! {
            _ = listen(&url, &tx) => {}
            _ = tx.closed() => {}
        }
    });
    rx
}

// ---------------------------------------------------------------- applying the settings

fn apply_hold() {
    let Some(app) = app() else { return };
    let on = keeps_running();
    HELD.with(|h| {
        let mut h = h.borrow_mut();
        if on && h.is_none() {
            *h = Some(app.hold());
        } else if !on {
            *h = None;
        }
    });
}

/// Applies the notification settings: checks every 15 or 60 minutes, the ntfy subscription, staying
/// alive with the window closed and starting at login.
pub fn apply() {
    let p = prefs::load();
    if app().is_none() {
        return;
    }
    if p.run_in_background && crate::ntfyctrl::in_use() {
        // NtfyCtrl listens and keeps the time; PrintCtrl only checks when it's woken.
        if let Some((_, id)) = TIMER.with(|t| t.borrow_mut().take()) {
            id.remove();
        }
        PUSH.with(|x| x.replace(None));
        PUSH_STATE.with(|x| x.set(PushState::Off));
        apply_hold();
        set_autostart(false);
        crate::ntfyctrl::register(&registration(&p));
        render_progress(&live::state());
        changed();
        return;
    }
    crate::ntfyctrl::unregister();
    let want = match p.notify_mode.as_str() {
        prefs::MODE_POLL => Some(15u32),
        prefs::MODE_PUSH => Some(60u32),
        _ => None,
    };
    let same = TIMER.with(|t| match t.borrow().as_ref() {
        Some((m, _)) => Some(*m) == want,
        None => want.is_none(),
    });
    if !same {
        if let Some((_, id)) = TIMER.with(|t| t.borrow_mut().take()) {
            id.remove();
        }
        if let Some(m) = want {
            let id = glib::timeout_add_seconds_local(m * 60, || {
                check_now();
                glib::ControlFlow::Continue
            });
            TIMER.with(|t| t.replace(Some((m, id))));
        }
    }
    if p.notify_mode == prefs::MODE_PUSH && !p.push_server.is_empty() && !p.push_topic.is_empty() {
        start_push(p.push_server.clone(), p.push_topic.clone());
    } else {
        PUSH.with(|x| x.replace(None));
        PUSH_STATE.with(|x| x.set(PushState::Off));
    }
    apply_hold();
    set_autostart(p.notify_on() && p.run_in_background);
    render_progress(&live::state());
    changed();
}

fn set_autostart(on: bool) {
    let dir = glib::user_config_dir().join("autostart");
    let file = dir.join("com.vknxworks.PrintCtrl.Background.desktop");
    if !on {
        let _ = std::fs::remove_file(file);
        return;
    }
    let exe = installed_exe("printctrl");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(file, format!("[Desktop Entry]\nType=Application\nName=PrintCtrl (notifications)\nComment=Watches your printers and tells you when a print finishes or needs attention\nExec={exe} --background\nIcon=com.vknxworks.PrintCtrl\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n"));
}

/// Takes back the progress notifications (PrintCtrl quits, or "Forgot PIN?").
pub fn withdraw_all() {
    let Some(app) = APP.with(|a| a.borrow().clone()) else { return };
    for id in SHOWN.with(|s| s.borrow().keys().cloned().collect::<Vec<_>>()) {
        crate::ntfyctrl::withdraw_now(&app, &format!("progress-{id}"));
    }
    SHOWN.with(|s| s.borrow_mut().clear());
}

/// Called once at start-up.
pub fn start(app: &adw::Application) {
    APP.with(|a| a.replace(Some(app.clone())));
    // A progress notification only stays true while PrintCtrl runs: when it quits, take them away
    // instead of leaving a frozen "42 %" behind.
    app.connect_shutdown(|_| withdraw_all());
    live::listen(on_printers);
    apply();
    if prefs::load().notify_on() && !crate::ntfyctrl::in_use() {
        // A first check soon after start (login), so nothing waits for the first interval.
        glib::timeout_add_seconds_local_once(20, check_now);
    }
}

/// Posts a test notification shaped like Bambuddy's webhook to the push address. True when ntfy took it.
pub async fn send_test(endpoint: String) -> bool {
    let client = reqwest::Client::builder().referer(false).use_preconfigured_tls(crate::api::tls::client_config(None)).user_agent(crate::api::USER_AGENT).timeout(std::time::Duration::from_secs(15)).build();
    let Ok(client) = client else { return false };
    let body = serde_json::json!({"event": "test", "title": "PrintCtrl", "message": t("PrintCtrl print notifications")}).to_string();
    client.post(&endpoint).header("Content-Type", "application/json").body(body).send().await.map(|r| r.status().is_success()).unwrap_or(false)
}

/// The path to start this app by (autostart entry): the running binary's, without the " (deleted)"
/// Linux adds to /proc/self/exe while an update replaces the file; if that file is gone, the
/// installed one in ~/.local/bin, or just the program's name.
fn installed_exe(name: &str) -> String {
    let exe = std::env::current_exe().ok().map(|p| p.display().to_string()).unwrap_or_default();
    let exe = exe.trim_end_matches(" (deleted)").to_string();
    let local = gtk::glib::home_dir().join(".local/bin").join(name);
    if !exe.is_empty() && std::path::Path::new(&exe).is_file() {
        exe
    } else if local.is_file() {
        local.display().to_string()
    } else {
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_servers_own_no_counts() {
        // (As the client itself makes them of a status.)
        let no = |kind, code, said: Option<&str>, has_password| refuses(kind, &api::Api::new(kind, "http://127.0.0.1:9", Default::default(), "", None).refusal(code, said.map(str::to_string)), has_password);
        assert!(no(Kind::Bambuddy, 401, Some("Invalid API key"), false));
        assert!(!no(Kind::Bambuddy, 401, None, true));
        assert!(!no(Kind::Bambuddy, 403, Some("Missing permission"), false));
        assert!(no(Kind::Spoolman, 401, None, true));
        assert!(!no(Kind::Spoolman, 401, None, false));
        assert!(!no(Kind::Spoolman, 403, None, true));
    }

    fn status(state: &str) -> PrinterStatus {
        PrinterStatus { id: 3, name: "Workshop".into(), connected: true, state: Some(state.into()), ..Default::default() }
    }

    fn ids(posts: &[Post]) -> Vec<String> {
        posts.iter().map(|p| p.id.clone()).collect()
    }

    fn event_id(event: &str) -> String {
        format!("event-{}", 20_000 + 3 * 16 + prefs::EVENTS.iter().position(|e| *e == event).unwrap() as i64)
    }

    /// What the event detector reports from one status to the next (checks without push).
    #[test]
    fn events_from_status_changes() {
        let p = prefs::Prefs { notify_mode: prefs::MODE_POLL.into(), ..Default::default() };
        let mut m = Memory::default();
        // The first status seen is only remembered.
        assert!(observe_events(&mut m, 3, "Workshop", &status("RUNNING"), &p).is_empty());
        // Still printing: nothing.
        assert!(observe_events(&mut m, 3, "Workshop", &status("RUNNING"), &p).is_empty());
        // Paused: one notification, and not again while it stays paused.
        assert_eq!(ids(&observe_events(&mut m, 3, "Workshop", &status("PAUSE"), &p)), vec![event_id("PAUSED")]);
        assert!(observe_events(&mut m, 3, "Workshop", &status("PAUSE"), &p).is_empty());
        // Paused waiting for filament is a runout, not a plain pause.
        let mut m2 = Memory::default();
        observe_events(&mut m2, 3, "Workshop", &status("RUNNING"), &p);
        let runout = PrinterStatus { expected_tray: Some(Default::default()), ..status("PAUSE") };
        assert_eq!(ids(&observe_events(&mut m2, 3, "Workshop", &runout, &p)), vec![event_id("RUNOUT")]);
        // Resumed, then finished: finished once.
        assert!(observe_events(&mut m, 3, "Workshop", &status("RUNNING"), &p).is_empty());
        assert_eq!(ids(&observe_events(&mut m, 3, "Workshop", &status("FINISH"), &p)), vec![event_id("FINISHED")]);
        assert!(observe_events(&mut m, 3, "Workshop", &status("FINISH"), &p).is_empty());
        // A failed print.
        observe_events(&mut m, 3, "Workshop", &status("RUNNING"), &p);
        assert_eq!(ids(&observe_events(&mut m, 3, "Workshop", &status("FAILED"), &p)), vec![event_id("FAILED")]);
    }

    /// A printer that drops off the network in between says nothing about the print: the finish
    /// is still reported when it comes back.
    #[test]
    fn offline_in_between_does_not_hide_a_finish() {
        let p = prefs::Prefs { notify_mode: prefs::MODE_POLL.into(), ..Default::default() };
        let mut m = Memory::default();
        observe_events(&mut m, 3, "Workshop", &status("RUNNING"), &p);
        let offline = PrinterStatus { connected: false, ..status("RUNNING") };
        assert!(observe_events(&mut m, 3, "Workshop", &offline, &p).is_empty());
        assert_eq!(ids(&observe_events(&mut m, 3, "Workshop", &status("FINISH"), &p)), vec![event_id("FINISHED")]);
    }

    /// Notifications off, a switched-off event, and push mode (Bambuddy reports finishes itself).
    #[test]
    fn events_follow_the_settings() {
        let off = prefs::Prefs::default();
        let mut m = Memory::default();
        observe_events(&mut m, 3, "Workshop", &status("RUNNING"), &off);
        assert!(observe_events(&mut m, 3, "Workshop", &status("FINISH"), &off).is_empty());
        let mut no_finish = prefs::Prefs { notify_mode: prefs::MODE_POLL.into(), ..Default::default() };
        no_finish.events.remove("FINISHED");
        let mut m = Memory::default();
        observe_events(&mut m, 3, "Workshop", &status("RUNNING"), &no_finish);
        assert!(observe_events(&mut m, 3, "Workshop", &status("FINISH"), &no_finish).is_empty());
        let push = prefs::Prefs { notify_mode: prefs::MODE_PUSH.into(), ..Default::default() };
        let mut m = Memory::default();
        observe_events(&mut m, 3, "Workshop", &status("RUNNING"), &push);
        assert!(observe_events(&mut m, 3, "Workshop", &status("FINISH"), &push).is_empty());
        observe_events(&mut m, 3, "Workshop", &status("RUNNING"), &push);
        assert_eq!(ids(&observe_events(&mut m, 3, "Workshop", &status("PAUSE"), &push)), vec![event_id("PAUSED")]);
    }
}

#[cfg(test)]
mod push_tests {
    use std::io::{Read, Write};
    use std::time::Duration;

    use super::*;

    #[test]
    fn the_connection_goes_when_push_is_turned_off() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let rx = subscribe(format!("http://{}/topic/json", l.local_addr().unwrap()));
        let (mut c, _) = l.accept().unwrap();
        c.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let mut b = [0u8; 4096];
        assert!(c.read(&mut b).unwrap() > 0);
        c.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\n\r\n{\"event\":\"open\"}\n{\"event\":\"message\",\"message\":\"hello\"}\n").unwrap();
        assert!(matches!(rx.recv_blocking(), Ok(PushEvent::Open)));
        assert!(matches!(rx.recv_blocking(), Ok(PushEvent::Message(m)) if m == "hello"));
        drop(rx);
        // (Closed, not still open after a minute.)
        assert!(matches!(c.read(&mut b), Ok(0) | Err(_)) && c.peek(&mut b).is_ok_and(|n| n == 0));
    }
}
