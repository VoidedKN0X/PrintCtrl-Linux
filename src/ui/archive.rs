// SPDX-License-Identifier: GPL-3.0-only
//! Archive tab (ArchiveScreen.kt, ArchiveDetailScreen.kt, ArchiveActions.kt, ArchiveResult.kt): every
//! print Bambuddy recorded, searchable and filterable, with statistics; one print's page with reprint,
//! timelapse, favourite, notes and tags, deleting, the result with photos, and where the model came from.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use adw::prelude::*;
use gst::prelude::*;
use gtk::{gio, glib};

use crate::api::bambuddy::{Archive, ArchiveStats, parse_instant};
use crate::api::more::parse_tags;
use crate::api::{self, Api, ApiError};
use crate::data::prefs;
use crate::data::servers::Kind;
use crate::fmt;
use crate::i18n::{f, p, t};
use crate::live;
use crate::rt;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Success,
    Failed,
    Cancelled,
    Printing,
}

impl Outcome {
    pub fn of(status: &str) -> Outcome {
        match status.to_lowercase().as_str() {
            "completed" => Outcome::Success,
            "failed" => Outcome::Failed,
            "printing" => Outcome::Printing,
            _ => Outcome::Cancelled,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Success => t("Successful"),
            Outcome::Failed => t("Failed"),
            Outcome::Cancelled => t("Cancelled"),
            Outcome::Printing => t("Printing"),
        }
    }
    pub fn class(self) -> &'static str {
        match self {
            Outcome::Success => "ok-text",
            Outcome::Failed => "error-text",
            Outcome::Cancelled => "warning-text",
            Outcome::Printing => "accent-text",
        }
    }
}

thread_local! {
    /// Bumped whenever a print is edited or deleted, so the history list reloads.
    static CHANGES: Cell<u64> = const { Cell::new(0) };
}

fn changed() {
    CHANGES.with(|c| c.set(c.get() + 1));
}

fn manage(e: ApiError) -> String {
    crate::ui::util::needs_permission(&anyhow::Error::new(e), t("Manage Archives"))
}

/// The currency to show costs in: the one picked in Settings, else Bambuddy's.
fn currency(server: Option<String>) -> Option<String> {
    let c = prefs::load().currency;
    if c.is_empty() { server } else { Some(c) }
}

fn day(iso: &str) -> String {
    parse_instant(iso).and_then(|ms| glib::DateTime::from_unix_local(ms / 1000).ok()).map(|d| crate::i18n::format_date(&d, "%e %b %Y")).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn archive_row(win: &Window, api: &Api, a: &Archive, printers: &HashMap<i64, String>) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let (o, pic) = crate::ui::images::thumb(56, "package-x-generic-symbolic");
    if let Some(u) = api.archive_thumbnail_url(a) {
        crate::ui::images::load_thumb(api, u, "", &o, &pic);
    }
    b.append(&o);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 3);
    texts.set_hexpand(true);
    texts.set_valign(gtk::Align::Center);
    let title = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    if a.is_favorite {
        title.append(&gtk::Image::builder().icon_name("starred-symbolic").css_classes(["warning-text"]).build());
    }
    title.append(&gtk::Label::builder().label(a.name()).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["job-title"]).build());
    texts.append(&title);
    let o2 = Outcome::of(&a.status);
    // (Large text left the tags beside the state one letter: they get a line of their own.)
    let tag_row = if widgets::large_text() { gtk::Box::new(gtk::Orientation::Vertical, 3) } else { gtk::Box::new(gtk::Orientation::Horizontal, 8) };
    tag_row.append(&widgets::status_tag(o2.label(), o2.class()));
    let tags = parse_tags(a.tags.as_deref());
    if !tags.is_empty() {
        tag_row.append(&gtk::Label::builder().label(tags.join(" · ")).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["caption", "dim-label"]).build());
    }
    texts.append(&tag_row);
    let mut meta = vec![];
    if let Some(d) = a.completed_at.as_deref().or(a.started_at.as_deref()).or(a.created_at.as_deref()) {
        meta.push(day(d));
    }
    if let Some(s) = a.actual_time_seconds.or(a.print_time_seconds) {
        meta.push(fmt::seconds(s));
    }
    if let Some(g) = a.filament_used_grams {
        meta.push(fmt::grams(g));
    }
    if let Some(n) = a.printer_id.and_then(|i| printers.get(&i)) {
        meta.push(n.clone());
    }
    texts.append(&widgets::meta_row(&meta, &[]));
    b.append(&texts);
    let (w, id) = (win.clone(), a.id);
    widgets::card(&b, Some(Box::new(move || open_detail(&w, id))))
}

// ---------------------------------------------------------------- history

struct History {
    win: Window,
    items: RefCell<Vec<Archive>>,
    end: Cell<bool>,
    loading: Cell<bool>,
    generation: Cell<u64>,
    query: RefCell<String>,
    outcome: Cell<Option<Outcome>>,
    printer: Cell<Option<i64>>,
    favorites: Cell<bool>,
    list: gtk::Box,
    more: gtk::Box,
    seen_changes: Cell<u64>,
    /// It should have loaded or drawn while the app was locked: done after the unlock.
    waiting: Cell<bool>,
    /// When it last tried while waiting: a keyring that doesn't answer isn't asked at every live message.
    asked: Cell<Option<std::time::Instant>>,
}

const PAGE: i64 = 40;

impl History {
    fn refresh(self: &Rc<Self>) {
        self.generation.set(self.generation.get() + 1);
        self.items.replace(vec![]);
        self.end.set(false);
        self.loading.set(false);
        widgets::clear_box(&self.list);
        self.list.append(&widgets::loading());
        self.more.set_visible(false); // (One spinner is enough.)
        self.load_more();
    }

    fn load_more(self: &Rc<Self>) {
        if self.loading.get() || self.end.get() {
            return;
        }
        let Some(api) = api::client(Kind::Bambuddy) else {
            return match api::missing(Kind::Bambuddy) {
                api::ApiError::Locked => self.waiting.set(true),
                api::ApiError::NotConnected(_) => {}
                e => self.failed(e),
            };
        };
        self.loading.set(true);
        let (me, generation) = (self.clone(), self.generation.get());
        let offset = self.items.borrow().len() as i64;
        let (q, printer) = (self.query.borrow().clone(), self.printer.get());
        rt::spawn_local(async move {
            let r = rt::run(async move { if q.chars().count() >= 2 { api.search_archives(&q, None, offset, PAGE).await } else { api.archives(offset, PAGE, printer).await } }).await;
            if me.generation.get() != generation {
                return;
            }
            me.loading.set(false);
            match r {
                Ok(page) => {
                    // No total from the server: a short page means the end.
                    me.end.set((page.len() as i64) < PAGE);
                    me.items.borrow_mut().extend(page);
                    me.render();
                }
                Err(e) => me.failed(e),
            }
        });
    }

    /// Nothing came: the message in place of the list, or below what is there already.
    fn failed(self: &Rc<Self>, e: api::ApiError) {
        self.more.set_visible(false);
        if !self.items.borrow().is_empty() {
            return self.win.toast(&e.message());
        }
        widgets::clear_box(&self.list);
        let me = self.clone();
        self.list.append(&widgets::error_view(&anyhow::Error::new(e), move || me.refresh()));
    }

