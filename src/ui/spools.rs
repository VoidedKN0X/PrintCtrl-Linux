// SPDX-License-Identifier: GPL-3.0-only
//! Spools tab with Spoolman (SpoolsScreen.kt, SpoolDetailScreen.kt, AddSpoolScreen.kt, FilamentsScreen.kt,
//! ScanScreen.kt, AssignSlotScreen.kt, SpoolUsage.kt): the inventory with search, filters and live
//! weights, one spool with weigh-in, adjustments, editing, archiving and deleting, adding spools from
//! your filaments, SpoolmanDB or a new filament, cleaning up filaments and manufacturers, scanning
//! labels, and putting a spool in an AMS slot. PrintCtrl never takes filament off a spool by itself.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};

use crate::api::spoolman::{Filament, Spool, SpoolCode};
use crate::api::{self, Api, ApiError, J};
use crate::data::prefs;
use crate::data::servers::Kind;
use crate::fmt;
use crate::i18n::{f, p, t};
use crate::live;
use crate::rt;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

const SORTS: [(&str, &str); 5] = [
    ("MATERIAL", "filament.material:asc,filament.name:asc"),
    ("LEAST", "remaining_weight:asc"),
    ("MOST", "remaining_weight:desc"),
    ("RECENT", "last_used:desc"),
    ("NEWEST", "id:desc"),
];

fn sort_label(k: &str) -> &'static str {
    match k {
        "LEAST" => t("Least left"),
        "MOST" => t("Most left"),
        "RECENT" => t("Recently used"),
        "NEWEST" => t("Newest"),
        _ => t("Material"),
    }
}

/// The order's name on its button, told apart from the filters next to it ("Material" is both).
fn sort_chip(k: &str) -> String {
    f("Sort: {a0}", &[("a0", &sort_label(k))])
}

fn spool_name(s: &Spool) -> String {
    let n = s.filament.display_name();
    if n.is_empty() { f("Spool {a0}", &[("a0", &s.id)]) } else { n }
}

