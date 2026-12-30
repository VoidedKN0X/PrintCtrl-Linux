// SPDX-License-Identifier: GPL-3.0-only
//! Live printer state (PrintersRepository.kt): a full refresh over REST, then Bambuddy's WebSocket for
//! updates as they happen (each message carries the whole status of one printer). If the socket can't
//! be opened, the status is polled every 10 seconds. Runs while anyone holds it: the window on screen
//! ("ui") or the progress notification ("monitor"). The state lives on the GTK main thread; the
//! network work runs on Tokio.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use serde_json::Value;

use crate::api::bambuddy::{Printer, PrinterStatus};
use crate::api::{self, Api, ApiError, J};
use crate::rt;

/// One temperature reading for the small graphs on the printer page.
#[derive(Clone, Debug)]
pub struct TempSample {
    pub at_ms: i64,
    pub nozzle: Option<f64>,
    pub nozzle_target: Option<f64>,
    pub bed: Option<f64>,
    pub bed_target: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct LivePrinter {
    pub printer: Printer,
    pub status: Option<PrinterStatus>,
    pub temps: Vec<TempSample>,
    /// When the running job started, from its archive entry.
    pub started_at_ms: Option<i64>,
}

impl LivePrinter {
    pub fn id(&self) -> i64 {
        self.printer.id
    }
    pub fn name(&self) -> String {
        if self.printer.name.trim().is_empty() { self.status.as_ref().map(|s| s.name.clone()).unwrap_or_default() } else { self.printer.name.clone() }
    }
    pub fn phase(&self) -> crate::api::bambuddy::Phase {
        self.status.as_ref().map(|s| s.phase()).unwrap_or(crate::api::bambuddy::Phase::Unknown)
    }
}

#[derive(Clone, Debug, Default)]
pub struct State {
    /// False until the first answer (or error) for the current server.
    pub loaded: bool,
    pub printers: Vec<LivePrinter>,
    pub error: Option<ApiError>,
    /// True while the live-updates socket is connected; otherwise the list is polled.
    pub live: bool,
}

pub const HISTORY_MS: i64 = 15 * 60 * 1000;
const SAMPLE_EVERY_MS: i64 = 2_000;

enum Msg {
    Full(Result<Vec<(Printer, Option<PrinterStatus>)>, ApiError>),
    Status(i64, PrinterStatus),
    Live(bool),
    /// The job changed (print_start, print_complete) or an unknown printer: refresh.
    Refresh,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    static HOLDERS: RefCell<BTreeSet<&'static str>> = const { RefCell::new(BTreeSet::new()) };
    static TASK: RefCell<Option<(String, rt::TaskGuard, tokio::sync::mpsc::UnboundedSender<()>)>> = const { RefCell::new(None) };
    static WATCHERS: RefCell<Vec<(gtk::glib::WeakRef<gtk::Widget>, std::rc::Weak<dyn Fn()>)>> = const { RefCell::new(Vec::new()) };
    static LISTENERS: RefCell<Vec<Rc<dyn Fn(&State)>>> = const { RefCell::new(Vec::new()) };
    static STARTS: RefCell<HashMap<i64, i64>> = RefCell::new(HashMap::new());
    static GEN: Cell<u64> = const { Cell::new(0) };
}

fn now_ms() -> i64 {
    gtk::glib::real_time() / 1000
}

pub fn state() -> State {
    STATE.with(|s| s.borrow().clone())
}

pub fn printer(id: i64) -> Option<LivePrinter> {
    STATE.with(|s| s.borrow().printers.iter().find(|p| p.id() == id).cloned())
}

/// Calls `f` after every change while `owner` is alive.
pub fn watch(owner: &impl gtk::prelude::IsA<gtk::Widget>, f: impl Fn() + 'static) {
    use gtk::prelude::*;
    let weak = owner.upcast_ref::<gtk::Widget>().downgrade();
    WATCHERS.with(|w| w.borrow_mut().push((weak, crate::ui::release::tie(owner, std::rc::Rc::new(f) as std::rc::Rc<dyn Fn()>))));
}

/// Calls `f` after every change for as long as the app runs (notifications).
pub fn listen(f: impl Fn(&State) + 'static) {
    LISTENERS.with(|l| l.borrow_mut().push(Rc::new(f)));
}

fn changed() {
    let fs: Vec<_> = WATCHERS.with(|w| {
        let mut w = w.borrow_mut();
        w.retain(|(r, f)| r.upgrade().is_some() && f.strong_count() > 0);
        w.iter().filter_map(|(_, f)| f.upgrade()).collect()
    });
    for f in fs {
        f();
    }
    let s = state();
    let ls: Vec<_> = LISTENERS.with(|l| l.borrow().clone());
    for l in ls {
        l(&s);
    }
}

/// Live updates run while anyone holds them.
pub fn acquire(holder: &'static str) {
    HOLDERS.with(|h| h.borrow_mut().insert(holder));
    start();
}

pub fn release(holder: &'static str) {
    let empty = HOLDERS.with(|h| {
        let mut h = h.borrow_mut();
        h.remove(holder);
        h.is_empty()
    });
    if empty {
        TASK.with(|t| t.replace(None));
        STATE.with(|s| s.borrow_mut().live = false);
    }
}

pub fn held_by(holder: &str) -> bool {
    HOLDERS.with(|h| h.borrow().contains(holder))
}

/// Pull to refresh.
pub fn refresh() {
    let running = TASK.with(|t| t.borrow().as_ref().map(|(_, _, tx)| tx.send(())).is_some());
    // Nothing runs while the saved key couldn't be read: "Retry" reads it again.
    if !running && !api::blocked() && HOLDERS.with(|h| !h.borrow().is_empty()) {
        crate::data::guard::ask_again();
        start();
    }
}

/// The server or its settings changed (or the app locked or unlocked): start again.
pub fn restart() {
    TASK.with(|t| t.replace(None));
    STATE.with(|s| s.replace(State::default()));
    STARTS.with(|s| s.borrow_mut().clear());
    if HOLDERS.with(|h| !h.borrow().is_empty()) {
        start();
    }
    changed();
}

fn start() {
    let Some(api) = api::client(crate::data::servers::Kind::Bambuddy) else {
        let none = crate::data::servers::get(crate::data::servers::Kind::Bambuddy).is_none();
        let why = (!none).then(|| api::missing(crate::data::servers::Kind::Bambuddy));
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            // (Said on the page, not waited for. Behind the lock nothing is.)
            s.loaded = none || matches!(why, Some(ApiError::NoKey | ApiError::LoginGone(_)));
            s.live = false;
            s.error = why;
        });
        TASK.with(|t| t.replace(None));
        changed();
        return;
    };
    let key = api.key();
    if TASK.with(|t| t.borrow().as_ref().is_some_and(|(k, _, _)| *k == key)) {
        return;
    }
    let generation = GEN.with(|g| {
        g.set(g.get() + 1);
        g.get()
    });
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    let (mtx, mrx) = async_channel::unbounded::<Msg>();
    let handle = rt::rt().spawn(run(api.clone(), rx, mtx));
    rt::spawn_local(async move {
        while let Ok(m) = mrx.recv().await {
            if GEN.with(|g| g.get()) != generation {
                break;
            }
            apply(&api, m);
        }
    });
    TASK.with(|t| t.replace(Some((key, rt::TaskGuard::from_handle(handle), tx))));
}

