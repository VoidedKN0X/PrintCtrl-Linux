// SPDX-License-Identifier: GPL-3.0-only
//! Bambuddy's projects (ProjectsScreen.kt, ProjectScreen.kt): what each is for, how far along it is,
//! its files, prints, parts list, costs and timeline. Read-only: projects are made on Bambuddy's page.

use std::rc::Rc;

use adw::prelude::*;

use crate::api::bambuddy::parse_instant;
use crate::api::more::{ProjectBrief, ProjectStats};
use crate::api::{self, ApiError};
use crate::data::servers::Kind;
use crate::fmt;
use crate::i18n::{f, t};
use crate::live;
use crate::rt;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

fn error_text(e: ApiError) -> String {
    if e.is_forbidden() { t("Seeing projects needs \"Read Status\" on the API key. Turn it on for the key in Bambuddy (Settings › API Keys).").to_string() } else { e.message() }
}

fn status_label(s: &str) -> &'static str {
    match s.to_lowercase().as_str() {
        "completed" => t("Completed"),
        "archived" => t("Archived"),
        _ => t("Active"),
    }
}

fn priority_label(p: &str) -> Option<&'static str> {
    match p.to_lowercase().as_str() {
        "low" => Some(t("Low priority")),
        "high" => Some(t("High priority")),
        "urgent" => Some(t("Urgent")),
        _ => None,
    }
}

fn status_class(s: &str) -> &'static str {
    match s.to_lowercase().as_str() {
        "completed" => "ok-text",
        "archived" => "muted",
        _ => "accent-text",
    }
}

/// "Due 30 Oct 2026", or "Overdue since …" for an active project past its date.
fn due_text(iso: Option<&str>, status: &str) -> Option<String> {
    let ms = parse_instant(iso?)?;
    let text = fmt::date(ms);
    let today = gtk::glib::DateTime::now_local().ok().and_then(|n| gtk::glib::DateTime::from_local(n.year(), n.month(), n.day_of_month(), 0, 0, 0.0).ok()).map(|d| d.to_unix() * 1000).unwrap_or(0);
    let overdue = status.eq_ignore_ascii_case("active") && ms < today;
    Some(if overdue { f("Overdue since {a0}", &[("a0", &text)]) } else { f("Due {a0}", &[("a0", &text)]) })
}

fn pct(v: Option<f64>) -> Option<i64> {
    v.map(|x| x.round().clamp(0.0, 100.0) as i64)
}

/// The target behind Bambuddy's numbers: done plus what's left, or worked back from the percentage.
fn target_of(done: i64, remaining: Option<i64>, percent: f64) -> i64 {
    match remaining {
        Some(r) if r > 0 => done + r,
        _ if percent > 0.0 => ((done as f64 * 100.0 / percent).round() as i64).max(1),
        _ => done.max(1),
    }
}

fn color_dot(hex: Option<&str>) -> crate::ui::widgets::Swatch {
    let colors: Vec<String> = hex.map(|h| vec![h.to_string()]).unwrap_or_default();
    widgets::swatch(&colors, 12, 4.0, false)
}

fn project_card(win: &Window, p: &ProjectBrief) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let (o, pic) = crate::ui::images::thumb(56, "folder-symbolic");
    if let Some(api) = api::client(Kind::Bambuddy) {
        let u = if p.cover_image_filename.is_some() { Some(api.project_cover_url(p.id)) } else { p.thumb_archive.map(|a| api.url(&format!("archives/{a}/thumbnail"), &[])) };
        if let Some(u) = u {
            crate::ui::images::load_thumb(&api, u, "", &o, &pic);
        }
    }
    b.append(&o);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 3);
    texts.set_hexpand(true);
    let title = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    title.append(&color_dot(p.color.as_deref()));
    title.append(&gtk::Label::builder().label(&p.name).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["job-title"]).build());
    texts.append(&title);
    if let Some(d) = p.description.clone().filter(|d| !d.trim().is_empty()) {
        texts.append(&gtk::Label::builder().label(d).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["caption", "dim-label"]).build());
    }
    let mut status = vec![status_label(&p.status).to_string()];
    if let Some(pr) = priority_label(&p.priority) {
        status.push(pr.to_string());
    }
    texts.append(&gtk::Label::builder().label(status.join("  ·  ")).xalign(0.0).css_classes(["caption", status_class(&p.status)]).build());
    let target = p.target_count.filter(|t| *t > 0);
    if let Some(tg) = target {
        texts.append(&widgets::progress(p.progress_percent.unwrap_or(p.archive_count as f64 * 100.0 / tg as f64) / 100.0, "accent"));
    }
    let mut meta = vec![match target {
        Some(tg) => f("{a0} of {a1} prints", &[("a0", &p.archive_count), ("a1", &tg)]),
        None => f("{a0} done", &[("a0", &p.completed_count)]),
    }];
    if p.failed_count > 0 {
        meta.push(f("{a0} failed", &[("a0", &p.failed_count)]));
    }
    if p.queue_count > 0 {
        meta.push(f("{a0} queued", &[("a0", &p.queue_count)]));
    }
    if p.child_count > 0 {
        meta.push(f("{a0} sub-projects", &[("a0", &p.child_count)]));
    }
    if let Some(d) = due_text(p.due_date.as_deref(), &p.status) {
        meta.push(d);
    }
    texts.append(&widgets::meta_row(&meta, &[]));
    b.append(&texts);
    let (w, id) = (win.clone(), p.id);
    widgets::card(&b, Some(Box::new(move || open_project(&w, id))))
}