    fn render(self: &Rc<Self>) {
        let Some(api) = api::client(Kind::Bambuddy) else {
            self.waiting.set(true);
            return;
        };
        widgets::clear_box(&self.list);
        let printers: HashMap<i64, String> = live::state().printers.iter().map(|p| (p.id(), p.name())).collect();
        let items = self.items.borrow().clone();
        // Bambuddy only filters by result inside a search, so the filters are applied here.
        let shown: Vec<&Archive> = items
            .iter()
            .filter(|a| self.outcome.get().is_none_or(|o| Outcome::of(&a.status) == o))
            .filter(|a| self.printer.get().is_none_or(|p| a.printer_id == Some(p)))
            .filter(|a| !self.favorites.get() || a.is_favorite)
            .collect();
        if shown.is_empty() && self.end.get() {
            let narrowed = self.query.borrow().chars().count() >= 2 || self.outcome.get().is_some() || self.printer.get().is_some() || self.favorites.get();
            self.list.append(&if narrowed {
                widgets::empty("document-open-recent-symbolic", t("No prints match"), Some(t("Try another search or filter.")))
            } else {
                widgets::empty("document-open-recent-symbolic", t("No prints yet"), Some(t("Prints Bambuddy records show up here.")))
            });
        }
        for a in &shown {
            self.list.append(&archive_row(&self.win, &api, a, &printers));
        }
        // Filters can hide a whole page; keep loading so the list isn't empty while more exists.
        if shown.len() < 8 && !self.end.get() {
            let me = self.clone();
            glib::idle_add_local_once(move || me.load_more());
        }
        self.more.set_visible(!self.end.get());
    }
}

fn history(win: &Window) -> (gtk::Widget, Rc<History>) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let search = gtk::SearchEntry::builder().placeholder_text(t("Search prints")).margin_start(20).margin_end(20).margin_top(4).margin_bottom(4).build();
    widgets::said_as(&search, t("Search prints"));
    crate::ui::hint::fits(&search);
    body.append(&search);
    let chips_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    chips_box.add_css_class("filter-chips");
    chips_box.set_margin_start(20);
    chips_box.set_margin_end(20);
    chips_box.set_margin_bottom(6);
    let chips_scroll = gtk::ScrolledWindow::builder().vscrollbar_policy(gtk::PolicyType::Never).hscrollbar_policy(gtk::PolicyType::External).child(&chips_box).build();
    body.append(&chips_scroll);
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&list);
    let more = gtk::Box::new(gtk::Orientation::Vertical, 0);
    more.append(&widgets::loading());
    body.append(&more);
    let h = Rc::new(History {
        win: win.clone(),
        items: RefCell::new(vec![]),
        end: Cell::new(false),
        loading: Cell::new(false),
        generation: Cell::new(0),
        query: RefCell::new(String::new()),
        outcome: Cell::new(None),
        printer: Cell::new(None),
        favorites: Cell::new(false),
        list,
        more: more.clone(),
        seen_changes: Cell::new(CHANGES.with(|c| c.get())),
        waiting: Cell::new(false),
        asked: Cell::new(None),
    });
    let fav = gtk::ToggleButton::builder().label(t("Favourites")).css_classes(["chip-toggle"]).build();
    {
        let h = h.clone();
        fav.connect_toggled(move |b| {
            h.favorites.set(b.is_active());
            h.render();
        });
    }
    chips_box.append(&fav);
    let outcome_buttons: Rc<RefCell<Vec<(Outcome, gtk::ToggleButton)>>> = Rc::new(RefCell::new(vec![]));
    for o in [Outcome::Success, Outcome::Failed, Outcome::Cancelled] {
        let b = gtk::ToggleButton::builder().label(o.label()).css_classes(["chip-toggle"]).build();
        let (h, ob) = (h.clone(), outcome_buttons.clone());
        b.connect_toggled(move |b| {
            if b.is_active() {
                h.outcome.set(Some(o));
                for (x, other) in ob.borrow().iter() {
                    if *x != o {
                        other.set_active(false);
                    }
                }
            } else if h.outcome.get() == Some(o) {
                h.outcome.set(None);
            }
            h.render();
        });
        outcome_buttons.borrow_mut().push((o, b.clone()));
        chips_box.append(&b);
    }
    let printers: Vec<(i64, String)> = live::state().printers.iter().map(|p| (p.id(), p.name())).collect();
    if printers.len() > 1 {
        let pb: Rc<RefCell<Vec<(i64, gtk::ToggleButton)>>> = Rc::new(RefCell::new(vec![]));
        for (id, name) in printers {
            let b = gtk::ToggleButton::builder().label(&name).css_classes(["chip-toggle"]).build();
            let (h, pb2) = (h.clone(), pb.clone());
            b.connect_toggled(move |b| {
                if b.is_active() {
                    h.printer.set(Some(id));
                    for (x, other) in pb2.borrow().iter() {
                        if *x != id {
                            other.set_active(false);
                        }
                    }
                } else if h.printer.get() == Some(id) {
                    h.printer.set(None);
                }
                h.refresh();
            });
            pb.borrow_mut().push((id, b.clone()));
            chips_box.append(&b);
        }
    }
    {
        let h = h.clone();
        let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        search.connect_search_changed(move |s| {
            if let Some(p) = { let v = pending.borrow_mut().take(); v } {
                p.remove();
            }
            let (h, s, p2) = (h.clone(), s.clone(), pending.clone());
            *pending.borrow_mut() = Some(glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
                p2.borrow_mut().take();
                h.query.replace(s.text().trim().to_string());
                h.refresh();
            }));
        });
    }
    h.refresh();
    {
        // A print edited or deleted on its own page: reload when coming back.
        let h2 = h.clone();
        body.connect_map(move |_| {
            let now = CHANGES.with(|c| c.get());
            if now != h2.seen_changes.replace(now) {
                h2.refresh();
            }
        });
        // (Told after an unlock too.)
        let h2 = h.clone();
        live::watch(&body, move || {
            if !h2.waiting.get() || api::blocked() || h2.asked.get().is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(5)) {
                return;
            }
            h2.asked.set(Some(std::time::Instant::now()));
            if api::ready(Kind::Bambuddy) {
                h2.waiting.set(false);
                h2.refresh();
            }
        });
    }
    (body.upcast(), h)
}

// ---------------------------------------------------------------- statistics

struct Scan {
    weeks: Vec<(i64, i64)>,
    grams: Vec<(String, f64)>,
    complete: bool,
}

const MAX_SCAN: i64 = 2000;

fn monday_start(ms: i64) -> i64 {
    let Ok(d) = glib::DateTime::from_unix_local(ms / 1000) else { return ms };
    let back = d.day_of_week() as i64 - 1;
    glib::DateTime::from_local(d.year(), d.month(), d.day_of_month(), 0, 0, 0.0).map(|x| (x.to_unix() - back * 86_400) * 1000).unwrap_or(ms)
}

/// Goes through the archive (newest first, up to 2000 prints): prints per week for the last eight
/// weeks, and filament per material (measured when Bambuddy has it, else the slicer's estimate for
/// successful prints; a print with more than one material is listed under the combination).
async fn scan(api: &Api) -> Result<Scan, ApiError> {
    let this_week = monday_start(fmt::now_ms());
    let from = this_week - 7 * 7 * 86_400_000;
    let mut counts = [0i64; 8];
    let mut grams: BTreeMap<String, f64> = BTreeMap::new();
    let mut offset = 0;
    let mut complete = false;
    while offset < MAX_SCAN {
        let page = api.archives(offset, 100, None).await?;
        for a in &page {
            if let Some(ms) = a.started_at.as_deref().or(a.created_at.as_deref()).and_then(parse_instant) {
                if ms >= from {
                    let week = ((monday_start(ms) - from) as f64 / (7.0 * 86_400_000.0)).round() as i64;
                    if (0..8).contains(&week) {
                        counts[week as usize] += 1;
                    }
                }
            }
            let g = a.total_filament_actual_grams.filter(|g| *g > 0.0).or(a.filament_used_grams.filter(|_| Outcome::of(&a.status) == Outcome::Success));
            if let Some(g) = g {
                let mut mats: Vec<String> = vec![];
                for m in a.filament_type.as_deref().unwrap_or("").split([',', ';']).map(|x| x.trim()).filter(|x| !x.is_empty()) {
                    if !mats.iter().any(|x| x == m) {
                        mats.push(m.to_string());
                    }
                }
                let key = if mats.is_empty() { "?".to_string() } else { mats.join(" + ") };
                *grams.entry(key).or_insert(0.0) += g;
            }
        }
        if page.len() < 100 {
            complete = true;
            break;
        }
        offset += 100;
    }
    let mut g: Vec<(String, f64)> = grams.into_iter().collect();
    g.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    Ok(Scan { weeks: (0..8).map(|i| (from + i * 7 * 86_400_000, counts[i as usize])).collect(), grams: g, complete })
}