/// Live changes from Spoolman's WebSocket ("added", "updated", "deleted" with the spool).
pub fn watch_spools(api: &Api, on: impl Fn(String, Spool) + 'static) -> rt::TaskGuard {
    let api = api.clone();
    let (tx, rx) = async_channel::unbounded::<(String, Spool)>();
    let handle = rt::rt().spawn(async move {
        loop {
            if let Ok((mut reader, mut writer)) = crate::api::ws::connect(&api, api.url("spool", &[])).await {
                let (mtx, mut mrx) = tokio::sync::mpsc::unbounded_channel::<String>();
                let read = tokio::spawn(async move {
                    while let crate::api::ws::Message::Text(text) = reader.next().await {
                        if mtx.send(text).is_err() {
                            return;
                        }
                    }
                });
                // Spoolman never pings, so the client does every 25 seconds to keep proxies from closing it.
                let mut ping = tokio::time::interval(std::time::Duration::from_secs(25));
                ping.tick().await;
                loop {
                    tokio::select! {
                        m = mrx.recv() => {
                            let Some(text) = m else { break };
                            let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                            if v.s("resource").as_deref() != Some("spool") {
                                continue;
                            }
                            let (Some(kind), Some(payload)) = (v.s("type"), v.get("payload")) else { continue };
                            if tx.send((kind, Spool::from(payload))).await.is_err() {
                                read.abort();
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
                read.abort();
            }
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        }
    });
    rt::spawn_local(async move {
        while let Ok((k, s)) = rx.recv().await {
            on(k, s);
        }
    });
    rt::TaskGuard::from_handle(handle)
}

fn spool_row(win: &Window, s: &Spool, low_stock: u32) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    b.append(&widgets::swatch(&s.colors(), 44, 14.0, false));
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 4);
    texts.set_hexpand(true);
    texts.append(&gtk::Label::builder().label(spool_name(s)).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["job-title"]).build());
    let mut meta = vec![];
    if let Some(m) = &s.filament.material {
        meta.push(m.clone());
    }
    if let Some(l) = s.remaining_weight {
        meta.push(f("{a0} g left", &[("a0", &(l.round() as i64))]));
    }
    if let Some(l) = s.location.clone().filter(|l| !l.trim().is_empty()) {
        meta.push(l);
    }
    meta.push(format!("#{}", s.id));
    texts.append(&widgets::meta_row(&meta, &[]));
    let low = s.remaining_weight.is_some_and(|l| l < low_stock as f64) && !s.archived;
    if let Some(fr) = s.fraction_left() {
        texts.append(&widgets::progress(fr, if low { "warning" } else { "accent" }));
    }
    if low {
        let r = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        r.append(&gtk::Image::builder().icon_name("dialog-warning-symbolic").css_classes(["warning-text"]).build());
        r.append(&gtk::Label::builder().label(t("Running low")).css_classes(["caption", "warning-text"]).build());
        texts.append(&r);
    }
    if s.archived {
        texts.append(&gtk::Label::builder().label(t("Archived")).xalign(0.0).css_classes(["caption", "dim-label"]).build());
    }
    b.append(&texts);
    let (w, id) = (win.clone(), s.id);
    widgets::card(&b, Some(Box::new(move || open_spool(&w, id))))
}

struct Browser {
    win: Window,
    items: RefCell<Vec<Spool>>,
    total: Cell<i64>,
    loading: Cell<bool>,
    generation: Cell<u64>,
    query: RefCell<String>,
    material: RefCell<Option<String>>,
    location: RefCell<Option<String>>,
    sort: RefCell<String>,
    archived: Cell<bool>,
    /// It should have loaded or drawn while the app was locked: done after the unlock.
    waiting: Cell<bool>,
    /// When it last tried while waiting: a keyring that doesn't answer isn't asked at every live message.
    asked: Cell<Option<std::time::Instant>>,
    list: gtk::Box,
    more: gtk::Widget,
}

impl Browser {
    fn filtered(&self) -> bool {
        !self.query.borrow().is_empty() || self.material.borrow().is_some() || self.location.borrow().is_some()
    }
    fn refresh(self: &Rc<Self>) {
        self.generation.set(self.generation.get() + 1);
        self.items.replace(vec![]);
        self.total.set(-1);
        self.loading.set(false);
        widgets::clear_box(&self.list);
        self.list.append(&widgets::loading());
        self.more.set_visible(false); // (One spinner is enough.)
        self.load_more();
    }
    fn end(&self) -> bool {
        self.total.get() >= 0 && self.items.borrow().len() as i64 >= self.total.get()
    }
    fn load_more(self: &Rc<Self>) {
        if self.loading.get() || self.end() {
            return;
        }
        let Some(api) = api::client(Kind::Spoolman) else {
            return match api::missing(Kind::Spoolman) {
                api::ApiError::Locked => self.waiting.set(true),
                api::ApiError::NotConnected(_) => {}
                e => self.failed(e),
            };
        };
        self.loading.set(true);
        let (me, generation) = (self.clone(), self.generation.get());
        let offset = self.items.borrow().len() as i64;
        let sort = SORTS.iter().find(|s| s.0 == self.sort.borrow().as_str()).map(|s| s.1).unwrap_or(SORTS[0].1).to_string();
        let (archived, material, location, q) = (self.archived.get(), self.material.borrow().clone(), self.location.borrow().clone(), self.query.borrow().clone());
        rt::spawn_local(async move {
            let r = rt::run(async move { api.spools(offset, 50, &sort, archived, material.as_deref(), location.as_deref(), Some(&q)).await }).await;
            if me.generation.get() != generation {
                return;
            }
            me.loading.set(false);
            match r {
                Ok((page, total)) => {
                    me.total.set(if page.is_empty() { me.items.borrow().len() as i64 } else { total });
                    me.items.borrow_mut().extend(page);
                    me.render();
                }
                Err(e) => me.failed(e),
            }
        });
    }
    /// Back on this page: asks again for what it shows, since no live messages came while another page lay over it
    /// (a spool edited, archived or deleted there). Nothing is drawn when nothing changed.
    fn again(self: &Rc<Self>) {
        if self.loading.get() || self.total.get() < 0 {
            return;
        }
        let n = self.items.borrow().len();
        if n == 0 {
            return self.refresh();
        }
        let Some(api) = api::client(Kind::Spoolman) else { return };
        let (me, generation) = (self.clone(), self.generation.get());
        let sort = SORTS.iter().find(|s| s.0 == self.sort.borrow().as_str()).map(|s| s.1).unwrap_or(SORTS[0].1).to_string();
        let (archived, material, location, q) = (self.archived.get(), self.material.borrow().clone(), self.location.borrow().clone(), self.query.borrow().clone());
        rt::spawn_local(async move {
            let r = rt::run(async move { api.spools(0, n.max(50) as i64, &sort, archived, material.as_deref(), location.as_deref(), Some(&q)).await }).await;
            // (Another filter meanwhile, or more of the list came: that answer counts.)
            if let Ok((page, total)) = r
                && me.generation.get() == generation
                && me.items.borrow().len() == n
                && !me.loading.get()
                && *me.items.borrow() != page
            {
                me.total.set(if page.is_empty() { 0 } else { total });
                me.items.replace(page);
                me.render();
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
        if !matches!(e, api::ApiError::NoKey | api::ApiError::LoginGone(_))
            && let Some(bar) = crate::ui::you::switch_address_bar(Kind::Spoolman)
        {
            self.list.append(&bar);
        }
        let me = self.clone();
        self.list.append(&widgets::error_view(&anyhow::Error::new(e), move || me.refresh()));
    }
    fn render(self: &Rc<Self>) {
        widgets::clear_box(&self.list);
        let items = self.items.borrow().clone();
        if items.is_empty() && self.end() {
            if self.filtered() {
                self.list.append(&widgets::empty("package-x-generic-symbolic", t("No spools match"), Some(t("Try another search or filter."))));
            } else {
                self.list.append(&widgets::empty("package-x-generic-symbolic", t("No spools yet"), Some(t("Spools you add in Spoolman show up here."))));
            }
        }
        let low = prefs::load().low_stock_grams;
        for s in &items {
            self.list.append(&spool_row(&self.win, s, low));
        }
        self.more.set_visible(!self.end());
    }
    /// A live change: a spool's weight changes while a print runs.
    fn apply(self: &Rc<Self>, kind: &str, s: Spool) {
        let i = self.items.borrow().iter().position(|x| x.id == s.id);
        match (kind, i) {
            ("deleted", Some(i)) => {
                self.items.borrow_mut().remove(i);
                self.render();
            }
            ("updated", Some(i)) => {
                self.items.borrow_mut()[i] = s;
                self.render();
            }
            ("added", _) => self.refresh(),
            _ => {}
        }
    }
}

pub fn tab(win: &Window, header: &adw::HeaderBar) -> gtk::Widget {
    let w = win.clone();
    header.pack_end(&widgets::icon_button("list-add-symbolic", t("Add spool"), move |_| open_add(&w)));
    let w = win.clone();
    header.pack_end(&widgets::icon_button("view-grid-symbolic", t("Filaments and manufacturers"), move |_| open_filaments(&w)));
    let w = win.clone();
    header.pack_end(&widgets::icon_button("camera-photo-symbolic", t("Scan a spool"), move |_| open_scan(&w)));
    let body = widgets::column();
    body.set_margin_bottom(widgets::BOTTOM_CLEARANCE);
    let label = widgets::label("Spoolman");
    label.set_margin_start(20);
    body.append(&label);
    body.append(&widgets::tab_title(t("Spools")));
    let search = gtk::SearchEntry::builder().placeholder_text(t("Search spools")).margin_start(20).margin_end(20).margin_bottom(4).build();
    widgets::said_as(&search, t("Search spools"));
    crate::ui::hint::fits(&search);
    body.append(&search);
    let chips = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    chips.add_css_class("filter-chips");
    chips.set_margin_start(20);
    chips.set_margin_end(20);
    chips.set_margin_bottom(6);
    body.append(&gtk::ScrolledWindow::builder().vscrollbar_policy(gtk::PolicyType::Never).hscrollbar_policy(gtk::PolicyType::External).child(&chips).build());
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&list);
    let more = widgets::loading();
    body.append(&more);
    let b = Rc::new(Browser {
        win: win.clone(),
        items: RefCell::new(vec![]),
        total: Cell::new(-1),
        loading: Cell::new(false),
        generation: Cell::new(0),
        query: RefCell::new(String::new()),
        material: RefCell::new(None),
        location: RefCell::new(None),
        sort: RefCell::new(prefs::load().spool_sort),
        archived: Cell::new(false),
        waiting: Cell::new(false),
        asked: Cell::new(None),
        list,
        more: more.clone(),
    });
    let sort_b = gtk::Button::builder().label(sort_chip(&b.sort.borrow())).css_classes(["chip-toggle", "selected-chip"]).build();
    let mat_b = gtk::Button::builder().label(t("Material")).css_classes(["chip-toggle"]).build();
    let loc_b = gtk::Button::builder().label(t("Location")).css_classes(["chip-toggle"]).build();
    let arch_b = gtk::ToggleButton::builder().label(t("Archived")).css_classes(["chip-toggle"]).build();
    for c in [sort_b.upcast_ref::<gtk::Widget>(), mat_b.upcast_ref(), loc_b.upcast_ref(), arch_b.upcast_ref()] {
        chips.append(c);
    }
    {
        let (b, w) = (b.clone(), win.clone());
        sort_b.connect_clicked(move |btn| {
            let (b2, btn2) = (b.clone(), btn.clone());
            let cur = b.sort.borrow().clone();
            widgets::choose(&w, t("Sort"), None, SORTS.iter().map(|s| (s.0.to_string(), sort_label(s.0).to_string())).collect(), Some(cur), move |k| {
                btn2.set_label(&sort_chip(&k));
                prefs::update(|p| p.spool_sort = k.clone());
                b2.sort.replace(k);
                b2.refresh();
            });
        });
    }
    // The materials and locations to filter by.
    let facets: Rc<RefCell<(Vec<String>, Vec<String>)>> = Rc::new(RefCell::new((vec![], vec![])));
    {
        let f2 = facets.clone();
        rt::spawn_local(async move {
            let r = rt::run(async move {
                let api = api::spoolman()?;
                Ok::<_, ApiError>((api.materials().await?, api.locations().await?))
            })
            .await;
            if let Ok(x) = r {
                f2.replace(x);
            }
        });
    }
    for (btn, is_mat) in [(mat_b.clone(), true), (loc_b.clone(), false)] {
        let (b, w, facets) = (b.clone(), win.clone(), facets.clone());
        btn.connect_clicked(move |btn| {
            let list: Vec<String> = if is_mat { facets.borrow().0.clone() } else { facets.borrow().1.iter().filter(|l| !l.trim().is_empty()).cloned().collect() };
            let mut options: Vec<(Option<String>, String)> = vec![(None, t("All").to_string())];
            options.extend(list.into_iter().map(|m| (Some(m.clone()), m)));
            let cur = if is_mat { b.material.borrow().clone() } else { b.location.borrow().clone() };
            let (b2, btn2) = (b.clone(), btn.clone());
            widgets::choose(&w, if is_mat { t("Material") } else { t("Location") }, None, options, Some(cur), move |v| {
                btn2.set_label(v.as_deref().unwrap_or(if is_mat { t("Material") } else { t("Location") }));
                if v.is_some() { btn2.add_css_class("selected-chip") } else { btn2.remove_css_class("selected-chip") }
                if is_mat { b2.material.replace(v) } else { b2.location.replace(v) };
                b2.refresh();
            });
        });
    }
    {
        let b = b.clone();
        arch_b.connect_toggled(move |t| {
            b.archived.set(t.is_active());
            b.refresh();
        });
    }
    {
        // Typing settles for a moment before the list reloads.
        let b = b.clone();
        let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        search.connect_search_changed(move |s| {
            if let Some(p) = { let v = pending.borrow_mut().take(); v } {
                p.remove();
            }
            let (b, s, p2) = (b.clone(), s.clone(), pending.clone());
            *pending.borrow_mut() = Some(glib::timeout_add_local_once(std::time::Duration::from_millis(350), move || {
                p2.borrow_mut().take();
                b.query.replace(s.text().trim().to_string());
                b.refresh();
            }));
        });
    }
    b.refresh();
    {
        // (Told after an unlock too.)
        let b2 = b.clone();
        crate::live::watch(&body, move || {
            if !b2.waiting.get() || api::blocked() || b2.asked.get().is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(5)) {
                return;
            }
            b2.asked.set(Some(std::time::Instant::now()));
            if api::ready(Kind::Spoolman) {
                b2.waiting.set(false);
                b2.refresh();
            }
        });
    }
    // Live weights while the tab is on screen.
    let guard: Rc<RefCell<Option<rt::TaskGuard>>> = Rc::new(RefCell::new(None));
    {
        let (b2, g, first) = (b.clone(), guard.clone(), Cell::new(true));
        body.connect_map(move |_| {
            if !first.replace(false) {
                b2.again();
            }
            if let Some(api) = api::client(Kind::Spoolman) {
                let b3 = b2.clone();
                g.replace(Some(watch_spools(&api, move |k, s| b3.apply(&k, s))));
            }
        });
        let g = guard.clone();
        body.connect_unmap(move |_| {
            g.replace(None);
        });
    }
    let sc = widgets::scroll(&body);
    let (b2, b3) = (b.clone(), b.clone());
    sc.connect_edge_reached(move |_, pos| {
        if pos == gtk::PositionType::Bottom {
            b2.load_more();
        }
    });
    crate::ui::printers::pull_to_refresh(&sc, move || b3.refresh()).upcast()
}

// ---------------------------------------------------------------- one spool

fn round_action(icon: &str, label: &str, danger: bool, on: impl Fn() + 'static) -> gtk::Button {
    let b = gtk::Button::builder().css_classes(["control-button"]).build();
    if danger {
        b.add_css_class("danger");
    }
    let c = gtk::Box::new(gtk::Orientation::Vertical, 4);
    c.set_valign(gtk::Align::Center);
    c.append(&gtk::Image::from_icon_name(icon));
    c.append(&gtk::Label::builder().label(label).css_classes(["caption"]).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).justify(gtk::Justification::Center).max_width_chars(10).build());
    b.set_child(Some(&c));
    b.connect_clicked(move |_| on());
    b
}

/// What each print took from a spool, as Bambuddy recorded it. Read-only.
pub fn usage_group(spool: i64, via_spoolman: bool) -> gtk::Widget {
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let load: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let l: Rc<dyn Fn()> = {
        let (holder, me) = (holder.clone(), load.clone());
        Rc::new(move || {
            widgets::clear_box(&holder);
            let g = Group::new(Some(t("Usage history")));
            g.add(&widgets::row(t("Loading…"), None, None));
            holder.append(&g.root);
            let (holder, me) = (holder.clone(), me.clone());
            rt::spawn_local(async move {
                let r = rt::run(async move {
                    let api = api::bambuddy()?;
                    let list = api.spool_usage(spool, via_spoolman).await?;
                    let cur = api.currency().await;
                    Ok::<_, ApiError>((list, cur))
                })
                .await;
                widgets::clear_box(&holder);
                match r {
                    // A Bambuddy without this list (404): nothing to show.
                    Err(e) if e.code() == Some(404) => {}
                    Err(e) => {
                        let g = Group::new(Some(t("Usage history")));
                        let me2 = me.clone();
                        g.add(&widgets::button_row(t("Couldn't load the usage history. Tap to try again"), Some(&e.message()), None, move || {
                            if let Some(l) = { let v = me2.borrow().clone(); v } {
                                l();
                            }
                        }));
                        holder.append(&g.root);
                    }
                    Ok((list, cur)) => {
                        let c = prefs::load().currency;
                        let cur = if c.is_empty() { cur } else { Some(c) };
                        let g = Group::new(Some(t("Usage history"))).with_footer(t("What each print took from this spool, as Bambuddy recorded it. PrintCtrl only shows it and never changes it."));
                        if list.is_empty() {
                            g.add(&widgets::row(t("No prints recorded for this spool yet"), None, None));
                        }
                        for u in list {
                            let mut meta = vec![];
                            if let Some(d) = &u.created_at {
                                meta.push(fmt::server_date(d));
                            }
                            if !u.status.trim().is_empty() {
                                meta.push(crate::ui::archive::Outcome::of(&u.status).label().to_string());
                            }
                            if let Some(c) = u.cost.filter(|c| *c > 0.0) {
                                meta.push(fmt::money(c, cur.as_deref()));
                            }
                            let r = widgets::row(u.print_name.as_deref().filter(|n| !n.trim().is_empty()).unwrap_or(t("Print without a name")), Some(&meta.join("  ·  ")), None);
                            r.add_suffix(&gtk::Label::builder().label(fmt::grams(u.weight_used)).css_classes(["mono"]).build());
                            g.add(&r);
                        }
                        holder.append(&g.root);
                    }
                }
            });
        })
    };
    load.replace(Some(l.clone()));
    // It holds itself: let go once the screen is closed (release.rs).
    {
        let c = load.clone();
        crate::ui::release::on_close(&holder, move || {
            c.take();
        });
    }
    if api::client(Kind::Bambuddy).is_some() {
        l();
    }
    holder.upcast()
}

/// Weigh-in: spool and filament together on a scale; shows the result before anything is sent.
fn weigh_dialog(win: &Window, s: &Spool, done: Rc<dyn Fn()>) {
    let tare = s.tare().unwrap_or(0.0);
    let start = s.initial_weight.or(s.filament.weight);
    let d = adw::AlertDialog::new(Some(t("Weigh-in")), Some(t("Put the spool on a scale and enter what it shows, spool and filament together.")));
    let b = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let e = adw::EntryRow::builder().title(t("Weight on the scale")).build();
    crate::ui::hint::fits(&e);
    e.set_input_purpose(gtk::InputPurpose::Number);
    e.add_suffix(&gtk::Label::new(Some("g")));
    list.append(&e);
    b.append(&list);
    b.append(&widgets::text(&f("The empty spool counts as {a0} g.", &[("a0", &(tare.round() as i64))]), &["dim-label", "caption"]));
    if start.is_none() {
        b.append(&widgets::text(t("This spool has no starting weight in Spoolman, so a weigh-in can't work out what's left. Set the filament's weight first."), &["warning-text", "caption"]));
    }
    let result = widgets::text("", &["accent-text"]);
    b.append(&result);
    d.set_extra_child(Some(&b));
    d.add_responses(&[("cancel", t("Cancel")), ("save", t("Save"))]);
    d.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    d.set_response_enabled("save", false);
    d.set_close_response("cancel");
    let parse = |e: &adw::EntryRow| e.text().trim().replace(',', ".").parse::<f64>().ok();
    {
        let (d2, result) = (d.clone(), result.clone());
        e.connect_changed(move |e| {
            let g = parse(e);
            d2.set_response_enabled("save", g.is_some_and(|g| g > 0.0) && start.is_some());
            result.set_label(&match g {
                Some(g) => {
                    let left = (g - tare).max(0.0);
                    if start.is_some_and(|st| left > st) { f("More than it started with: the spool starts fresh at {a0} g.", &[("a0", &(left.round() as i64))]) } else { f("Sets what's left to {a0} g.", &[("a0", &(left.round() as i64))]) }
                }
                None => String::new(),
            });
        });
    }
    let (w, id) = (win.clone(), s.id);
    d.connect_response(None, move |_, r| {
        if r != "save" {
            return;
        }
        let Some(gross) = parse(&e) else { return };
        change(&w, done.clone(), async move { api::spoolman()?.measure(id, gross).await.map(|_| ()) });
    });
    d.present(Some(win.widget()));
}

/// Manual correction: remove filament (used outside Bambuddy) or add it back.
fn adjust_dialog(win: &Window, id: i64, done: Rc<dyn Fn()>) {
    let d = adw::AlertDialog::new(Some(t("Adjust filament")), Some(t("For filament used outside Bambuddy, or a correction. Prints in Bambuddy are counted automatically; don't add them here.")));
    let b = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let give_back = Rc::new(Cell::new(false));
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let e = adw::EntryRow::builder().title(t("Amount")).build();
    crate::ui::hint::fits(&e);
    e.set_input_purpose(gtk::InputPurpose::Number);
    e.add_suffix(&gtk::Label::new(Some("g")));
    list.append(&e);
    let parse = |e: &adw::EntryRow| e.text().trim().replace(',', ".").parse::<f64>().ok().filter(|g| *g > 0.0);
    let update = {
        let (d, e, give_back) = (d.clone(), e.clone(), give_back.clone());
        move || {
            let g = parse(&e);
            d.set_response_enabled("ok", g.is_some());
            let n = g.unwrap_or(0.0).round() as i64;
            d.set_response_label("ok", &if give_back.get() { f("Add back {a0} g", &[("a0", &n)]) } else { f("Remove {a0} g", &[("a0", &n)]) });
        }
    };
    let (u1, gb) = (update.clone(), give_back.clone());
    b.append(&widgets::chips(vec![(false, t("Remove").to_string()), (true, t("Add back").to_string())], Some(false), move |v| {
        gb.set(v);
        u1();
    }));
    b.append(&list);
    d.set_extra_child(Some(&b));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", "")]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_close_response("cancel");
    update();
    {
        let u = update.clone();
        e.connect_changed(move |_| u());
    }
    let w = win.clone();
    d.connect_response(None, move |_, r| {
        if r != "ok" {
            return;
        }
        let Some(g) = parse(&e) else { return };
        let grams = if give_back.get() { -g } else { g };
        change(&w, done.clone(), async move { api::spoolman()?.use_filament(id, grams).await.map(|_| ()) });
    });
    d.present(Some(win.widget()));
}

fn edit_dialog(win: &Window, s: &Spool, done: Rc<dyn Fn()>) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_start(18);
    body.set_margin_end(18);
    body.set_margin_bottom(18);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let loc = adw::EntryRow::builder().title(t("Location")).text(s.location.clone().unwrap_or_default()).build();
    crate::ui::hint::fits(&loc);
    let lot = adw::EntryRow::builder().title(t("Lot number")).text(s.lot_nr.clone().unwrap_or_default()).build();
    crate::ui::hint::fits(&lot);
    let comment = adw::EntryRow::builder().title(t("Comment")).text(s.comment.clone().unwrap_or_default()).build();
    crate::ui::hint::fits(&comment);
    list.append(&loc);
    list.append(&lot);
    list.append(&comment);
    body.append(&list);
    let save = widgets::cta(t("Save"), None, |_| {});
    body.append(&save);
    let d = widgets::sheet(t("Edit spool"), &body);
    let (d2, w, id) = (d.clone(), win.clone(), s.id);
    save.connect_clicked(move |_| {
        d2.close();
        let field = |e: &adw::EntryRow, max: usize| {
            let v = e.text().trim().to_string();
            if v.is_empty() { Value::Null } else { Value::String(v.chars().take(max).collect()) }
        };
        let body = json!({"location": field(&loc, 64), "lot_nr": field(&lot, 64), "comment": field(&comment, 1024)});
        change(&w, done.clone(), async move { api::spoolman()?.update_spool(id, body).await.map(|_| ()) });
    });
    d.present(Some(win.widget()));
}