pub fn open(win: &Window) {
    let body = widgets::column();
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let list: Rc<std::cell::RefCell<Option<Vec<ProjectBrief>>>> = Rc::new(std::cell::RefCell::new(None));
    let filter = Rc::new(std::cell::RefCell::new(Some("active".to_string())));
    let render: Rc<dyn Fn()> = {
        let (w, holder, list, filter) = (win.clone(), holder.clone(), list.clone(), filter.clone());
        Rc::new(move || {
            let Some(all) = list.borrow().clone() else { return };
            widgets::clear_box(&holder);
            if all.is_empty() {
                holder.append(&widgets::empty("folder-symbolic", t("No projects"), Some(t("Projects group prints, files and parts for something you're making. Create them on Bambuddy's web page; they show up here."))));
                return;
            }
            let fl = filter.borrow().clone();
            let matching: Vec<&ProjectBrief> = all.iter().filter(|p| fl.as_deref().is_none_or(|s| p.status.eq_ignore_ascii_case(s))).collect();
            let ids: Vec<i64> = matching.iter().map(|p| p.id).collect();
            // Sub-projects are listed on their parent's page, unless the parent isn't in this list.
            let shown: Vec<&&ProjectBrief> = matching.iter().filter(|p| p.parent_id.is_none_or(|pid| !ids.contains(&pid))).collect();
            if shown.is_empty() {
                holder.append(&widgets::empty("folder-symbolic", t("No projects"), Some(t("No projects with this status."))));
                return;
            }
            for p in shown {
                holder.append(&project_card(&w, p));
            }
            let note = widgets::text(t("Creating and editing projects isn't in PrintCtrl yet: do it on Bambuddy's web page."), &["dim-label", "caption"]);
            note.set_margin_start(22);
            note.set_margin_end(22);
            note.set_margin_top(8);
            holder.append(&note);
        })
    };
    let r2 = render.clone();
    let f2 = filter.clone();
    body.append(&widgets::chips(
        vec![(Some("active".to_string()), t("Active").to_string()), (Some("completed".into()), t("Completed").into()), (Some("archived".into()), t("Archived").into()), (None, t("All").into())],
        Some(Some("active".to_string())),
        move |v| {
            f2.replace(v);
            r2();
        },
    ));
    body.append(&holder);
    holder.append(&widgets::loading());
    {
        let (holder, list, render) = (holder.clone(), list.clone(), render.clone());
        rt::spawn_local(async move {
            match rt::run(async move { api::bambuddy()?.projects().await }).await {
                Ok(l) => {
                    list.replace(Some(l));
                    render();
                }
                Err(e) => {
                    widgets::clear_box(&holder);
                    holder.append(&widgets::empty("dialog-warning-symbolic", t("Couldn't load this"), Some(&error_text(e))));
                }
            }
        });
    }
    let (page, _) = widgets::page(t("Projects"), &widgets::scroll(&body));
    win.push(&page);
}

fn progress_row(title: &str, value: &str, percent: i64) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.set_margin_start(16);
    b.set_margin_end(16);
    b.set_margin_top(8);
    b.set_margin_bottom(8);
    let h = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    h.append(&gtk::Label::builder().label(title).xalign(0.0).hexpand(true).build());
    h.append(&gtk::Label::builder().label(format!("{value}  ·  {percent}%")).css_classes(["data"]).build());
    b.append(&h);
    b.append(&widgets::progress(percent as f64 / 100.0, "accent"));
    b
}