/// Filament plus electricity cost for this month and the five before it, newest first.
async fn cost_by_month(api: &Api) -> Vec<(String, f64)> {
    let Ok(now) = glib::DateTime::now_local() else { return vec![] };
    let mut out = vec![];
    for back in 0..6 {
        let (mut y, mut m) = (now.year(), now.month() - back);
        while m < 1 {
            m += 12;
            y -= 1;
        }
        let Ok(first) = glib::DateTime::from_local(y, m, 1, 0, 0, 0.0) else { continue };
        let Ok(next) = first.add_months(1) else { continue };
        let Ok(last) = next.add_days(-1) else { continue };
        let from = first.format("%Y-%m-%d").map(|s| s.to_string()).unwrap_or_default();
        let to = last.format("%Y-%m-%d").map(|s| s.to_string()).unwrap_or_default();
        let st = api.stats(Some(&from), Some(&to)).await.ok();
        let label = crate::i18n::format_date(&first, "%B %Y");
        out.push((label, st.map(|s| s.total_cost + s.total_energy_cost).unwrap_or(0.0)));
    }
    out
}

fn kg(g: f64) -> String {
    if g >= 1000.0 { format!("{} kg", fmt::decimal(&format!("{:.1}", g / 1000.0))) } else { format!("{} g", g.round() as i64) }
}

fn bar_row(label: &str, value: &str, fraction: f64) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.set_margin_start(16);
    b.set_margin_end(16);
    b.set_margin_top(6);
    b.set_margin_bottom(6);
    let h = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    h.append(&gtk::Label::builder().label(label).xalign(0.0).hexpand(true).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(3).ellipsize(gtk::pango::EllipsizeMode::End).build());
    h.append(&gtk::Label::builder().label(value).css_classes(["data"]).build());
    b.append(&h);
    b.append(&widgets::progress(fraction, "accent"));
    b
}

fn tiles(s: &ArchiveStats, cur: Option<&str>) -> gtk::Grid {
    let finished = s.successful_prints + s.failed_prints + s.cancelled_prints;
    let rate = if finished > 0 { format!("{}%", (s.successful_prints as f64 * 100.0 / finished as f64).round() as i64) } else { "–".into() };
    let mut list: Vec<(&str, String)> = vec![
        (t("Prints"), s.total_prints.to_string()),
        (t("Success rate"), rate),
        (t("Print hours"), (s.total_print_time_hours.round() as i64).to_string()),
        (t("Filament used"), kg(s.total_filament_grams)),
    ];
    if s.total_cost > 0.0 || s.total_energy_cost > 0.0 {
        list.push((t("Filament cost"), fmt::money(s.total_cost, cur)));
    }
    if s.total_energy_cost > 0.0 {
        list.push((t("Electricity cost"), fmt::money(s.total_energy_cost, cur)));
    }
    let g = gtk::Grid::builder().column_spacing(10).row_spacing(10).column_homogeneous(true).margin_start(12).margin_end(12).margin_top(8).build();
    // Large text: below each other, or the long words make the page wider than the screen.
    let columns = if widgets::large_text() { 1 } else { 2 };
    for (i, (label, value)) in list.into_iter().enumerate() {
        let c = gtk::Box::new(gtk::Orientation::Vertical, 6);
        c.add_css_class("stat-card");
        c.append(&gtk::Label::builder().label(label.to_uppercase()).xalign(0.0).wrap(true).css_classes(["stat-label"]).build());
        c.append(&gtk::Label::builder().label(value).xalign(0.0).css_classes(["stat-value"]).build());
        g.attach(&c, i as i32 % columns, i as i32 / columns, 1, 1);
    }
    g
}

fn week_bars(weeks: &[(i64, i64)]) -> gtk::Widget {
    let max = weeks.iter().map(|w| w.1).max().unwrap_or(1).max(1);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, if widgets::large_text() { 2 } else { 4 });
    row.set_homogeneous(true);
    row.add_css_class("ctrl-card");
    row.add_css_class("card-margin");
    // Eight of them stand side by side: their texts grow to 1.1 times at most ("Sept." in a window 360 px wide).
    let small = gtk::pango::AttrList::new();
    small.insert(gtk::pango::AttrFloat::new_scale((1.1 / widgets::text_scale()).min(1.0)));
    for (start, count) in weeks {
        let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
        col.set_valign(gtk::Align::End);
        col.append(&gtk::Label::builder().label(count.to_string()).attributes(&small).css_classes(["caption", "mono"]).build());
        let bar = gtk::Box::builder().css_classes(["week-bar"]).height_request((80 * count / max).max(2) as i32).build();
        col.append(&bar);
        let label = glib::DateTime::from_unix_local(start / 1000).ok().map(|d| crate::i18n::format_date(&d, "%e\n%b")).map(|s| s.trim().to_string()).unwrap_or_default();
        col.append(&gtk::Label::builder().label(label).attributes(&small).justify(gtk::Justification::Center).css_classes(["caption", "dim-label"]).build());
        row.append(&col);
    }
    row.set_size_request(-1, 140);
    row.upcast()
}

fn stats(win: &Window) -> gtk::Widget {
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    holder.append(&widgets::loading());
    let (h2, w) = (holder.clone(), win.clone());
    let load = Rc::new(move || {
        let (holder, _w) = (h2.clone(), w.clone());
        widgets::clear_box(&holder);
        holder.append(&widgets::loading());
        rt::spawn_local(async move {
            let r = rt::run(async move {
                let api = api::bambuddy()?;
                let st = api.stats(None, None).await?;
                let sc = scan(&api).await?;
                let cur = api.currency().await;
                let months = cost_by_month(&api).await;
                Ok::<_, ApiError>((st, sc, cur, months))
            })
            .await;
            widgets::clear_box(&holder);
            match r {
                Err(e) => holder.append(&widgets::empty("dialog-warning-symbolic", t("Couldn't load this"), Some(&e.message()))),
                Ok((st, sc, cur, months)) => {
                    let cur = currency(cur);
                    holder.append(&tiles(&st, cur.as_deref()));
                    if months.iter().any(|m| m.1 > 0.0) {
                        let g = Group::new(Some(t("Cost per month"))).with_footer(t("Filament and electricity, as Bambuddy works them out from your spool or filament prices and smart plug readings. Set prices and the currency in Bambuddy's settings."));
                        let max = months.iter().map(|m| m.1).fold(0.01, f64::max);
                        for (label, cost) in &months {
                            g.add(&bar_row(label, &fmt::money(*cost, cur.as_deref()), cost / max));
                        }
                        holder.append(&g.root);
                    }
                    let g = Group::new(Some(t("Prints per week")));
                    g.root.insert_child_after(&week_bars(&sc.weeks), g.root.first_child().as_ref());
                    g.list.set_visible(false);
                    holder.append(&g.root);
                    if !sc.grams.is_empty() {
                        let foot = if sc.complete { t("Measured by Bambuddy where it could, otherwise the slicer's estimate for successful prints. Prints with more than one material are listed under the combination.").to_string() } else { f("From your latest {a0} prints. Measured by Bambuddy where it could, otherwise the slicer's estimate for successful prints. Prints with more than one material are listed under the combination.", &[("a0", &MAX_SCAN)]) };
                        let g = Group::new(Some(t("Filament used by material"))).with_footer(&foot);
                        let max = sc.grams.iter().map(|m| m.1).fold(1.0, f64::max);
                        for (m, gr) in &sc.grams {
                            g.add(&bar_row(m, &if *gr >= 1000.0 { format!("{} kg", fmt::decimal(&format!("{:.2}", gr / 1000.0))) } else { format!("{} g", gr.round() as i64) }, gr / max));
                        }
                        holder.append(&g.root);
                    }
                    if !st.prints_by_filament_type.is_empty() {
                        let g = Group::new(Some(t("Prints by material"))).with_footer(t("Counted per print; a print with two materials counts for both."));
                        let max = st.prints_by_filament_type.iter().map(|m| m.1).max().unwrap_or(1).max(1);
                        for (m, c) in &st.prints_by_filament_type {
                            g.add(&bar_row(m, &c.to_string(), *c as f64 / max as f64));
                        }
                        holder.append(&g.root);
                    }
                }
            }
        });
    });
    load();
    holder.upcast()
}