fn with_sample(mut lp: LivePrinter, status: Option<&PrinterStatus>) -> LivePrinter {
    let Some(st) = status else { return lp };
    let now = now_ms();
    if lp.temps.last().is_some_and(|l| now - l.at_ms < SAMPLE_EVERY_MS) {
        return lp;
    }
    lp.temps.retain(|t| now - t.at_ms <= HISTORY_MS);
    lp.temps.push(TempSample { at_ms: now, nozzle: st.nozzle(), nozzle_target: st.nozzle_target(), bed: st.bed(), bed_target: st.bed_target() });
    // Without a running job the start time no longer applies.
    if !st.phase().is_active() {
        lp.started_at_ms = None;
    }
    lp
}

fn apply(api: &Api, m: Msg) {
    match m {
        Msg::Full(Ok(list)) => {
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                let old: HashMap<i64, LivePrinter> = s.printers.drain(..).map(|p| (p.id(), p)).collect();
                s.printers = list
                    .into_iter()
                    .map(|(p, st)| {
                        let prev = old.get(&p.id);
                        let status = match st {
                            Some(st) => Some(st.merge(prev.and_then(|x| x.status.as_ref()))),
                            None => prev.and_then(|x| x.status.clone()),
                        };
                        let lp = LivePrinter { printer: p, status: status.clone(), temps: prev.map(|x| x.temps.clone()).unwrap_or_default(), started_at_ms: prev.and_then(|x| x.started_at_ms) };
                        with_sample(lp, status.as_ref())
                    })
                    .collect();
                s.loaded = true;
                s.error = None;
            });
            look_up_starts(api);
        }
        Msg::Full(Err(e)) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.loaded = true;
            s.error = Some(e);
        }),
        Msg::Status(id, st) => {
            let known = STATE.with(|s| {
                let mut s = s.borrow_mut();
                let Some(i) = s.printers.iter().position(|p| p.id() == id) else { return false };
                let mut st = st;
                st.id = id;
                let lp = s.printers[i].clone();
                let merged = st.merge(lp.status.as_ref());
                let mut next = lp;
                next.status = Some(merged.clone());
                s.printers[i] = with_sample(next, Some(&merged));
                true
            });
            if !known {
                refresh();
            }
            look_up_starts(api);
        }
        Msg::Live(on) => STATE.with(|s| s.borrow_mut().live = on),
        Msg::Refresh => {
            refresh();
            return;
        }
    }
    changed();
}