/// Runs a change; reloads after.
fn change(win: &Window, done: Rc<dyn Fn()>, fut: impl std::future::Future<Output = Result<(), ApiError>> + Send + 'static) {
    let w = win.clone();
    rt::spawn_local(async move {
        match rt::run(fut).await {
            Ok(()) => done(),
            Err(e) => w.toast(&e.message()),
        }
    });
}

pub fn open_spool(win: &Window, id: i64) {
    let body = widgets::column();
    body.append(&widgets::loading());
    let (page, _) = widgets::page(t("Spool"), &widgets::scroll(&body));
    let me: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let load: Rc<dyn Fn()> = {
        let (w, body, page, me) = (win.clone(), body.clone(), page.clone(), me.clone());
        Rc::new(move || {
            let (w, body, page, me) = (w.clone(), body.clone(), page.clone(), me.clone());
            rt::spawn_local(async move {
                let r = rt::run(async move { api::spoolman()?.spool(id).await }).await;
                let reload: Rc<dyn Fn()> = Rc::new({
                    let me = me.clone();
                    move || {
                        if let Some(l) = { let v = me.borrow().clone(); v } {
                            l();
                        }
                    }
                });
                widgets::clear_box(&body);
                let s = match r {
                    Ok(s) => s,
                    Err(e) => {
                        let r2 = reload.clone();
                        body.append(&widgets::error_view(&anyhow::Error::new(e), move || r2()));
                        return;
                    }
                };
                page.set_title(&spool_name(&s));
                let low = prefs::load().low_stock_grams;
                let head = gtk::Box::new(gtk::Orientation::Horizontal, 16);
                head.set_margin_start(18);
                head.set_margin_end(18);
                head.set_margin_top(8);
                head.append(&widgets::swatch(&s.colors(), 76, 22.0, false));
                let texts = gtk::Box::new(gtk::Orientation::Vertical, 6);
                texts.set_hexpand(true);
                texts.set_valign(gtk::Align::Center);
                let left_l = match s.remaining_weight {
                    Some(l) => f("{a0} g left", &[("a0", &(l.round() as i64))]),
                    None => t("Amount left unknown").to_string(),
                };
                texts.append(&gtk::Label::builder().label(left_l).xalign(0.0).wrap(true).css_classes(["title-2", if s.remaining_weight.is_some_and(|l| l < low as f64) { "warning-text" } else { "" }]).build());
                if let Some(fr) = s.fraction_left() {
                    texts.append(&widgets::progress(fr, "accent"));
                }
                let mut meta = vec![];
                if let Some(iw) = s.initial_weight {
                    meta.push(f("of {a0} g", &[("a0", &(iw.round() as i64))]));
                }
                meta.push(f("{a0} g used", &[("a0", &(s.used_weight.round() as i64))]));
                if let Some(l) = s.remaining_length {
                    meta.push(f("{a0} m left", &[("a0", &((l / 1000.0).round() as i64))]));
                }
                texts.append(&widgets::meta_row(&meta, &[]));
                head.append(&texts);
                body.append(&head);
                // Three to a row, all the same width: five or six actions never fit one row on a phone
                // (the row used to scroll sideways with its last button cut by the screen edge).
                let actions = gtk::Grid::builder().column_spacing(8).row_spacing(8).column_homogeneous(true).margin_start(16).margin_end(16).margin_top(8).build();
                let placed = Cell::new(0);
                // (Large text: two to a row, or their words break.)
                let per_row = if widgets::large_text() { 2 } else { 3 };
                let place = |b: gtk::Button| {
                    b.set_hexpand(true);
                    actions.attach(&b, placed.get() % per_row, placed.get() / per_row, 1, 1);
                    placed.set(placed.get() + 1);
                };
                {
                    let (w2, s2, r2) = (w.clone(), s.clone(), reload.clone());
                    place(round_action("scale-symbolic", t("Weigh"), false, move || weigh_dialog(&w2, &s2, r2.clone())));
                }
                {
                    let (w2, r2) = (w.clone(), reload.clone());
                    place(round_action("preferences-system-symbolic", t("Adjust"), false, move || adjust_dialog(&w2, id, r2.clone())));
                }
                {
                    let (w2, s2, r2) = (w.clone(), s.clone(), reload.clone());
                    place(round_action("document-edit-symbolic", t("Edit"), false, move || edit_dialog(&w2, &s2, r2.clone())));
                }
                if api::client(Kind::Bambuddy).is_some() {
                    let w2 = w.clone();
                    place(round_action("view-grid-symbolic", t("Put in AMS"), false, move || open_assign(&w2, id)));
                }
                {
                    let (w2, archived, r2) = (w.clone(), s.archived, reload.clone());
                    place(round_action(if archived { "document-revert-symbolic" } else { "folder-symbolic" }, if archived { t("Restore") } else { t("Archive") }, false, move || {
                        let r3 = r2.clone();
                        let w3 = w2.clone();
                        widgets::confirm(&w2, if archived { t("Restore this spool?") } else { t("Archive this spool?") }, Some(if archived { t("It shows in the list again.") } else { t("It's hidden from the list (use the Archived filter to see it again). Nothing is deleted.") }), if archived { t("Restore") } else { t("Archive") }, false, move || {
                            change(&w3, r3.clone(), async move { api::spoolman()?.update_spool(id, json!({"archived": !archived})).await.map(|_| ()) });
                        });
                    }));
                }
                {
                    let (w2, s2, r2) = (w.clone(), s.clone(), reload.clone());
                    place(round_action("user-trash-symbolic", t("Delete"), true, move || delete_spool(&w2, &s2, r2.clone())));
                }
                body.append(&actions);
                let fl = &s.filament;
                let g = Group::new(Some(t("Filament")));
                g.add(&widgets::value_row(t("Filament"), &if fl.display_name().is_empty() { "–".to_string() } else { fl.display_name() }));
                if let Some(m) = &fl.material {
                    g.add(&widgets::value_row(t("Material"), m));
                }
                g.add(&widgets::value_row(t("Diameter"), &f("{a0} mm", &[("a0", &fmt::decimal(&fl.diameter.to_string()))])));
                if fl.extruder_temp.is_some() || fl.bed_temp.is_some() {
                    let mut v = vec![];
                    if let Some(x) = fl.extruder_temp {
                        v.push(f("Nozzle {a0}", &[("a0", &format!("{x}°"))]));
                    }
                    if let Some(x) = fl.bed_temp {
                        v.push(f("Bed {a0}", &[("a0", &format!("{x}°"))]));
                    }
                    g.add(&widgets::value_row(t("Temperatures"), &v.join("  ·  ")));
                }
                if let Some(a) = fl.article_number.clone().filter(|a| !a.trim().is_empty()) {
                    g.add(&widgets::value_row(t("Article number"), &a));
                }
                body.append(&g.root);
                let g = Group::new(Some(t("Spool")));
                g.add(&widgets::value_row(t("Spool number"), &format!("#{}", s.id)));
                g.add(&widgets::value_row(t("Location"), s.location.as_deref().filter(|l| !l.trim().is_empty()).unwrap_or(t("None"))));
                if let Some(l) = s.lot_nr.clone().filter(|l| !l.trim().is_empty()) {
                    g.add(&widgets::value_row(t("Lot number"), &l));
                }
                if let Some(tare) = s.tare() {
                    g.add(&widgets::value_row(t("Empty spool"), &f("{a0} g", &[("a0", &(tare.round() as i64))])));
                }
                if !s.tags.is_empty() {
                    g.add(&widgets::value_row(t("NFC tags"), &s.tags.join(", ")));
                }
                if let Some(c) = s.comment.clone().filter(|c| !c.trim().is_empty()) {
                    g.add(&widgets::value_row(t("Comment"), &c));
                }
                body.append(&g.root);
                // Per-print usage is Bambuddy's record of what it charged to this Spoolman spool.
                body.append(&usage_group(s.id, true));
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
    // Live: weight changes while a print runs show up straight away.
    if let Some(api) = api::client(Kind::Spoolman) {
        let l = load.clone();
        let guard = watch_spools(&api, move |k, s| {
            if s.id == id && k == "updated" {
                l();
            }
        });
        let g = Rc::new(RefCell::new(Some(guard)));
        page.connect_hidden(move |_| {
            g.borrow_mut().take();
        });
    }
    win.push(&page);
}

/// Deleting can't be undone in Spoolman, so archiving (which can) is offered right next to it.
fn delete_spool(win: &Window, s: &Spool, reload: Rc<dyn Fn()>) {
    let name = spool_name(s);
    let body = if s.archived {
        f("{a0} (ID {a1}) and its weight history are removed from Spoolman. This can't be undone, and any label or NFC tag for it stops working. It's archived now, which already hides it from the list.", &[("a0", &name), ("a1", &s.id)])
    } else {
        f("{a0} (ID {a1}) and its weight history are removed from Spoolman. This can't be undone, and any label or NFC tag for it stops working.\n\nIf you just used it up or don't want to see it, archive it instead: it's hidden from the list and you can bring it back any time.", &[("a0", &name), ("a1", &s.id)])
    };
    let d = adw::AlertDialog::new(Some(t("Delete this spool for good?")), Some(&body));
    d.connect_map(|d| crate::ui::widgets::whole_buttons(d.upcast_ref()));
    d.add_response("cancel", t("Cancel"));
    if !s.archived {
        d.add_response("archive", t("Archive instead"));
    }
    d.add_response("delete", t("Delete for good"));
    d.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    d.set_close_response("cancel");
    let (w, id) = (win.clone(), s.id);
    d.connect_response(None, move |_, r| match r {
        "archive" => change(&w, reload.clone(), async move { api::spoolman()?.update_spool(id, json!({"archived": true})).await.map(|_| ()) }),
        "delete" => {
            let w2 = w.clone();
            rt::spawn_local(async move {
                match rt::run(async move { api::spoolman()?.delete_spool(id).await }).await {
                    Ok(()) => {
                        w2.toast(&f("Spool {a0} deleted from Spoolman. It can't be brought back; add it again if you need it.", &[("a0", &id)]));
                        w2.pop();
                    }
                    Err(e) => w2.toast(&e.message()),
                }
            });
        }
        _ => {}
    });
    d.present(Some(win.widget()));
}

// ---------------------------------------------------------------- adding a spool

fn filament_row(title: &str, facts: &[String], colors: &[String], on: impl Fn() + 'static) -> adw::ActionRow {
    let r = widgets::nav_row(title, Some(&facts.join("  ·  ")), None, on);
    r.add_prefix(&widgets::swatch(colors, 40, 12.0, false));
    r
}

fn filament_colors(fl: &Filament) -> Vec<String> {
    let mut c: Vec<String> = fl.color_hex.clone().into_iter().collect();
    c.extend(fl.multi_color_hexes.as_deref().unwrap_or("").split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()));
    c
}

/// Adds a spool: pick its filament (one you have, one from SpoolmanDB, or a new one), then the details.
pub fn open_add(win: &Window) {
    let body = widgets::column();
    // (As high as what is on show, not as the longest list.)
    let stack = gtk::Stack::builder().vhomogeneous(false).build();
    let (page, _) = widgets::page(t("Add spool"), &widgets::scroll(&body));
    let picked: Rc<dyn Fn(Filament)> = {
        let (w, body, page) = (win.clone(), body.clone(), page.clone());
        Rc::new(move |fl: Filament| spool_form(&w, &body, &page, fl))
    };
    let mine = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let catalogue = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let new = gtk::Box::new(gtk::Orientation::Vertical, 0);
    stack.add_named(&mine, Some("mine"));
    stack.add_named(&catalogue, Some("catalogue"));
    stack.add_named(&new, Some("new"));
    let st = stack.clone();
    body.append(&widgets::chips(vec![("mine", t("My filaments").to_string()), ("catalogue", t("SpoolmanDB").to_string()), ("new", t("New").to_string())], Some("mine"), move |k| st.set_visible_child_name(k)));
    body.append(&stack);
    // My filaments.
    {
        let search = gtk::SearchEntry::builder().placeholder_text(t("Filter filaments")).margin_start(12).margin_end(12).margin_bottom(6).build();
        widgets::said_as(&search, t("Filter filaments"));
        crate::ui::hint::fits(&search);
        mine.append(&search);
        let g = Group::new(None);
        mine.append(&g.root);
        let all: Rc<RefCell<Option<Vec<Filament>>>> = Rc::new(RefCell::new(None));
        let render: Rc<dyn Fn()> = {
            let (g, all, search, picked, mine) = (g.clone(), all.clone(), search.clone(), picked.clone(), mine.clone());
            Rc::new(move || {
                g.clear();
                let Some(list) = all.borrow().clone() else { return };
                if list.is_empty() {
                    mine.append(&widgets::empty("package-x-generic-symbolic", t("No filaments yet"), Some(t("Find yours in SpoolmanDB, or add a new one."))));
                    return;
                }
                let q = search.text().trim().to_lowercase();
                for fl in list.into_iter().filter(|fl| q.is_empty() || format!("{} {}", fl.display_name(), fl.material.clone().unwrap_or_default()).to_lowercase().contains(&q)) {
                    let mut facts = vec![];
                    if let Some(m) = &fl.material {
                        facts.push(m.clone());
                    }
                    if let Some(wg) = fl.weight {
                        facts.push(format!("{} g", wg as i64));
                    }
                    let title = if fl.display_name().is_empty() { format!("#{}", fl.id) } else { fl.display_name() };
                    let (p2, f2) = (picked.clone(), fl.clone());
                    g.add(&filament_row(&title, &facts, &filament_colors(&fl), move || p2(f2.clone())));
                }
            })
        };
        let r2 = render.clone();
        search.connect_search_changed(move |_| r2());
        let (all2, r3, mine2) = (all.clone(), render.clone(), mine.clone());
        rt::spawn_local(async move {
            match rt::run(async move { api::spoolman()?.filaments().await }).await {
                Ok(l) => {
                    all2.replace(Some(l));
                    r3();
                }
                Err(e) => mine2.append(&widgets::empty("dialog-warning-symbolic", t("Couldn't load this"), Some(&e.message()))),
            }
        });
    }
    // SpoolmanDB.
    {
        let search = gtk::SearchEntry::builder().placeholder_text(t("Brand, material, colour")).margin_start(12).margin_end(12).margin_bottom(6).build();
        widgets::said_as(&search, t("Brand, material, colour"));
        crate::ui::hint::fits(&search);
        catalogue.append(&search);
        let help = widgets::text(&format!("{} {}", t("For example \"Bambu PLA Basic black\"."), t("SpoolmanDB is a shared list of commercial filaments. Picking one adds it to your Spoolman.")), &["dim-label", "caption"]);
        help.set_margin_start(18);
        help.set_margin_end(18);
        catalogue.append(&help);
        let g = Group::new(None);
        catalogue.append(&g.root);
        let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        let (g2, picked2, w) = (g.clone(), picked.clone(), win.clone());
        search.connect_search_changed(move |s| {
            if let Some(p) = { let v = pending.borrow_mut().take(); v } {
                p.remove();
            }
            let q = s.text().trim().to_string();
            if q.chars().count() < 2 {
                g2.clear();
                return;
            }
            let (g3, picked3, w2, p2) = (g2.clone(), picked2.clone(), w.clone(), pending.clone());
            *pending.borrow_mut() = Some(glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
                p2.borrow_mut().take();
                let (g4, picked4, w3) = (g3.clone(), picked3.clone(), w2.clone());
                rt::spawn_local(async move {
                    let r = rt::run(async move { api::spoolman()?.search_catalogue(&q).await }).await;
                    g4.clear();
                    match r {
                        Err(e) => w3.toast(&e.message()),
                        Ok(list) => {
                            for e in list {
                                let facts = vec![e.material.clone(), format!("{} g", e.weight as i64), format!("{} mm", fmt::decimal(&e.diameter.to_string()))];
                                let mut colors: Vec<String> = e.color_hex.clone().into_iter().collect();
                                colors.extend(e.color_hexes.clone());
                                let (p5, w4) = (picked4.clone(), w3.clone());
                                g4.add(&filament_row(&format!("{} {}", e.manufacturer, e.name), &facts, &colors, move || {
                                    let (p6, w5, e2) = (p5.clone(), w4.clone(), e.clone());
                                    rt::spawn_local(async move {
                                        match rt::run(async move { api::spoolman()?.import_filament(&e2).await }).await {
                                            Ok(fl) => p6(fl),
                                            Err(err) => w5.toast(&err.message()),
                                        }
                                    });
                                }));
                            }
                        }
                    }
                });
            }));
        });
    }
    // A new filament.
    {
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).margin_start(12).margin_end(12).build();
        let vendor = adw::EntryRow::builder().title(t("Vendor")).build();
        crate::ui::hint::fits(&vendor);
        let name = adw::EntryRow::builder().title(t("Name")).build();
        crate::ui::hint::fits(&name);
        let material = adw::EntryRow::builder().title(t("Material")).text("PLA").build();
        crate::ui::hint::fits(&material);
        let color = adw::EntryRow::builder().title(t("Colour (hex)")).build();
        crate::ui::hint::fits(&color);
        let weight = adw::EntryRow::builder().title(t("Filament weight")).text("1000").build();
        crate::ui::hint::fits(&weight);
        let spool_w = adw::EntryRow::builder().title(t("Empty spool")).build();
        crate::ui::hint::fits(&spool_w);
        let density = adw::EntryRow::builder().title(t("Density")).text("1.24").build();
        crate::ui::hint::fits(&density);
        let diameter = adw::EntryRow::builder().title(t("Diameter")).text("1.75").build();
        crate::ui::hint::fits(&diameter);
        for (e, suffix) in [(&weight, "g"), (&spool_w, "g"), (&density, "g/cm³"), (&diameter, "mm")] {
            e.add_suffix(&gtk::Label::new(Some(suffix)));
        }
        for e in [&vendor, &name, &material, &color, &weight, &spool_w, &density, &diameter] {
            list.append(e);
        }
        new.append(&list);
        let save = widgets::cta(t("Next"), None, |_| {});
        save.set_margin_start(12);
        save.set_margin_end(12);
        save.set_margin_top(14);
        new.append(&save);
        let num = |e: &adw::EntryRow| e.text().trim().replace(',', ".").parse::<f64>().ok().filter(|x| x.is_finite());
        let valid = {
            let (name, color, density, diameter, weight, spool_w) = (name.clone(), color.clone(), density.clone(), diameter.clone(), weight.clone(), spool_w.clone());
            move || {
                let c = color.text().trim().to_string();
                let color_ok = c.is_empty() || fmt::parse_hex(Some(&c)).is_some();
                // (All of them, so that each wrong one is marked.)
                let numbers = [
                    marked(&density, num(&density).is_some_and(|d| d > 0.0)),
                    marked(&diameter, num(&diameter).is_some_and(|d| d > 0.0)),
                    marked(&weight, weight.text().trim().is_empty() || num(&weight).is_some_and(|x| x > 0.0)),
                    marked(&spool_w, spool_w.text().trim().is_empty() || num(&spool_w).is_some_and(|x| x >= 0.0)),
                ];
                !name.text().trim().is_empty() && numbers.iter().all(|ok| *ok) && color_ok
            }
        };
        save.set_sensitive(false);
        for e in [&name, &color, &density, &diameter, &weight, &spool_w] {
            let (v, s) = (valid.clone(), save.clone());
            e.connect_changed(move |_| s.set_sensitive(v()));
        }
        let picked2 = picked.clone();
        let w = win.clone();
        save.connect_clicked(move |b| {
            b.set_sensitive(false);
            let v = vendor.text().trim().to_string();
            let mut body = json!({
                "name": name.text().trim().chars().take(64).collect::<String>(),
                "density": num(&density).unwrap_or(1.24),
                "diameter": num(&diameter).unwrap_or(1.75),
            });
            let m = material.text().trim().to_string();
            if !m.is_empty() {
                body["material"] = json!(m.chars().take(64).collect::<String>());
            }
            if let Some(wg) = num(&weight).filter(|x| *x > 0.0) {
                body["weight"] = json!(wg);
            }
            if let Some(sw) = num(&spool_w).filter(|x| *x >= 0.0) {
                body["spool_weight"] = json!(sw);
            }
            let c = color.text().trim().trim_start_matches('#').to_uppercase();
            if !c.is_empty() {
                body["color_hex"] = json!(c);
            }
            let (p2, w2, b2) = (picked2.clone(), w.clone(), b.clone());
            rt::spawn_local(async move {
                let r = rt::run(async move {
                    let api = api::spoolman()?;
                    if !v.is_empty() {
                        let vid = match api.vendors().await?.into_iter().find(|x| x.name.eq_ignore_ascii_case(&v)) {
                            Some(x) => x.id,
                            None => api.create_vendor(json!({"name": v.chars().take(64).collect::<String>()})).await?.id,
                        };
                        body["vendor_id"] = json!(vid);
                    }
                    api.create_filament(body).await
                })
                .await;
                b2.set_sensitive(true);
                match r {
                    Ok(fl) => p2(fl),
                    Err(e) => w2.toast(&e.message()),
                }
            });
        });
    }
    win.push(&page);
}

/// Marks a number field whose text is wrong. Gives `ok` back.
fn marked(e: &adw::EntryRow, ok: bool) -> bool {
    if ok { e.remove_css_class("error") } else { e.add_css_class("error") }
    ok
}

/// Spool details for the chosen filament, then create it.
fn spool_form(win: &Window, body: &gtk::Box, page: &adw::NavigationPage, fl: Filament) {
    widgets::clear_box(body);
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    head.set_margin_start(18);
    head.set_margin_end(18);
    head.set_margin_top(8);
    head.append(&widgets::swatch(&filament_colors(&fl), 44, 14.0, false));
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
    texts.set_hexpand(true);
    texts.set_valign(gtk::Align::Center);
    texts.append(&gtk::Label::builder().label(if fl.display_name().is_empty() { format!("#{}", fl.id) } else { fl.display_name() }).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(3).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["job-title"]).build());
    texts.append(&widgets::meta_row(&fl.material.clone().into_iter().collect::<Vec<_>>(), &[]));
    head.append(&texts);
    let change_b = gtk::Button::builder().label(t("Change")).css_classes(["flat"]).valign(gtk::Align::Center).build();
    {
        let (w, p) = (win.clone(), page.clone());
        change_b.connect_clicked(move |_| {
            w.close_page(&p);
            open_add(&w);
        });
    }
    head.append(&change_b);
    body.append(&head);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).margin_start(12).margin_end(12).margin_top(12).build();
    let initial = adw::EntryRow::builder().title(t("Filament weight")).text(fl.weight.filter(|x| *x >= 1.0).map(|x| (x as i64).to_string()).unwrap_or_default()).build();
    crate::ui::hint::fits(&initial);
    initial.add_suffix(&gtk::Label::new(Some("g")));
    let remaining = adw::EntryRow::builder().title(t("Left on it (optional)")).build();
    crate::ui::hint::fits(&remaining);
    remaining.add_suffix(&gtk::Label::new(Some("g")));
    let location = adw::EntryRow::builder().title(t("Location")).build();
    crate::ui::hint::fits(&location);
    let lot = adw::EntryRow::builder().title(t("Lot number")).build();
    crate::ui::hint::fits(&lot);
    for e in [&initial, &remaining, &location, &lot] {
        list.append(e);
    }
    body.append(&list);
    let help = widgets::text(t("Leave empty for a full spool."), &["dim-label", "caption"]);
    help.set_margin_start(22);
    help.set_margin_top(6);
    body.append(&help);
    let save = widgets::cta(t("Add spool"), None, |_| {});
    save.set_margin_start(12);
    save.set_margin_end(12);
    save.set_margin_top(14);
    body.append(&save);
    let num = |e: &adw::EntryRow| e.text().trim().replace(',', ".").parse::<f64>().ok().filter(|x| x.is_finite());
    let valid = {
        let (initial, remaining) = (initial.clone(), remaining.clone());
        move || {
            let full = marked(&initial, initial.text().trim().is_empty() || num(&initial).is_some_and(|x| x > 0.0));
            let left = marked(&remaining, remaining.text().trim().is_empty() || num(&remaining).is_some_and(|x| x >= 0.0 && num(&initial).is_none_or(|i| x <= i)));
            full && left
        }
    };
    for e in [&initial, &remaining] {
        let (v, s) = (valid.clone(), save.clone());
        e.connect_changed(move |_| s.set_sensitive(v()));
    }
    let (w, p, fid) = (win.clone(), page.clone(), fl.id);
    save.connect_clicked(move |b| {
        b.set_sensitive(false);
        let mut body = json!({"filament_id": fid});
        if let Some(i) = num(&initial).filter(|x| *x > 0.0) {
            body["initial_weight"] = json!(i);
        }
        if let Some(r) = num(&remaining) {
            body["remaining_weight"] = json!(r);
        }
        let l = location.text().trim().to_string();
        if !l.is_empty() {
            body["location"] = json!(l.chars().take(64).collect::<String>());
        }
        let lt = lot.text().trim().to_string();
        if !lt.is_empty() {
            body["lot_nr"] = json!(lt.chars().take(64).collect::<String>());
        }
        let (w2, p2, b2) = (w.clone(), p.clone(), b.clone());
        rt::spawn_local(async move {
            match rt::run(async move { api::spoolman()?.create_spool(body).await }).await {
                Ok(s) => {
                    w2.close_page(&p2);
                    open_spool(&w2, s.id);
                }
                Err(e) => {
                    b2.set_sensitive(true);
                    w2.toast(&e.message());
                }
            }
        });
    });
}