pub fn tab(win: &Window, header: &adw::HeaderBar) -> gtk::Widget {
    let w = win.clone();
    header.pack_end(&widgets::icon_button("mail-inbox-symbolic", t("Review queue"), move |_| crate::ui::queue::open_review(&w)));
    let body = widgets::column();
    body.set_margin_bottom(widgets::BOTTOM_CLEARANCE);
    let label = widgets::label("Bambuddy");
    label.set_margin_start(20);
    body.append(&label);
    body.append(&widgets::tab_title(t("Archive")));
    let stack = gtk::Stack::new();
    let built_stats = Rc::new(Cell::new(false));
    let (hist, h) = history(win);
    stack.add_named(&hist, Some("history"));
    let seg = widgets::chips(vec![("history", t("History").to_string()), ("stats", t("Statistics").to_string())], Some("history"), {
        let (stack, w, built) = (stack.clone(), win.clone(), built_stats.clone());
        move |k: &str| {
            if k == "stats" && !built.replace(true) {
                stack.add_named(&stats(&w), Some("stats"));
            }
            stack.set_visible_child_name(k);
        }
    });
    body.append(&seg);
    body.append(&stack);
    let sc = widgets::scroll(&body);
    // Loads more when scrolled to the end.
    let st = stack.clone();
    sc.connect_edge_reached(move |_, pos| {
        if pos == gtk::PositionType::Bottom && st.visible_child_name().as_deref() == Some("history") {
            h.load_more();
        }
    });
    sc.upcast()
}

pub fn open_stats(win: &Window) {
    let (page, _) = widgets::page(t("Statistics"), &widgets::scroll(&stats(win)));
    win.push(&page);
}

// ---------------------------------------------------------------- one print

fn edit_dialog(win: &Window, a: &Archive, on_saved: Rc<dyn Fn()>) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_start(18);
    body.set_margin_end(18);
    body.set_margin_bottom(18);
    body.append(&widgets::label(t("Notes")));
    let notes = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).css_classes(["notes-view"]).height_request(90).build();
    notes.buffer().set_text(a.notes.as_deref().unwrap_or(""));
    let frame = gtk::Box::builder().css_classes(["notes-frame"]).build();
    frame.append(&notes);
    notes.set_hexpand(true);
    body.append(&frame);
    widgets::follows_width(&notes);
    widgets::follows_cursor(&notes);
    body.append(&widgets::label(t("Tags")));
    let tags: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(parse_tags(a.tags.as_deref())));
    let tag_box = widgets::flow();
    body.append(&tag_box);
    let add_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let entry = gtk::Entry::builder().placeholder_text(t("Add a tag")).hexpand(true).build();
    crate::ui::hint::fits(&entry);
    add_row.append(&entry);
    let add_btn = widgets::flat_icon("list-add-symbolic", t("Add a tag"), || {});
    add_row.append(&add_btn);
    body.append(&add_row);
    let sugg_label = widgets::label(t("Used before"));
    let sugg_box = widgets::flow();
    body.append(&sugg_label);
    body.append(&sugg_box);
    let known: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(vec![]));
    let me: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let render: Rc<dyn Fn()> = {
        let (tags, tag_box, sugg_box, sugg_label, known, me) = (tags.clone(), tag_box.clone(), sugg_box.clone(), sugg_label.clone(), known.clone(), me.clone());
        Rc::new(move || {
            while let Some(c) = tag_box.first_child() {
                tag_box.remove(&c);
            }
            for tg in tags.borrow().iter() {
                let chip = gtk::Box::new(gtk::Orientation::Horizontal, 4);
                chip.add_css_class("tag-chip");
                chip.append(&gtk::Label::new(Some(tg)));
                let (tags2, me2, tg2) = (tags.clone(), me.clone(), tg.clone());
                let x = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text(f("Remove tag {a0}", &[("a0", tg)])).css_classes(["flat", "circular"]).build();
                x.connect_clicked(move |_| {
                    tags2.borrow_mut().retain(|x| *x != tg2);
                    if let Some(r) = { let v = me2.borrow().clone(); v } {
                        r();
                    }
                });
                chip.append(&x);
                tag_box.insert(&chip, -1);
            }
            while let Some(c) = sugg_box.first_child() {
                sugg_box.remove(&c);
            }
            let sug: Vec<String> = known.borrow().iter().filter(|k| !tags.borrow().iter().any(|tg| tg.eq_ignore_ascii_case(k))).take(12).cloned().collect();
            sugg_label.set_visible(!sug.is_empty());
            for s in sug {
                let b = gtk::Button::builder().label(&s).css_classes(["pill"]).build();
                let (tags2, me2) = (tags.clone(), me.clone());
                b.connect_clicked(move |_| {
                    tags2.borrow_mut().push(s.clone());
                    if let Some(r) = { let v = me2.borrow().clone(); v } {
                        r();
                    }
                });
                sugg_box.insert(&b, -1);
            }
        })
    };
    me.replace(Some(render.clone()));
    // It holds itself: let go once the screen is closed (release.rs).
    {
        let c = me.clone();
        crate::ui::release::on_close(&body, move || {
            c.take();
        });
    }
    // Bambuddy keeps tags in one comma-separated string, so a comma can't be part of a tag.
    let add: Rc<dyn Fn()> = {
        let (entry, tags, render) = (entry.clone(), tags.clone(), render.clone());
        Rc::new(move || {
            for tg in entry.text().split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()) {
                if !tags.borrow().iter().any(|x| x.eq_ignore_ascii_case(&tg)) {
                    tags.borrow_mut().push(tg);
                }
            }
            entry.set_text("");
            render();
        })
    };
    {
        let a2 = add.clone();
        add_btn.connect_clicked(move |_| a2());
        let a3 = add.clone();
        entry.connect_activate(move |_| a3());
    }
    render();
    {
        let (known, render) = (known.clone(), render.clone());
        rt::spawn_local(async move {
            if let Ok(list) = rt::run(async move { api::bambuddy()?.archive_tags().await }).await {
                known.replace(list.into_iter().map(|x| x.0).collect());
                render();
            }
        });
    }
    let save = widgets::cta(t("Save"), None, |_| {});
    body.append(&save);
    let d = widgets::sheet(t("Notes and tags"), &body);
    let (d2, w, id) = (d.clone(), win.clone(), a.id);
    save.connect_clicked(move |b| {
        add();
        let text = notes.buffer().text(&notes.buffer().start_iter(), &notes.buffer().end_iter(), false).to_string();
        let tg = tags.borrow().clone();
        b.set_sensitive(false);
        let (d3, w2, on_saved, b) = (d2.clone(), w.clone(), on_saved.clone(), b.clone());
        rt::spawn_local(async move {
            match rt::run(async move { api::bambuddy()?.update_archive(id, &text, &tg).await }).await {
                Ok(_) => {
                    d3.close();
                    on_saved();
                }
                Err(e) => {
                    b.set_sensitive(true);
                    w2.toast(&manage(e));
                }
            }
        });
    });
    d.present(Some(win.widget()));
}