/// When the running job started, from its archive entry (once per archive id).
fn look_up_starts(api: &Api) {
    let wanted: Vec<i64> = STATE.with(|s| s.borrow().printers.iter().filter(|p| p.phase().is_active()).filter_map(|p| p.status.as_ref().and_then(|s| s.current_archive_id)).collect());
    for archive in wanted {
        if let Some(at) = STARTS.with(|s| s.borrow().get(&archive).copied()) {
            if at > 0 {
                STATE.with(|s| {
                    for p in s.borrow_mut().printers.iter_mut() {
                        if p.status.as_ref().and_then(|st| st.current_archive_id) == Some(archive) {
                            p.started_at_ms = Some(at);
                        }
                    }
                });
            }
            continue;
        }
        STARTS.with(|s| s.borrow_mut().insert(archive, 0));
        let api = api.clone();
        rt::spawn_local(async move {
            let r = rt::run(async move { api.archive_started(archive).await }).await;
            if let Ok(Some(at)) = r {
                STARTS.with(|s| s.borrow_mut().insert(archive, at));
                STATE.with(|s| {
                    for p in s.borrow_mut().printers.iter_mut() {
                        if p.status.as_ref().and_then(|st| st.current_archive_id) == Some(archive) && p.phase().is_active() {
                            p.started_at_ms = Some(at);
                        }
                    }
                });
                changed();
            }
        });
    }
}

/// Every active printer with its status, over REST.
pub async fn fetch_all(api: &Api) -> Result<Vec<(Printer, Option<PrinterStatus>)>, ApiError> {
    let printers: Vec<Printer> = api.printers().await?.into_iter().filter(|p| p.is_active).collect();
    let futs = printers.iter().map(|p| {
        let api = api.clone();
        let id = p.id;
        async move { api.status(id).await.ok() }
    });
    let statuses = futures_util::future::join_all(futs).await;
    Ok(printers.into_iter().zip(statuses).collect())
}

async fn run(api: Api, mut refresh: tokio::sync::mpsc::UnboundedReceiver<()>, out: async_channel::Sender<Msg>) {
    let mut fresh_token = false;
    let mut backoff = 2_000u64;
    loop {
        if out.send(Msg::Full(fetch_all(&api).await)).await.is_err() {
            return;
        }
        let socket = match api.socket_token(fresh_token).await {
            Ok(token) => crate::api::ws::connect(&api, api.url("ws", &[("token", token)])).await.ok(),
            Err(_) => None,
        };
        let Some((mut reader, mut writer)) = socket else {
            // No live updates: poll instead.
            tokio::select! {
                _ = refresh.recv() => {}
                _ = tokio::time::sleep(std::time::Duration::from_secs(10)) => {}
            }
            continue;
        };
        let opened = std::time::Instant::now();
        let _ = out.send(Msg::Live(true)).await;
        let (wtx, mut wrx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let reader_task = tokio::spawn(async move {
            loop {
                match reader.next().await {
                    crate::api::ws::Message::Text(t) => {
                        if wtx.send(t).is_err() {
                            return;
                        }
                    }
                    crate::api::ws::Message::Binary(_) => {}
                    crate::api::ws::Message::Close => return,
                }
            }
        });
        let mut ping = tokio::time::interval(std::time::Duration::from_secs(20));
        let mut full = tokio::time::interval(std::time::Duration::from_secs(60));
        ping.tick().await;
        full.tick().await;
        loop {
            tokio::select! {
                m = wrx.recv() => {
                    let Some(text) = m else { break };
                    if let Some(msg) = handle(&text) {
                        if out.send(msg).await.is_err() {
                            reader_task.abort();
                            return;
                        }
                    }
                }
                r = refresh.recv() => {
                    if r.is_none() {
                        reader_task.abort();
                        return;
                    }
                    if out.send(Msg::Full(fetch_all(&api).await)).await.is_err() {
                        reader_task.abort();
                        return;
                    }
                }
                _ = full.tick() => {
                    // A full refresh now and then picks up renamed printers and new covers.
                    if out.send(Msg::Full(fetch_all(&api).await)).await.is_err() {
                        reader_task.abort();
                        return;
                    }
                }
                _ = ping.tick() => {
                    if writer.ping().await.is_err() {
                        break;
                    }
                }
            }
        }
        reader_task.abort();
        writer.close().await;
        let _ = out.send(Msg::Live(false)).await;
        fresh_token = true;
        backoff = if opened.elapsed().as_secs() > 30 { 2_000 } else { (backoff * 2).min(30_000) };
        tokio::time::sleep(std::time::Duration::from_millis(backoff)).await;
    }
}

fn handle(text: &str) -> Option<Msg> {
    let msg: Value = serde_json::from_str(text).ok()?;
    match msg.s("type").as_deref() {
        Some("printer_status") => {
            let id = msg.i("printer_id")?;
            let data = msg.o("data");
            if !data.is_object() {
                return None;
            }
            Some(Msg::Status(id, PrinterStatus::from(data)))
        }
        // The job changed: get the new cover, name and archive entry.
        Some("print_start") | Some("print_complete") => Some(Msg::Refresh),
        _ => None,
    }
}