// ---------------------------------------------------------------- filaments and manufacturers

/// Spoolman's filament types and manufacturers, to delete ones no longer needed.
pub fn open_filaments(win: &Window) {
    let body = widgets::column();
    // (As high as what is on show, not as the longest list.)
    let stack = gtk::Stack::builder().vhomogeneous(false).build();
    let st = stack.clone();
    body.append(&widgets::chips(vec![("filaments", t("Filaments").to_string()), ("vendors", t("Manufacturers").to_string())], Some("filaments"), move |k| st.set_visible_child_name(k)));
    body.append(&stack);
    let fils = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let vends = gtk::Box::new(gtk::Orientation::Vertical, 0);
    stack.add_named(&fils, Some("filaments"));
    stack.add_named(&vends, Some("vendors"));
    let search = gtk::SearchEntry::builder().placeholder_text(t("Filter filaments")).margin_start(12).margin_end(12).margin_bottom(6).build();
    widgets::said_as(&search, t("Filter filaments"));
    crate::ui::hint::fits(&search);
    fils.append(&search);
    let fg = Group::new(None);
    fils.append(&fg.root);
    let vg = Group::new(None);
    vends.append(&vg.root);
    let all: Rc<RefCell<Vec<Filament>>> = Rc::new(RefCell::new(vec![]));
    let me: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let render: Rc<dyn Fn()> = {
        let (w, fg, all, search, me) = (win.clone(), fg.clone(), all.clone(), search.clone(), me.clone());
        Rc::new(move || {
            fg.clear();
            let q = search.text().trim().to_lowercase();
            for fl in all.borrow().iter().filter(|fl| q.is_empty() || format!("{} {}", fl.display_name(), fl.material.clone().unwrap_or_default()).to_lowercase().contains(&q)) {
                let name = if fl.display_name().is_empty() { format!("#{}", fl.id) } else { fl.display_name() };
                let mut facts = vec![];
                if let Some(m) = &fl.material {
                    facts.push(m.clone());
                }
                if let Some(wg) = fl.weight {
                    facts.push(format!("{} g", wg as i64));
                }
                facts.push(f("ID {a0}", &[("a0", &fl.id)]));
                let r = widgets::row(&name, Some(&facts.join("  ·  ")), None);
                r.add_prefix(&widgets::swatch(&filament_colors(fl), 40, 12.0, false));
                let (w2, me2, id) = (w.clone(), me.clone(), fl.id);
                let del = widgets::flat_icon("user-trash-symbolic", t("Delete filament"), move || {
                    let (w3, me3, name2) = (w2.clone(), me2.clone(), name.clone());
                    widgets::confirm(&w2, t("Delete this filament?"), Some(&f("{a0} is removed from Spoolman. This can't be undone. Spoolman only allows it when no spool, archived ones included, uses this filament.", &[("a0", &name)])), t("Delete filament"), true, move || {
                        let (w4, me4, name3) = (w3.clone(), me3.clone(), name2.clone());
                        rt::spawn_local(async move {
                            let r = rt::run(async move { api::spoolman().map_err(anyhow::Error::new)?.delete_filament(id).await }).await;
                            match r {
                                Ok(()) => {
                                    w4.toast(&f("{a0} deleted from Spoolman.", &[("a0", &name3)]));
                                    if let Some(l) = { let v = me4.borrow().clone(); v } {
                                        l();
                                    }
                                }
                                Err(e) => match e.downcast_ref::<crate::api::spoolman::FilamentInUse>() {
                                    Some(crate::api::spoolman::FilamentInUse(Some(n))) if *n > 0 => widgets::message(&w4, t("Filament still in use"), &p("Spoolman can't delete {a0}: {a1} spool (archived ones count too) still uses it. Delete or move that spool first, or just keep the filament.", "Spoolman can't delete {a0}: {a1} spools (archived ones count too) still use it. Delete or move those spools first, or just keep the filament.", *n, &[("a0", &name3), ("a1", n)])),
                                    Some(_) => widgets::message(&w4, t("Filament still in use"), &f("Spoolman can't delete {a0}, most likely because spools (archived ones count too) still use it. Delete those spools first, or just keep the filament.", &[("a0", &name3)])),
                                    None => w4.toast(&crate::ui::util::humanize(&e)),
                                },
                            }
                        });
                    });
                });
                del.add_css_class("error-text");
                r.add_suffix(&del);
                fg.add(&r);
            }
        })
    };
    let r2 = render.clone();
    search.connect_search_changed(move |_| r2());
    let load: Rc<dyn Fn()> = {
        let (w, all, render, vg, fils) = (win.clone(), all.clone(), render.clone(), vg.clone(), fils.clone());
        let me_v = me.clone();
        Rc::new(move || {
            let (w, all, render, vg, fils, me_v) = (w.clone(), all.clone(), render.clone(), vg.clone(), fils.clone(), me_v.clone());
            rt::spawn_local(async move {
                let r = rt::run(async move {
                    let api = api::spoolman()?;
                    Ok::<_, ApiError>((api.filaments().await?, api.vendors().await?))
                })
                .await;
                match r {
                    Err(e) => w.toast(&e.message()),
                    Ok((fl, vendors)) => {
                        if fl.is_empty() {
                            fils.append(&widgets::empty("package-x-generic-symbolic", t("No filaments yet"), Some(t("Find yours in SpoolmanDB, or add a new one."))));
                        }
                        all.replace(fl);
                        render();
                        vg.clear();
                        if vendors.is_empty() {
                            vg.add(&widgets::row(t("No manufacturers yet"), Some(t("They're added with new filaments.")), None));
                        }
                        for v in vendors {
                            let name = if v.name.trim().is_empty() { format!("#{}", v.id) } else { v.name.clone() };
                            let mut facts = vec![];
                            if let Some(e) = v.empty_spool_weight {
                                facts.push(f("Empty spool {a0} g", &[("a0", &(e as i64))]));
                            }
                            facts.push(f("ID {a0}", &[("a0", &v.id)]));
                            let r = widgets::row(&name, Some(&facts.join("  ·  ")), None);
                            let (w2, me2, id) = (w.clone(), me_v.clone(), v.id);
                            let del = widgets::flat_icon("user-trash-symbolic", t("Delete manufacturer"), move || {
                                let (w3, me3, n2) = (w2.clone(), me2.clone(), name.clone());
                                widgets::confirm(&w2, t("Delete this manufacturer?"), Some(&f("{a0} is removed from Spoolman. Its filaments and spools stay, but no longer show a manufacturer. This can't be undone.", &[("a0", &name)])), t("Delete manufacturer"), true, move || {
                                    let (w4, me4, n3) = (w3.clone(), me3.clone(), n2.clone());
                                    rt::spawn_local(async move {
                                        match rt::run(async move { api::spoolman()?.delete_vendor(id).await }).await {
                                            Ok(()) => {
                                                w4.toast(&f("{a0} deleted from Spoolman.", &[("a0", &n3)]));
                                                if let Some(l) = { let v = me4.borrow().clone(); v } {
                                                    l();
                                                }
                                            }
                                            Err(e) => w4.toast(&e.message()),
                                        }
                                    });
                                });
                            });
                            del.add_css_class("error-text");
                            r.add_suffix(&del);
                            vg.add(&r);
                        }
                    }
                }
            });
        })
    };
    me.replace(Some(load.clone()));
    // It holds itself: let go once the screen is closed (release.rs).
    {
        let c = me.clone();
        crate::ui::release::on_close(&stack, move || {
            c.take();
        });
    }
    load();
    let (page, _) = widgets::page(t("Filaments and manufacturers"), &widgets::scroll(&body));
    win.push(&page);
}