/// Asks before deleting a print, saying what goes with it. A print printing from the queue can't be
/// deleted, so the question says so instead.
fn delete_dialog(win: &Window, a: &Archive, related: i64, printing: i64) {
    let d = adw::AlertDialog::new(Some(t("Delete this print?")), None);
    let b = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let purge = gtk::CheckButton::builder().build();
    if printing > 0 {
        b.append(&widgets::text(t("This print is printing from the queue right now. Stop it before deleting it."), &["error-text"]));
        d.add_response("cancel", t("Close"));
    } else {
        b.append(&widgets::text(&f("{a0} is removed from the history, with its file, pictures and timelapse. This can't be undone.", &[("a0", &a.name())]), &[]));
        if related > 0 {
            b.append(&widgets::text(&p("{a0} queue entry for this print is removed too.", "{a0} queue entries for this print are removed too.", related, &[("a0", &related)]), &[]));
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.append(&purge);
        let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
        texts.append(&gtk::Label::builder().label(t("Also remove it from the statistics")).xalign(0.0).wrap(true).build());
        texts.append(&widgets::text(t("Otherwise its filament, time and cost keep counting in the totals."), &["dim-label", "caption"]));
        row.append(&texts);
        b.append(&row);
        d.add_responses(&[("cancel", t("Cancel")), ("delete", t("Delete"))]);
        d.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    }
    d.set_extra_child(Some(&b));
    d.set_close_response("cancel");
    let (w, id) = (win.clone(), a.id);
    d.connect_response(None, move |_, r| {
        if r != "delete" {
            return;
        }
        let purge_stats = purge.is_active();
        let w2 = w.clone();
        rt::spawn_local(async move {
            match rt::run(async move { api::bambuddy()?.delete_archive(id, purge_stats).await }).await {
                Ok(()) => {
                    changed();
                    w2.toast(t("Print deleted"));
                    w2.pop();
                }
                Err(e) => w2.toast(&manage(e)),
            }
        });
    });
    d.present(Some(win.widget()));
}

fn round_action(icon: &str, label: &str, active: bool, danger: bool, on: impl Fn() + 'static) -> gtk::Button {
    let b = gtk::Button::builder().css_classes(["control-button"]).build();
    if active {
        b.add_css_class("suggested-action");
    }
    if danger {
        b.add_css_class("danger");
    }
    let c = gtk::Box::new(gtk::Orientation::Vertical, 4);
    c.set_valign(gtk::Align::Center);
    c.append(&gtk::Image::from_icon_name(icon));
    c.append(&gtk::Label::builder().label(label).css_classes(["caption"]).build());
    b.set_child(Some(&c));
    b.connect_clicked(move |_| on());
    b
}

/// "How did it turn out?": good or failed (with what went wrong and notes), and photos of the result.
fn result_group(win: &Window, api: &Api, a: &Archive, reload: Rc<dyn Fn()>) -> gtk::Widget {
    let g = Group::new(Some(t("How did it turn out?"))).with_footer(t("Saved in Bambuddy with the print. Photos are made smaller and sent as JPEG, without the place or time they were taken."));
    let col = gtk::Box::new(gtk::Orientation::Vertical, 10);
    col.add_css_class("ctrl-card");
    col.add_css_class("card-margin");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let id = a.id;
    let verdict = move |w: &Window, reload: Rc<dyn Fn()>, value: Option<&'static str>, reason: Option<String>, notes: Option<String>| {
        let (w, reload) = (w.clone(), reload.clone());
        rt::spawn_local(async move {
            match rt::run(async move { api::bambuddy()?.set_verdict(id, value, reason.as_deref(), notes.as_deref()).await }).await {
                Ok(saved) => {
                    // An older Bambuddy ignores the field and answers without it.
                    if saved.user_verdict.as_deref() != value {
                        w.toast(t("Your Bambuddy didn't keep the result. This needs a newer Bambuddy version."));
                    }
                    changed();
                    reload();
                }
                Err(e) => w.toast(&manage(e)),
            }
        });
    };
    let good = gtk::Button::builder().label(t("Good")).css_classes(["pill", "verdict"]).build();
    let bad = gtk::Button::builder().label(t("Failed")).css_classes(["pill", "verdict"]).build();
    // Long words (German at large text) shorten instead of widening the card past the screen.
    for b in [&good, &bad] {
        if let Some(l) = b.child().and_downcast::<gtk::Label>() {
            l.set_ellipsize(gtk::pango::EllipsizeMode::End);
        }
    }
    let current = a.user_verdict.clone();
    if current.as_deref() == Some("good") {
        good.add_css_class("selected-good");
    }
    if current.as_deref() == Some("reject") {
        bad.add_css_class("selected-bad");
    }
    {
        let (w, r, cur) = (win.clone(), reload.clone(), current.clone());
        good.connect_clicked(move |_| verdict(&w, r.clone(), if cur.as_deref() == Some("good") { None } else { Some("good") }, None, None));
    }
    {
        let (w, r, cur, a2) = (win.clone(), reload.clone(), current.clone(), a.clone());
        bad.connect_clicked(move |_| {
            if cur.as_deref() == Some("reject") {
                verdict(&w, r.clone(), None, None, None);
                return;
            }
            // What went wrong and notes: both optional, saved with the "failed" mark.
            let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
            body.set_margin_start(18);
            body.set_margin_end(18);
            body.set_margin_bottom(18);
            let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
            let reason = adw::EntryRow::builder().title(t("What went wrong (optional)")).text(a2.failure_reason.clone().unwrap_or_default()).build();
            crate::ui::hint::fits(&reason);
            list.append(&reason);
            body.append(&list);
            body.append(&widgets::label(t("Notes")));
            let notes = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).css_classes(["notes-view"]).height_request(90).hexpand(true).build();
            notes.buffer().set_text(a2.notes.as_deref().unwrap_or(""));
            let frame = gtk::Box::builder().css_classes(["notes-frame"]).build();
            frame.append(&notes);
            body.append(&frame);
            widgets::follows_width(&notes);
            widgets::follows_cursor(&notes);
            let confirm = widgets::cta(t("Mark as failed"), None, |_| {});
            body.append(&confirm);
            let d = widgets::sheet(t("Mark as failed"), &body);
            let (d2, w2, r2) = (d.clone(), w.clone(), r.clone());
            confirm.connect_clicked(move |_| {
                d2.close();
                let n = notes.buffer().text(&notes.buffer().start_iter(), &notes.buffer().end_iter(), false).to_string();
                verdict(&w2, r2.clone(), Some("reject"), Some(reason.text().to_string()), Some(n));
            });
            d.present(Some(w.widget()));
        });
    }
    if widgets::large_text() {
        row.set_orientation(gtk::Orientation::Vertical);
    }
    row.append(&good);
    row.append(&bad);
    col.append(&row);
    col.append(&widgets::text(
        match current.as_deref() {
            Some("good") => t("Marked as a good print. Tap Good again to clear it."),
            Some("reject") => t("Marked as a failed print. Tap Failed again to clear it."),
            _ => t("Not marked yet."),
        },
        &["dim-label", "caption"],
    ));
    let photos_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    for name in a.photos.clone().unwrap_or_default() {
        let (o, pic) = crate::ui::images::thumb(72, "image-x-generic-symbolic");
        crate::ui::images::load_thumb(api, api.archive_photo_url(id, &name), "", &o, &pic);
        let b = gtk::Button::builder().child(&o).css_classes(["tray-button"]).tooltip_text(t("Show the photo larger")).build();
        let (w, api2, r) = (win.clone(), api.clone(), reload.clone());
        b.connect_clicked(move |_| view_photo(&w, &api2, id, &name, r.clone()));
        photos_row.append(&b);
    }
    let add = gtk::Button::builder().label(t("Add photo")).css_classes(["flat"]).valign(gtk::Align::Center).build();
    {
        let (w, r) = (win.clone(), reload.clone());
        add.connect_clicked(move |_| add_photo(&w, id, r.clone()));
    }
    photos_row.append(&add);
    col.append(&gtk::ScrolledWindow::builder().vscrollbar_policy(gtk::PolicyType::Never).child(&photos_row).build());
    g.root.insert_child_after(&col, g.root.first_child().as_ref());
    g.list.set_visible(false);
    g.root.upcast()
}