pub fn open_project(win: &Window, id: i64) {
    let body = widgets::column();
    body.append(&widgets::loading());
    let (page, _) = widgets::page(t("Projects"), &widgets::scroll(&body));
    win.push(&page);
    let (w, body2, page2) = (win.clone(), body.clone(), page.clone());
    rt::spawn_local(async move {
        let r = rt::run(async move {
            let api = api::bambuddy()?;
            // The project itself must load; the rest is shown when it can be.
            let p = api.project(id).await?;
            let archives = api.project_archives(id).await.unwrap_or_default();
            let mut files = api.project_files(id).await.unwrap_or_default();
            files.sort_by_key(|f| f.name().to_lowercase());
            let runs = api.project_file_progress(id).await.unwrap_or_default();
            let bom = api.project_bom(id).await.unwrap_or_default();
            let timeline = api.project_timeline(id).await.unwrap_or_default();
            let cur = api.currency().await;
            Ok::<_, ApiError>((api, p, archives, files, runs, bom, timeline, cur))
        })
        .await;
        widgets::clear_box(&body2);
        let (api, p, archives, files, runs, bom, timeline, cur) = match r {
            Ok(x) => x,
            Err(e) => {
                body2.append(&widgets::empty("dialog-warning-symbolic", t("Couldn't load this"), Some(&error_text(e))));
                return;
            }
        };
        let c = prefs_currency(cur);
        let cur = c.as_deref();
        page2.set_title(&p.name);
        if p.cover_image_filename.is_some() {
            let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).css_classes(["preview-large"]).build();
            pic.set_size_request(-1, 160);
            pic.set_margin_start(12);
            pic.set_margin_end(12);
            crate::ui::images::load(&api, api.project_cover_url(p.id), "", &pic, None);
            body2.append(&pic);
        }
        let head = gtk::Box::new(gtk::Orientation::Vertical, 4);
        head.set_margin_start(18);
        head.set_margin_end(18);
        head.set_margin_top(8);
        let title = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        title.append(&color_dot(p.color.as_deref()));
        title.append(&gtk::Label::builder().label(&p.name).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(3).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["title-2"]).build());
        head.append(&title);
        let mut st = vec![status_label(&p.status).to_string()];
        if let Some(pr) = priority_label(&p.priority) {
            st.push(pr.to_string());
        }
        if let Some(d) = due_text(p.due_date.as_deref(), &p.status) {
            st.push(d);
        }
        head.append(&gtk::Label::builder().label(st.join("  ·  ")).xalign(0.0).css_classes(["caption", status_class(&p.status)]).build());
        if let (Some(parent), Some(pid)) = (p.parent_name.clone(), p.parent_id) {
            let b = gtk::Button::builder().label(f("Part of {a0}", &[("a0", &parent)])).css_classes(["flat", "accent-text"]).halign(gtk::Align::Start).build();
            let w2 = w.clone();
            b.connect_clicked(move |_| open_project(&w2, pid));
            head.append(&b);
        }
        if let Some(d) = p.description.clone().filter(|d| !d.trim().is_empty()) {
            head.append(&widgets::text(&d, &[]));
        }
        body2.append(&head);
        // Progress towards the targets, as Bambuddy works it out (the whole tree with sub-projects).
        let stats: Vec<&ProjectStats> = [p.rollup_stats.as_ref(), p.stats.as_ref()].into_iter().flatten().collect();
        let plates_from = stats.iter().find(|s| s.progress_percent.is_some());
        let parts_from = stats.iter().find(|s| s.parts_progress_percent.is_some());
        if plates_from.is_some() || parts_from.is_some() {
            let g = Group::new(Some(t("Progress")));
            if let Some(s) = plates_from {
                let pc = s.progress_percent.unwrap_or(0.0);
                g.add(&progress_row(t("Prints"), &f("{a0} of {a1} prints", &[("a0", &s.total_archives), ("a1", &target_of(s.total_archives, s.remaining_prints, pc))]), pct(Some(pc)).unwrap_or(0)));
            }
            if let Some(s) = parts_from {
                let pc = s.parts_progress_percent.unwrap_or(0.0);
                g.add(&progress_row(t("Parts"), &f("{a0} of {a1} parts", &[("a0", &s.completed_prints), ("a1", &target_of(s.completed_prints, s.remaining_parts, pc))]), pct(Some(pc)).unwrap_or(0)));
            }
            body2.append(&g.root);
        }
        if let Some(s) = p.rollup_stats.as_ref().or(p.stats.as_ref()) {
            let g = Group::new(Some(t("Overview")));
            g.add(&widgets::value_row(t("Done"), &s.completed_prints.to_string()));
            if s.failed_prints > 0 {
                g.add(&widgets::value_row(t("Failed"), &s.failed_prints.to_string()));
            }
            if s.in_progress_prints > 0 {
                g.add(&widgets::value_row(t("Printing now"), &s.in_progress_prints.to_string()));
            }
            if s.queued_prints > 0 {
                g.add(&widgets::value_row(t("Queued"), &s.queued_prints.to_string()));
            }
            if s.total_print_time_hours > 0.0 {
                g.add(&widgets::value_row(t("Print time"), &fmt::minutes((s.total_print_time_hours * 60.0).round() as i64)));
            }
            if s.total_filament_grams > 0.0 {
                let gr = s.total_filament_grams;
                g.add(&widgets::value_row(t("Filament"), &if gr >= 1000.0 { format!("{} kg", fmt::decimal(&format!("{:.2}", gr / 1000.0))) } else { fmt::grams(gr) }));
            }
            if s.estimated_cost > 0.0 || s.total_energy_cost > 0.0 {
                g.add(&widgets::value_row(t("Cost"), &f("{a0} filament · {a1} electricity", &[("a0", &fmt::money(s.estimated_cost, cur)), ("a1", &fmt::money(s.total_energy_cost, cur))])));
            }
            if s.bom_cost > 0.0 {
                g.add(&widgets::value_row(t("Parts to buy"), &fmt::money(s.bom_cost, cur)));
            }
            if let Some(budget) = p.budget.filter(|b| *b > 0.0) {
                let spent = s.estimated_cost + s.total_energy_cost + s.bom_cost;
                g.add(&widgets::value_row(t("Budget"), &f("{a0} of {a1}", &[("a0", &fmt::money(spent, cur)), ("a1", &fmt::money(budget, cur))])));
            }
            body2.append(&g.root);
        }
        let notes = p.notes.clone().filter(|n| !n.trim().is_empty());
        let tags = p.tags.clone().filter(|n| !n.trim().is_empty());
        let link = p.url.clone().filter(|u| u.starts_with("http://") || u.starts_with("https://"));
        if notes.is_some() || tags.is_some() || link.is_some() {
            let g = Group::new(None);
            if let Some(n) = notes {
                g.add(&widgets::row(t("Notes"), Some(&n), None));
            }
            if let Some(tg) = tags {
                g.add(&widgets::row(t("Tags"), Some(&tg.split(',').map(|x| x.trim()).filter(|x| !x.is_empty()).collect::<Vec<_>>().join("  ·  ")), None));
            }
            if let Some(u) = link {
                let w2 = w.clone();
                g.add(&widgets::nav_row(t("Link"), Some(&u.clone()), Some("web-browser-symbolic"), move || widgets::open_url(&w2, &u)));
            }
            body2.append(&g.root);
        }
        if !p.children.is_empty() {
            let g = Group::new(Some(t("Sub-projects")));
            for ch in &p.children {
                let mut meta = vec![status_label(&ch.status).to_string()];
                if let Some(pc) = pct(ch.progress_percent) {
                    meta.push(format!("{pc}%"));
                }
                meta.push(f("{a0} done", &[("a0", &ch.completed_prints)]));
                let (w2, cid) = (w.clone(), ch.id);
                let r = widgets::nav_row(&ch.name, Some(&meta.join("  ·  ")), None, move || open_project(&w2, cid));
                r.add_prefix(&color_dot(ch.color.as_deref()));
                g.add(&r);
            }
            body2.append(&g.root);
        }
        if !files.is_empty() {
            let g = Group::new(Some(t("Files"))).with_footer(t("Files in the library folders linked to this project, with how often each was printed. Tap one to print it."));
            for file in &files {
                let n = runs.iter().find(|r| r.0 == file.id).map(|r| r.1).unwrap_or(0);
                let mut meta = vec![];
                if !file.file_type.trim().is_empty() {
                    meta.push(file.file_type.to_uppercase());
                }
                if let Some(s) = file.print_time_seconds {
                    meta.push(fmt::seconds(s));
                }
                if let Some(gr) = file.filament_used_grams {
                    meta.push(fmt::grams(gr));
                }
                if n > 0 {
                    meta.push(f("{a0}× printed", &[("a0", &n)]));
                }
                if !file.printable() && file.sliceable() {
                    meta.push(t("Needs slicing").to_string());
                }
                let (w2, fid) = (w.clone(), file.id);
                let r = widgets::nav_row(&file.name(), Some(&meta.join("  ·  ")), None, move || crate::ui::send::open(&w2, fid, false));
                let (o, pic) = crate::ui::images::thumb(40, "package-x-generic-symbolic");
                if let Some(u) = api.library_thumbnail_url(file) {
                    crate::ui::images::load_thumb(&api, u, "", &o, &pic);
                }
                r.add_prefix(&o);
                g.add(&r);
            }
            body2.append(&g.root);
        }
        if !archives.is_empty() {
            let g = Group::new(Some(t("Prints")));
            if archives.len() >= 100 {
                g.set_footer(Some(&f("Showing the latest {a0} prints.", &[("a0", &100)])));
            }
            for a in &archives {
                let o = crate::ui::archive::Outcome::of(&a.status);
                let mut meta = vec![if o == crate::ui::archive::Outcome::Printing { t("Printing now").to_string() } else { o.label().to_string() }];
                if let Some(d) = a.completed_at.as_deref().or(a.started_at.as_deref()).or(a.created_at.as_deref()).and_then(parse_instant) {
                    meta.push(fmt::clock(d));
                }
                if let Some(s) = a.actual_time_seconds.or(a.print_time_seconds) {
                    meta.push(fmt::seconds(s));
                }
                if let Some(gr) = a.filament_used_grams {
                    meta.push(fmt::grams(gr));
                }
                if let Some(n) = a.printer_id.and_then(live::printer).map(|p| p.name()) {
                    meta.push(n);
                }
                let (w2, aid) = (w.clone(), a.id);
                let r = widgets::nav_row(&a.name(), Some(&meta.join("  ·  ")), None, move || crate::ui::archive::open_detail(&w2, aid));
                let (o2, pic) = crate::ui::images::thumb(40, "package-x-generic-symbolic");
                if let Some(u) = api.archive_thumbnail_url(a) {
                    crate::ui::images::load_thumb(&api, u, "", &o2, &pic);
                }
                r.add_prefix(&o2);
                g.add(&r);
            }
            body2.append(&g.root);
        }
        if !bom.is_empty() {
            let g = Group::new(Some(t("Parts")));
            for b in &bom {
                let done = b.is_complete || b.quantity_acquired >= b.quantity_needed;
                let mut meta = vec![f("{a0} of {a1}", &[("a0", &b.quantity_acquired), ("a1", &b.quantity_needed)])];
                if let Some(up) = b.unit_price.filter(|x| *x > 0.0) {
                    meta.push(f("{a0} each", &[("a0", &fmt::money(up, cur))]));
                }
                if let Some(an) = &b.archive_name {
                    meta.push(an.clone());
                }
                if let Some(rm) = b.remarks.clone().filter(|x| !x.trim().is_empty()) {
                    meta.push(rm);
                }
                let icon = if done { "object-select-symbolic" } else { "radio-symbolic" };
                let r = match b.sourcing_url.clone().filter(|u| u.starts_with("http://") || u.starts_with("https://")) {
                    Some(u) => {
                        let w2 = w.clone();
                        widgets::nav_row(&b.name, Some(&meta.join("  ·  ")), Some(icon), move || widgets::open_url(&w2, &u))
                    }
                    None => widgets::row(&b.name, Some(&meta.join("  ·  ")), Some(icon)),
                };
                if done {
                    r.add_css_class("accent-icon");
                }
                g.add(&r);
            }
            body2.append(&g.root);
        }
        if !timeline.is_empty() {
            let g = Group::new(Some(t("Timeline")));
            for e in timeline.iter().take(30) {
                let mut meta = vec![];
                if let Some(ms) = e.timestamp.as_deref().and_then(parse_instant) {
                    meta.push(fmt::clock(ms));
                }
                if let Some(d) = e.description.clone().filter(|d| !d.trim().is_empty()) {
                    meta.push(d);
                }
                let title = if e.title.trim().is_empty() { e.event_type.replace('_', " ") } else { e.title.clone() };
                g.add(&widgets::row(&title, Some(&meta.join("  ·  ")), None));
            }
            body2.append(&g.root);
        }
        let note = widgets::text(t("Creating and editing projects isn't in PrintCtrl yet: do it on Bambuddy's web page."), &["dim-label", "caption"]);
        note.set_margin_start(22);
        note.set_margin_end(22);
        note.set_margin_top(8);
        body2.append(&note);
    });
}

fn prefs_currency(server: Option<String>) -> Option<String> {
    let c = crate::data::prefs::load().currency;
    if c.is_empty() { server } else { Some(c) }
}