// ---------------------------------------------------------------- scanning

/// Point the camera at a Spoolman label: opens that spool.
pub fn open_scan(win: &Window) {
    let w = win.clone();
    crate::ui::qr::scan(win, t("Scan a spool"), t("Point the camera at a Spoolman label."), move |data| {
        let text = String::from_utf8_lossy(&data).to_string();
        match SpoolCode::parse(&text) {
            Some(SpoolCode::Spool(id)) => {
                if crate::data::servers::get(Kind::Spoolman).is_some() {
                    open_spool(&w, id)
                } else {
                    crate::ui::inventory::open_spool(&w, id)
                }
            }
            Some(SpoolCode::Filament(id)) => w.toast(&f("That label is for a filament (#{a0}), not a spool.", &[("a0", &id)])),
            None => w.toast(t("That code isn't a Spoolman label.")),
        }
    });
}

// ---------------------------------------------------------------- putting a spool in a slot

/// Puts a Spoolman spool in an AMS slot (or the external holder) through Bambuddy.
pub fn open_assign(win: &Window, spool: i64) {
    let body = widgets::column();
    let intro = widgets::text(t("Bambuddy links the spool to the slot and sets the slot's filament on the printer. It then counts this spool's use while printing. Needs \"Manage Inventory\" on the API key."), &["dim-label"]);
    intro.set_margin_start(18);
    intro.set_margin_end(18);
    intro.set_margin_top(8);
    body.append(&intro);
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&holder);
    let (page, _) = widgets::page(t("Put in an AMS slot"), &widgets::scroll(&body));
    let me: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let load: Rc<dyn Fn()> = {
        let (w, holder, me, page) = (win.clone(), holder.clone(), me.clone(), page.clone());
        Rc::new(move || {
            let (w, holder, me, page) = (w.clone(), holder.clone(), me.clone(), page.clone());
            rt::spawn_local(async move {
                let current = rt::run(async move { api::bambuddy()?.slot_assignments(None).await }).await.unwrap_or_default();
                widgets::clear_box(&holder);
                let mine = current.iter().find(|a| a.spoolman_spool_id == spool).cloned();
                if let Some(m) = &mine {
                    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                    row.set_margin_start(18);
                    row.set_margin_end(12);
                    row.set_margin_top(8);
                    let slot = if m.ams_id == 255 { t("External").to_string() } else { fmt::ams_slot_name(m.ams_id, m.tray_id) };
                    let l = widgets::text(&f("Now in {a0}, slot {a1}", &[("a0", &m.printer_name.clone().unwrap_or_default()), ("a1", &slot)]), &[]);
                    l.set_hexpand(true);
                    row.append(&l);
                    let b = gtk::Button::builder().label(t("Take out")).css_classes(["flat"]).build();
                    let (w2, me2) = (w.clone(), me.clone());
                    b.connect_clicked(move |_| {
                        let (w3, me3) = (w2.clone(), me2.clone());
                        rt::spawn_local(async move {
                            match rt::run(async move { api::bambuddy()?.unassign_slot(spool).await }).await {
                                Ok(()) => {
                                    if let Some(l) = { let v = me3.borrow().clone(); v } {
                                        l();
                                    }
                                }
                                Err(e) => w3.toast(&e.message()),
                            }
                        });
                    });
                    row.append(&b);
                    holder.append(&row);
                }
                for lp in live::state().printers {
                    let Some(s) = lp.status.clone() else { continue };
                    // (ams, tray, label, tray)
                    let mut slots = vec![];
                    for unit in s.ams.clone().unwrap_or_default() {
                        for tr in unit.tray.iter().filter(|t| !unit.is_ams_ht || t.id == 0) {
                            let label = if unit.is_ams_ht { "HT".to_string() } else { format!("{}{}", (b'A' + (unit.id % 26) as u8) as char, tr.id + 1) };
                            slots.push((unit.id, tr.id, label, tr.clone()));
                        }
                    }
                    if let Some(v) = s.vt_tray.first() {
                        slots.push((255, 0, t("External").to_string(), v.clone()));
                    }
                    if slots.is_empty() {
                        continue;
                    }
                    let g = Group::new(Some(&lp.name()));
                    let grid = gtk::Grid::builder().column_spacing(10).row_spacing(10).column_homogeneous(true).build();
                    let across = if widgets::large_text() { 3 } else { 5 };
                    grid.add_css_class("ctrl-card");
                    grid.add_css_class("card-margin");
                    for (i, (ams, tray, label, tr)) in slots.into_iter().enumerate() {
                        let loaded = mine.as_ref().is_some_and(|m| m.printer_id == lp.id() && m.ams_id == ams && m.tray_id == tray);
                        let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
                        let colors: Vec<String> = if crate::ui::printers::tray_empty(&tr) { vec![] } else { tr.tray_color.clone().into_iter().collect() };
                        let sw = widgets::swatch(&colors, 48, 12.0, loaded);
                        sw.set_halign(gtk::Align::Center);
                        col.append(&sw);
                        col.append(&gtk::Label::builder().label(&label).css_classes(["tray-label"]).build());
                        if !crate::ui::printers::tray_empty(&tr) {
                            col.append(&gtk::Label::builder().label(tr.tray_type.clone().unwrap_or_default()).css_classes(["caption"]).build());
                        }
                        let b = gtk::Button::builder().child(&col).css_classes(["tray-button"]).build();
                        let (w2, pname, pid, page2) = (w.clone(), lp.name(), lp.id(), page.clone());
                        b.connect_clicked(move |_| {
                            let (w3, page3) = (w2.clone(), page2.clone());
                            widgets::confirm(&w2, &f("Put it in {a0}?", &[("a0", &label)]), Some(&f("On {a0}. A spool already linked to that slot is replaced.", &[("a0", &pname)])), t("Put it in"), false, move || {
                                let (w4, page4) = (w3.clone(), page3.clone());
                                rt::spawn_local(async move {
                                    match rt::run(async move { api::bambuddy()?.assign_slot(spool, pid, ams, tray).await }).await {
                                        Ok(()) => {
                                            w4.toast(t("Linked to the slot"));
                                            w4.close_page(&page4);
                                        }
                                        Err(e) => w4.toast(&e.message()),
                                    }
                                });
                            });
                        });
                        grid.attach(&b, (i % across) as i32, (i / across) as i32, 1, 1);
                    }
                    g.root.insert_child_after(&grid, g.root.first_child().as_ref());
                    g.list.set_visible(false);
                    holder.append(&g.root);
                }
            });
        })
    };
    me.replace(Some(load.clone()));
    // It holds itself: let go once the screen is closed (release.rs).
    {
        let c = me.clone();
        crate::ui::release::on_close(&holder, move || {
            c.take();
        });
    }
    load();
    win.push(&page);
}