fn upload_photo(win: &Window, id: i64, jpeg: Vec<u8>, reload: Rc<dyn Fn()>) {
    let w = win.clone();
    rt::spawn_local(async move {
        let name = format!("upload-{}.jpg", fmt::now_ms());
        match rt::run(async move { api::bambuddy()?.upload_archive_photo(id, &name, jpeg, "image/jpeg").await }).await {
            Ok(_) => {
                changed();
                reload();
            }
            Err(e) => w.toast(&manage(e)),
        }
    });
}

fn add_photo(win: &Window, id: i64, reload: Rc<dyn Fn()>) {
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.set_margin_start(12);
    body.set_margin_end(12);
    body.set_margin_bottom(18);
    body.append(&list);
    let d = widgets::sheet(t("Add photo"), &body);
    {
        let (d2, w, r) = (d.clone(), win.clone(), reload.clone());
        list.append(&widgets::button_row(t("Take a photo"), None, Some("camera-photo-symbolic"), move || {
            d2.close();
            let (w2, r2) = (w.clone(), r.clone());
            crate::ui::qr::capture(&w, t("Take a photo"), move |jpeg| {
                match crate::ui::qr::prepare_jpeg(&jpeg, 2560) {
                    Some(j) => upload_photo(&w2, id, j, r2.clone()),
                    None => w2.toast(t("Couldn't read the file.")),
                }
            });
        }));
    }
    {
        let (d2, w, r) = (d.clone(), win.clone(), reload.clone());
        list.append(&widgets::button_row(t("Pick a picture"), None, Some("image-x-generic-symbolic"), move || {
            d2.close();
            let dialog = gtk::FileDialog::builder().modal(true).build();
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            let fl = gtk::FileFilter::new();
            fl.add_mime_type("image/*");
            filters.append(&fl);
            dialog.set_filters(Some(&filters));
            crate::ui::lock::expect_return();
            let (w2, r2) = (w.clone(), r.clone());
            dialog.open(Some(w.widget()), gio::Cancellable::NONE, move |res| {
                let Ok(file) = res else { return };
                let jpeg = file.path().and_then(|p| std::fs::read(p).ok()).and_then(|b| crate::ui::qr::prepare_jpeg(&b, 2560));
                match jpeg {
                    Some(j) => upload_photo(&w2, id, j, r2.clone()),
                    None if file.path().is_some_and(|p| crate::picsize::file_jpeg_xl(&p)) => w2.toast(t("JPEG XL pictures can't be shown")),
                    None => w2.toast(t("Couldn't read the file.")),
                }
            });
        }));
    }
    d.present(Some(win.widget()));
}

fn view_photo(win: &Window, api: &Api, id: i64, name: &str, reload: Rc<dyn Fn()>) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_start(12);
    body.set_margin_end(12);
    body.set_margin_bottom(18);
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).css_classes(["photo"]).build();
    pic.set_size_request(-1, 360);
    crate::ui::images::load(api, api.archive_photo_url(id, name), "", &pic, None);
    pic.set_visible(true);
    body.append(&pic);
    let del = widgets::pill(t("Delete photo"), Some("user-trash-symbolic"), "destructive-action", |_| {});
    del.set_halign(gtk::Align::Center);
    body.append(&del);
    let d = widgets::sheet(t("Photo"), &body);
    let (d2, w, n) = (d.clone(), win.clone(), name.to_string());
    del.connect_clicked(move |_| {
        d2.close();
        let (w2, n2, r) = (w.clone(), n.clone(), reload.clone());
        widgets::confirm(&w, t("Delete this photo?"), Some(t("The photo is removed from Bambuddy for good.")), t("Delete photo"), true, move || {
            let (w3, n3, r2) = (w2.clone(), n2.clone(), r.clone());
            rt::spawn_local(async move {
                match rt::run(async move { api::bambuddy()?.delete_archive_photo(id, &n3).await }).await {
                    Ok(()) => r2(),
                    Err(e) => w3.toast(&crate::ui::util::needs_permission(&anyhow::Error::new(e), t("Delete Archives"))),
                }
            });
        });
    });
    d.present(Some(win.widget()));
}

/// Where the model came from: its MakerWorld page and designer, and a link of your own.
fn source_group(win: &Window, a: &Archive, reload: Rc<dyn Fn()>) -> gtk::Widget {
    let g = Group::new(Some(t("Model source")));
    if let Some(u) = a.makerworld_url.clone().filter(|u| !u.trim().is_empty()) {
        let w = win.clone();
        g.add(&widgets::nav_row(t("MakerWorld page"), Some(&u.clone()), Some("web-browser-symbolic"), move || crate::ui::library::open_web_link(&w, &u)));
    }
    if let Some(d) = a.designer.clone().filter(|d| !d.trim().is_empty()) {
        g.add(&widgets::row(t("Designer"), Some(&d), Some("avatar-default-symbolic")));
    }
    let own = a.external_url.clone().filter(|u| !u.trim().is_empty());
    let r = widgets::row(t("Your link"), Some(own.as_deref().unwrap_or(t("No link set"))), Some("folder-publicshare-symbolic"));
    let id = a.id;
    let edit: Rc<dyn Fn()> = {
        let (w, cur, reload) = (win.clone(), own.clone().unwrap_or_default(), reload.clone());
        Rc::new(move || {
            let save: Rc<dyn Fn(String) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), ApiError>> + Send>>> = Rc::new(move |link: String| Box::pin(async move { api::bambuddy()?.set_archive_link(id, &link).await.map(|_| ()) }));
            let r = reload.clone();
            crate::ui::library::link_dialog(&w, &cur, t("Manage Archives"), save, Rc::new(move || {
                changed();
                r();
            }));
        })
    };
    let e2 = edit.clone();
    let b = gtk::Button::builder().label(if own.is_none() { t("Set") } else { t("Change") }).css_classes(["flat"]).valign(gtk::Align::Center).build();
    b.connect_clicked(move |_| e2());
    r.add_suffix(&b);
    r.set_activatable(true);
    let w = win.clone();
    r.connect_activated(move |_| match &own {
        Some(o) => crate::ui::library::open_web_link(&w, o),
        None => edit(),
    });
    g.add(&r);
    g.root.upcast()
}

