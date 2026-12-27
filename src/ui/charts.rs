// SPDX-License-Identifier: GPL-3.0-only
//! A printer's temperature history as Bambuddy recorded it (PrinterChartsScreen.kt, HistoryChart.kt):
//! nozzle, bed and chamber with their targets, and the humidity and temperature inside AMS units that
//! report them.

use std::rc::Rc;

use adw::prelude::*;

use crate::api::{self, ApiError};
use crate::fmt;
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

/// One reading; `target` is the set temperature, when there is one.
#[derive(Clone, Copy)]
pub struct Point {
    pub at_ms: i64,
    pub value: Option<f64>,
    pub target: Option<f64>,
}

fn nice_step(raw: f64) -> f64 {
    [1.0, 2.0, 5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0].into_iter().find(|s| *s >= raw).unwrap_or(500.0)
}

/// Keeps at most `max` points, taking the highest reading of each bucket so peaks stay visible.
fn downsample(points: &[Point], max: usize) -> Vec<Point> {
    if points.len() <= max {
        return points.to_vec();
    }
    let bucket = points.len().div_ceil(max);
    points.chunks(bucket).map(|c| *c.iter().max_by(|a, b| a.value.unwrap_or(f64::MIN).partial_cmp(&b.value.unwrap_or(f64::MIN)).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(&c[0])).collect()
}

fn label_of(v: f64, unit: &str) -> String {
    if v >= 10.0 || v == v.floor() { format!("{}{unit}", v as i64) } else { format!("{}{unit}", fmt::decimal(&format!("{v:.1}"))) }
}

/// A line chart: the reading solid, the target dashed, the scale on the left and times underneath.
/// Gaps longer than a tenth of the window break the line.
pub fn chart(points: &[Point], from: i64, to: i64, color: gtk::gdk::RGBA, unit: &'static str, start_at_zero: bool, description: &str) -> gtk::Widget {
    let shown = Rc::new(downsample(points, 480));
    let values: Vec<f64> = shown.iter().flat_map(|p| [p.value, p.target.filter(|t| *t > 0.0)]).flatten().collect();
    let raw_min = if start_at_zero { 0.0 } else { values.iter().cloned().fold(f64::INFINITY, f64::min).min(f64::MAX) };
    let raw_min = if raw_min.is_finite() { raw_min } else { 0.0 };
    let raw_max = values.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let raw_max = if raw_max.is_finite() { raw_max } else { 1.0 };
    let step = nice_step((raw_max - raw_min).max(1.0) / 2.0);
    let low = (raw_min / step).floor() * step;
    let high = (low + step).max((raw_max * 1.05 / step).ceil() * step);
    let b = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let labels = gtk::Box::new(gtk::Orientation::Vertical, 0);
    labels.set_size_request(36, -1);
    for (i, v) in [high, (high + low) / 2.0, low].into_iter().enumerate() {
        let l = gtk::Label::builder().label(label_of(v, unit)).xalign(1.0).vexpand(i == 1).css_classes(["caption", "dim-label"]).build();
        if i == 1 {
            l.set_valign(gtk::Align::Center);
        }
        labels.append(&l);
    }
    row.append(&labels);
    let area = gtk::DrawingArea::new();
    crate::theme::redraw_on_change(&area);
    area.set_content_height(140);
    area.set_hexpand(true);
    area.update_property(&[gtk::accessible::Property::Description(description)]);
    let s2 = shown.clone();
    area.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        let grid = crate::theme::muted();
        for i in 0..3 {
            let y = (h * i as f64 / 2.0).clamp(0.5, h - 0.5);
            cr.set_source_rgba(grid.red() as f64, grid.green() as f64, grid.blue() as f64, if i == 2 { 0.5 } else { 0.25 });
            cr.set_line_width(1.0);
            cr.move_to(0.0, y);
            cr.line_to(w, y);
            cr.stroke().ok();
        }
        if to <= from {
            return;
        }
        let span = (to - from) as f64;
        let max_gap = (to - from) / 10;
        let plot = |pick: &dyn Fn(&Point) -> Option<f64>, alpha: f64, dashed: bool| {
            cr.set_source_rgba(color.red() as f64, color.green() as f64, color.blue() as f64, alpha);
            cr.set_line_width(2.0);
            cr.set_line_cap(gtk::cairo::LineCap::Round);
            if dashed { cr.set_dash(&[6.0, 5.0], 0.0) } else { cr.set_dash(&[], 0.0) }
            let mut started = false;
            let mut last = i64::MIN;
            for p in s2.iter() {
                let v = pick(p);
                if v.is_none() || p.at_ms < from || p.at_ms > to || (started && p.at_ms - last > max_gap) {
                    started = false;
                }
                let Some(v) = v else { continue };
                if p.at_ms < from || p.at_ms > to {
                    continue;
                }
                let x = (p.at_ms - from) as f64 / span * w;
                let y = h - ((v.clamp(low, high) - low) / (high - low)) * h;
                if started { cr.line_to(x, y) } else { cr.move_to(x, y) }
                started = true;
                last = p.at_ms;
            }
            cr.stroke().ok();
        };
        plot(&|p| p.target.filter(|t| *t > 0.0), 0.55, true);
        plot(&|p| p.value, 1.0, false);
    });
    row.append(&area);
    b.append(&row);
    let days = to - from > 26 * 3_600_000;
    let time = |ms: i64| gtk::glib::DateTime::from_unix_local(ms / 1000).ok().map(|d| crate::i18n::format_date(&d, if days { "%a %H:%M" } else { "%H:%M" })).unwrap_or_default();
    let times = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    times.set_margin_start(42);
    // (Day and time below each other when three of them don't fit beside each other: large text.)
    for (ms, x, justify) in [(from, 0.0, gtk::Justification::Left), ((from + to) / 2, 0.5, gtk::Justification::Center), (to, 1.0, gtk::Justification::Right)] {
        times.append(&gtk::Label::builder().label(time(ms)).xalign(x).yalign(0.0).hexpand(true).wrap(true).justify(justify).css_classes(["caption", "dim-label"]).build());
    }
    b.append(&times);
    b.upcast()
}