pub fn open_detail(win: &Window, id: i64) {
    let body = widgets::column();
    let (page, _) = widgets::page(t("Archive"), &widgets::scroll(&body));
    let me: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let load: Rc<dyn Fn()> = {
        let (w, body, page, me) = (win.clone(), body.clone(), page.clone(), me.clone());
        Rc::new(move || {
            let (w, body, page, me) = (w.clone(), body.clone(), page.clone(), me.clone());
            if body.first_child().is_none() {
                body.append(&widgets::loading());
            }
            rt::spawn_local(async move {
                let r = rt::run(async move {
                    let api = api::bambuddy()?;
                    let a = api.archive(id).await?;
                    let cur = api.currency().await;
                    Ok::<_, ApiError>((api, a, cur))
                })
                .await;
                let reload: Rc<dyn Fn()> = Rc::new({
                    let me = me.clone();
                    move || {
                        if let Some(l) = { let v = me.borrow().clone(); v } {
                            l();
                        }
                    }
                });
                widgets::clear_box(&body);
                let (api, a, cur) = match r {
                    Ok(x) => x,
                    Err(e) => {
                        let r2 = reload.clone();
                        body.append(&widgets::error_view(&anyhow::Error::new(e), move || r2()));
                        return;
                    }
                };
                page.set_title(&a.name());
                let cur = currency(cur);
                let o = Outcome::of(&a.status);
                let head = gtk::Box::new(gtk::Orientation::Horizontal, 14);
                head.set_margin_start(18);
                head.set_margin_end(18);
                head.set_margin_top(8);
                let (th, pic) = crate::ui::images::thumb(96, "package-x-generic-symbolic");
                if let Some(u) = api.archive_thumbnail_url(&a) {
                    crate::ui::images::load_thumb(&api, u, "", &th, &pic);
                }
                head.append(&th);
                let texts = gtk::Box::new(gtk::Orientation::Vertical, 4);
                texts.set_valign(gtk::Align::Center);
                texts.set_hexpand(true);
                texts.append(&gtk::Label::builder().label(a.name()).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(3).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["title-3"]).build());
                texts.append(&gtk::Label::builder().label(o.label()).xalign(0.0).css_classes(["heading", o.class()]).build());
                if let Some(fr) = a.failure_reason.clone().filter(|x| !x.trim().is_empty()) {
                    texts.append(&widgets::text(&fr, &["dim-label", "caption"]));
                }
                head.append(&texts);
                body.append(&head);
                // The actions don't fit a narrow phone side by side, so the row scrolls.
                let actions = gtk::Box::new(gtk::Orientation::Horizontal, 4);
                actions.set_margin_start(12);
                actions.set_margin_end(12);
                actions.set_margin_top(8);
                actions.set_margin_bottom(8);
                {
                    let w2 = w.clone();
                    actions.append(&round_action("view-refresh-symbolic", t("Print again"), false, false, move || crate::ui::send::open(&w2, id, true)));
                }
                if a.timelapse_path.is_some() {
                    let w2 = w.clone();
                    actions.append(&round_action("video-x-generic-symbolic", t("Timelapse"), false, false, move || open_timelapse(&w2, id)));
                }
                {
                    let (w2, r2) = (w.clone(), reload.clone());
                    actions.append(&round_action(if a.is_favorite { "starred-symbolic" } else { "non-starred-symbolic" }, if a.is_favorite { t("Unfavourite") } else { t("Favourite") }, a.is_favorite, false, move || {
                        let (w3, r3) = (w2.clone(), r2.clone());
                        rt::spawn_local(async move {
                            match rt::run(async move { api::bambuddy()?.toggle_favorite(id).await }).await {
                                Ok(_) => {
                                    changed();
                                    r3();
                                }
                                Err(e) => w3.toast(&manage(e)),
                            }
                        });
                    }));
                }
                {
                    let (w2, a2, r2) = (w.clone(), a.clone(), reload.clone());
                    actions.append(&round_action("document-edit-symbolic", t("Edit"), false, false, move || {
                        let r3 = r2.clone();
                        edit_dialog(&w2, &a2, Rc::new(move || {
                            changed();
                            r3();
                        }));
                    }));
                }
                {
                    let (w2, a2) = (w.clone(), a.clone());
                    actions.append(&round_action("user-trash-symbolic", t("Delete"), false, true, move || {
                        // Ask Bambuddy first what goes with it, so the question can say so.
                        let (w3, a3) = (w2.clone(), a2.clone());
                        rt::spawn_local(async move {
                            match rt::run(async move { api::bambuddy()?.archive_delete_impact(id).await }).await {
                                Ok((related, printing)) => delete_dialog(&w3, &a3, related, printing),
                                Err(e) => w3.toast(&e.message()),
                            }
                        });
                    }));
                }
                body.append(&gtk::ScrolledWindow::builder().vscrollbar_policy(gtk::PolicyType::Never).child(&actions).build());
                // A print that is still running has no result yet.
                if o != Outcome::Printing {
                    body.append(&result_group(&w, &api, &a, reload.clone()));
                }
                let g = Group::new(Some(t("Details")));
                if let Some(n) = a.printer_id.and_then(|pid| live::printer(pid)).map(|p| p.name()) {
                    g.add(&widgets::value_row(t("Printer"), &n));
                }
                if let Some(s) = &a.started_at {
                    g.add(&widgets::value_row(t("Started"), &day(s)));
                }
                if let Some(s) = a.actual_time_seconds {
                    g.add(&widgets::value_row(t("Took"), &fmt::seconds(s)));
                }
                if let Some(s) = a.print_time_seconds {
                    g.add(&widgets::value_row(t("Estimated"), &fmt::seconds(s)));
                }
                if let Some(gr) = a.filament_used_grams {
                    let mut v = vec![fmt::grams(gr)];
                    if let Some(ft) = &a.filament_type {
                        v.push(ft.clone());
                    }
                    g.add(&widgets::value_row(t("Filament"), &v.join("  ·  ")));
                }
                let mut costs = vec![];
                if let Some(c) = a.cost.filter(|c| *c > 0.0) {
                    costs.push(f("{a0} filament", &[("a0", &fmt::money(c, cur.as_deref()))]));
                }
                if let Some(e) = a.energy_cost.filter(|c| *c > 0.0) {
                    let mut s = f("{a0} electricity", &[("a0", &fmt::money(e, cur.as_deref()))]);
                    if let Some(k) = a.energy_kwh.filter(|k| *k > 0.0) {
                        s.push_str(&format!(" ({} kWh)", fmt::decimal(&format!("{k:.2}"))));
                    }
                    costs.push(s);
                }
                if !costs.is_empty() {
                    g.add(&widgets::value_row(t("Cost"), &costs.join("  ·  ")));
                }
                if let Some(l) = a.total_layers {
                    g.add(&widgets::value_row(t("Layers"), &l.to_string()));
                }
                if let Some(lh) = a.layer_height {
                    g.add(&widgets::value_row(t("Layer height"), &f("{a0} mm", &[("a0", &fmt::decimal(&lh.to_string()))])));
                }
                if a.run_count > 1 {
                    g.add(&widgets::value_row(t("Times printed"), &a.run_count.to_string()));
                }
                if let Some(n) = a.notes.clone().filter(|n| !n.trim().is_empty()) {
                    g.add(&widgets::value_row(t("Notes"), &n));
                }
                let tags = parse_tags(a.tags.as_deref());
                if !tags.is_empty() {
                    g.add(&widgets::value_row(t("Tags"), &tags.join("  ·  ")));
                }
                body.append(&g.root);
                body.append(&source_group(&w, &a, reload.clone()));
            });
        })
    };
    me.replace(Some(load.clone()));
    // It holds itself: let go once the screen is closed (release.rs).
    {
        let c = me.clone();
        crate::ui::release::on_close(&body, move || {
            c.take();
        });
    }
    load();
    win.push(&page);
}

/// Plays a print's timelapse. It's downloaded through the app's own connection first (with the API key
/// and any trusted certificate), then played with GStreamer, looping.
pub fn open_timelapse(win: &Window, id: i64) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    body.append(&widgets::loading());
    let (page, _) = widgets::page(t("Timelapse"), &body);
    win.push(&page);
    let dir = prefs::cache_dir();
    let out = dir.join(format!("timelapse-{id}.mp4"));
    let (b2, p2) = (body.clone(), page.clone());
    rt::spawn_local(async move {
        let o2 = out.clone();
        let r = rt::run(async move {
            use futures_util::StreamExt;
            use tokio::io::AsyncWriteExt;
            if tokio::fs::metadata(&o2).await.map(|m| m.len() > 0).unwrap_or(false) {
                return Ok(());
            }
            let api = api::bambuddy()?;
            let u = api.url(&format!("archives/{id}/timelapse"), &[]);
            let resp = api.stream(&u, Some(std::time::Duration::from_secs(600))).await?;
            tokio::fs::create_dir_all(o2.parent().expect("dir")).await.map_err(|_| ApiError::Message(t("Couldn't write the file.").into()))?;
            let tmp = o2.with_extension("part");
            let mut f = tokio::fs::File::create(&tmp).await.map_err(|_| ApiError::Message(t("Couldn't write the file.").into()))?;
            let mut s = resp.bytes_stream();
            while let Some(c) = s.next().await {
                match c {
                    Ok(c) => {
                        if f.write_all(&c).await.is_err() {
                            let _ = tokio::fs::remove_file(&tmp).await;
                            return Err(ApiError::Message(t("Couldn't write the file.").into()));
                        }
                    }
                    Err(e) => {
                        // A failed download doesn't leave a half file behind.
                        let _ = tokio::fs::remove_file(&tmp).await;
                        return Err(ApiError::from_reqwest(&e));
                    }
                }
            }
            let _ = f.flush().await;
            tokio::fs::rename(&tmp, &o2).await.map_err(|_| ApiError::Message(t("Couldn't write the file.").into()))?;
            Ok::<_, ApiError>(())
        })
        .await;
        widgets::clear_box(&b2);
        if let Err(e) = r {
            b2.append(&widgets::empty("dialog-warning-symbolic", t("Couldn't load this"), Some(&e.message())));
            return;
        }
        let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).vexpand(true).hexpand(true).css_classes(["camera-full"]).build();
        b2.append(&pic);
        if gst::init().is_err() {
            return;
        }
        let Ok(playbin) = gst::ElementFactory::make("playbin").build() else { return };
        let Ok(sink) = gst::ElementFactory::make("gtk4paintablesink").build() else {
            b2.append(&widgets::text(t("Couldn't load this"), &["dim-label"]));
            return;
        };
        let paintable = sink.property::<gtk::gdk::Paintable>("paintable");
        pic.set_paintable(Some(&paintable));
        playbin.set_property("video-sink", &sink);
        playbin.set_property_from_str("flags", "video+native-video");
        // (It starts over at its end, and the phone's video chip hangs there with films of some sizes.)
        crate::ui::hwseek::watch(&playbin, false);
        playbin.set_property("uri", glib::filename_to_uri(&out, None).map(|u| u.to_string()).unwrap_or_default());
        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        controls.set_margin_start(12);
        controls.set_margin_end(12);
        controls.set_margin_bottom(12);
        let play = gtk::Button::builder().icon_name("media-playback-pause-symbolic").tooltip_text(t("Pause")).css_classes(["circular"]).build();
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.01);
        scale.set_hexpand(true);
        controls.append(&play);
        controls.append(&scale);
        b2.append(&controls);
        let playing = Rc::new(Cell::new(true));
        // Where the film is or was asked to go, and whether it is still on its way there.
        let (place, going) = (Rc::new(Cell::new(gst::ClockTime::ZERO)), Rc::new(Cell::new(true)));
        // Whether the picture comes after a jump, and what to do when it doesn't.
        let still = Rc::new(crate::ui::still::Still::default());
        let wrong: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
        {
            let (pb, playing) = (playbin.clone(), playing.clone());
            play.connect_clicked(move |b| {
                let on = !playing.get();
                playing.set(on);
                let _ = pb.set_state(if on { gst::State::Playing } else { gst::State::Paused });
                b.set_icon_name(if on { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
                b.set_tooltip_text(Some(if on { t("Pause") } else { t("Play") }));
            });
        }
        let seeking = Rc::new(Cell::new(false));
        {
            let (pb, seeking, place, going, still) = (playbin.clone(), seeking.clone(), place.clone(), going.clone(), still.clone());
            scale.connect_change_value(move |_, _, v| {
                seeking.set(true);
                if let Some(d) = pb.query_duration::<gst::ClockTime>() {
                    let pos = gst::ClockTime::from_nseconds((d.nseconds() as f64 * v.clamp(0.0, 1.0)) as u64);
                    place.set(pos);
                    going.set(true);
                    still.jump(pos.mseconds());
                    let _ = pb.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, pos);
                }
                seeking.set(false);
                glib::Propagation::Proceed
            });
        }
        if let Some(bus) = playbin.bus() {
            let covered = Rc::new(Cell::new(false));
            // Something is wrong with it: once more from the start without the phone's video chip, then to the place it
            // was at.
            let to = Rc::new(Cell::new(false));
            let again: Rc<dyn Fn()> = {
                let (pb, on, b3, going, to, still) = (playbin.clone(), playing.clone(), b2.clone(), going.clone(), to.clone(), still.clone());
                let second = Cell::new(false);
                Rc::new(move || {
                    let _ = pb.set_state(gst::State::Null);
                    still.none();
                    going.set(true);
                    if second.replace(true) {
                        on.set(false);
                        // (Fetched anew when it's opened again.)
                        let _ = std::fs::remove_file(&out);
                        widgets::clear_box(&b3);
                        b3.append(&widgets::empty("dialog-warning-symbolic", t("Couldn't load this"), None));
                    } else {
                        to.set(true);
                        crate::ui::hwseek::watch(&pb, true);
                        let _ = pb.set_state(gst::State::Paused);
                    }
                })
            };
            wrong.replace(Some(again.clone()));
            let (pb, on, cov, place, going, still) = (playbin.clone(), playing.clone(), covered.clone(), place.clone(), going.clone(), still.clone());
            let guard = bus.add_watch_local(move |_, msg| {
                match msg.view() {
                    gst::MessageView::Eos(_) => {
                        // Loops, like on Android.
                        place.set(gst::ClockTime::ZERO);
                        going.set(true);
                        still.jump(0);
                        let _ = pb.seek_simple(gst::SeekFlags::FLUSH, gst::ClockTime::ZERO);
                    }
                    gst::MessageView::Error(e) => {
                        eprintln!("timelapse at {}: {}", place.get(), e.error());
                        again();
                    }
                    gst::MessageView::AsyncDone(_) => {
                        if to.take() {
                            let _ = pb.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, place.get());
                            if on.get() && !cov.get() {
                                let _ = pb.set_state(gst::State::Playing);
                            }
                        } else {
                            going.set(false);
                        }
                    }
                    _ => {}
                }
                glib::ControlFlow::Continue
            });
            let guard = Rc::new(RefCell::new(guard.ok()));
            let (pb, pb2, on, cov) = (playbin.clone(), playbin.clone(), playing.clone(), covered.clone());
            crate::ui::covered::watch(
                &p2,
                move || {
                    cov.set(true);
                    let _ = pb.set_state(gst::State::Paused);
                },
                move || {
                    covered.set(false);
                    if on.get() {
                        let _ = pb2.set_state(gst::State::Playing);
                    }
                },
            );
            let (pb, g2) = (playbin.clone(), guard.clone());
            p2.connect_hidden(move |_| {
                let _ = pb.set_state(gst::State::Null);
                g2.borrow_mut().take();
            });
        }
        let (pb, sc, seeking) = (playbin.clone(), scale.clone(), seeking.clone());
        glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
            let Some(win) = sc.root().and_downcast::<gtk::Window>() else {
                wrong.replace(None);
                return glib::ControlFlow::Break;
            };
            if still.never(&pb, sc.is_mapped() && win.is_active() && !win.is_suspended()).is_some() {
                eprintln!("timelapse: no picture after the jump to {}", place.get());
                let again = wrong.borrow().clone();
                if let Some(again) = again {
                    again();
                }
            }
            if !seeking.get() && !going.get() {
                if let (Some(p), Some(d)) = (pb.query_position::<gst::ClockTime>(), pb.query_duration::<gst::ClockTime>()) {
                    if d.nseconds() > 0 {
                        place.set(p);
                        sc.set_value(p.nseconds() as f64 / d.nseconds() as f64);
                    }
                }
            }
            glib::ControlFlow::Continue
        });
        let _ = playbin.set_state(gst::State::Playing);
    });
}