fn stats(min: Option<f64>, avg: Option<f64>, max: Option<f64>, unit: &str) -> gtk::Label {
    let v = |x: f64| format!("{}{unit}", x as i64);
    let mut parts = vec![];
    if let Some(m) = min {
        parts.push(f("Lowest {a0}", &[("a0", &v(m))]));
    }
    if let Some(m) = avg {
        parts.push(f("Average {a0}", &[("a0", &v(m))]));
    }
    if let Some(m) = max {
        parts.push(f("Highest {a0}", &[("a0", &v(m))]));
    }
    widgets::meta_row(&parts, &[])
}

fn card_group(title: &str, content: &gtk::Box) -> gtk::Box {
    let g = Group::new(Some(title));
    content.add_css_class("ctrl-card");
    content.add_css_class("card-margin");
    g.root.insert_child_after(content, g.root.first_child().as_ref());
    g.list.set_visible(false);
    g.root
}

pub fn open(win: &Window, id: i64) {
    let name = crate::live::printer(id).map(|p| p.name()).unwrap_or_default();
    // AMS units that report humidity; the AMS lite doesn't, so it has no history to show.
    let ams_ids: Vec<i64> = crate::live::printer(id).and_then(|p| p.status).and_then(|s| s.ams).unwrap_or_default().into_iter().filter(|u| u.humidity.is_some()).map(|u| u.id).collect();
    let body = widgets::column();
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let load: Rc<dyn Fn(i64)> = {
        let holder = holder.clone();
        Rc::new(move |hours: i64| {
            widgets::clear_box(&holder);
            holder.append(&widgets::loading());
            let (holder, ams_ids) = (holder.clone(), ams_ids.clone());
            rt::spawn_local(async move {
                let ids = ams_ids.clone();
                let r = rt::run(async move {
                    let api = api::bambuddy()?;
                    let heaters = api.sensor_history(id, hours).await?;
                    let mut ams = vec![];
                    for a in ids {
                        if let Ok(h) = api.ams_history(id, a, hours).await {
                            ams.push(h);
                        }
                    }
                    Ok::<_, ApiError>((heaters, ams))
                })
                .await;
                widgets::clear_box(&holder);
                let now = fmt::now_ms();
                let from = now - hours * 3_600_000;
                match r {
                    Err(e) => {
                        let msg = if e.is_forbidden() { t("This API key can't read printer history. Edit the key in Bambuddy and turn on \"Read Status\".").to_string() } else { e.message() };
                        holder.append(&widgets::empty("dialog-warning-symbolic", t("Couldn't load this"), Some(&msg)));
                    }
                    Ok((heaters, ams)) => {
                        let heaters: Vec<_> = heaters.into_iter().filter(|s| s.data.iter().any(|p| p.value.is_some())).collect();
                        let ams: Vec<_> = ams.into_iter().filter(|h| h.data.iter().any(|p| p.1.is_some() || p.2.is_some())).collect();
                        if heaters.is_empty() && ams.is_empty() {
                            holder.append(&widgets::empty("utilities-system-monitor-symbolic", t("No history for this time"), Some(t("Bambuddy records temperatures while it's connected to the printer. Try a longer time, or check back after the printer has been on for a while."))));
                            return;
                        }
                        for s in heaters {
                            let title = match s.sensor_kind.as_str() {
                                "nozzle" => t("Nozzle"),
                                "nozzle_2" => t("Left nozzle"),
                                "bed" => t("Bed"),
                                "chamber" => t("Chamber"),
                                _ => t("Sensor"),
                            };
                            let color = match s.sensor_kind.as_str() {
                                "bed" => crate::theme::text(),
                                "chamber" => crate::theme::warning(),
                                "nozzle_2" => crate::theme::muted(),
                                _ => crate::theme::accent_text(),
                            };
                            let points: Vec<Point> = s.data.iter().map(|p| Point { at_ms: p.at_ms, value: p.value, target: p.target }).collect();
                            let c = gtk::Box::new(gtk::Orientation::Vertical, 8);
                            c.append(&stats(s.min, s.avg, s.max, "°"));
                            c.append(&chart(&points, from, now, color, "°", true, &f("{a0} history chart", &[("a0", &title)])));
                            if points.iter().any(|p| p.target.unwrap_or(0.0) > 0.0) {
                                c.append(&widgets::text(t("The dashed line is the target temperature."), &["dim-label", "caption"]));
                            }
                            holder.append(&card_group(title, &c));
                        }
                        for h in ams {
                            let title = fmt::ams_unit_name(h.ams_id);
                            let c = gtk::Box::new(gtk::Orientation::Vertical, 8);
                            let hum: Vec<Point> = h.data.iter().map(|p| Point { at_ms: p.0, value: p.1, target: None }).collect();
                            let tmp: Vec<Point> = h.data.iter().map(|p| Point { at_ms: p.0, value: p.2, target: None }).collect();
                            if hum.iter().any(|p| p.value.is_some()) {
                                c.append(&widgets::label(t("Humidity")));
                                c.append(&stats(h.min_humidity, h.avg_humidity, h.max_humidity, "%"));
                                c.append(&chart(&hum, from, now, gtk::gdk::RGBA::new(0.369, 0.694, 0.910, 1.0), "%", false, &f("{a0} history chart", &[("a0", &title)])));
                            }
                            if tmp.iter().any(|p| p.value.is_some()) {
                                c.append(&widgets::label(t("Temperature")));
                                c.append(&stats(h.min_temperature, h.avg_temperature, h.max_temperature, "°"));
                                c.append(&chart(&tmp, from, now, crate::theme::warning(), "°", false, &f("{a0} history chart", &[("a0", &title)])));
                            }
                            holder.append(&card_group(&title, &c));
                        }
                        let foot = widgets::text(t("Recorded by Bambuddy, which keeps up to a week. The AMS lite has no humidity or temperature sensor, so it has no history here."), &["dim-label", "caption"]);
                        foot.set_margin_start(22);
                        foot.set_margin_end(22);
                        foot.set_margin_top(8);
                        holder.append(&foot);
                    }
                }
            });
        })
    };
    let l2 = load.clone();
    body.append(&widgets::chips(vec![(1i64, t("1 hour").to_string()), (6, t("6 hours").to_string()), (24, t("24 hours").to_string()), (168, t("7 days").to_string())], Some(6), move |h| l2(h)));
    body.append(&holder);
    load(6);
    let (page, _) = widgets::page(f("Temperature history · {a0}", &[("a0", &name)]).trim().trim_end_matches('·').trim(), &widgets::scroll(&body));
    win.push(&page);
}
