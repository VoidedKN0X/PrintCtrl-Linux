// SPDX-License-Identifier: GPL-3.0-only
//! Settings › Notifications (NotificationsScreen.kt): the progress notification and first-layer
//! check, how alerts arrive (checks every 15 minutes, or instantly through your own ntfy server), and
//! what to be told about.

use std::rc::Rc;

use adw::prelude::*;

use crate::data::prefs;
use crate::i18n::{f, t};
use crate::notify::{self, PushState};
use crate::rt;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

fn update(change: impl FnOnce(&mut prefs::Prefs)) {
    prefs::update(change);
    crate::app::background_changed();
}

/// "ntfy.example.com" → "https://ntfy.example.com"; None when it isn't an http(s) address.
fn normalize_server(raw: &str) -> Option<String> {
    let s = raw.trim().trim_end_matches('/');
    if s.is_empty() {
        return None;
    }
    let s = if s.contains("://") { s.to_string() } else { format!("https://{s}") };
    let u = url::Url::parse(&s).ok()?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none_or(|h| h.is_empty()) {
        return None;
    }
    Some(s.trim_end_matches('/').to_string())
}

pub fn event_label(e: &str) -> &'static str {
    match e {
        "FINISHED" => t("Print finished"),
        "FAILED" => t("Print failed or stopped"),
        "PAUSED" => t("Print paused"),
        "HMS" => t("Printer errors"),
        "RUNOUT" => t("Filament runout and low filament"),
        "AMS" => t("AMS problems"),
        _ => t("AI failure detection"),
    }
}

fn fill(win: &Window, body: &gtk::Box, rebuild: &Rc<dyn Fn()>) {
    widgets::clear_box(body);
    let s = prefs::load();

    let g = Group::new(Some(t("While printing"))).with_footer(t("Starts when PrintCtrl sees a print running, and keeps PrintCtrl connected to Bambuddy until the print ends, also with the window closed."));
    g.add(&widgets::switch_row(t("Progress notification"), Some(t("Progress, time left, a camera picture and pause / stop, for as long as a print runs")), None, s.progress_notification, |on| update(|p| p.progress_notification = on)));
    g.add(&widgets::switch_row(t("First-layer check"), Some(t("A camera picture once the first layer is down, with pause and stop")), None, s.first_layer_check, |on| update(|p| p.first_layer_check = on)));
    body.append(&g.root);

    let g = Group::new(Some(t("Alerts"))).with_footer(t("Checking every 15 minutes needs nothing on the server, but alerts can come up to 15 minutes late. Through ntfy they arrive straight away; it needs your own ntfy server and a notification provider in Bambuddy, and PrintCtrl still checks every hour as a fallback. With alerts on, PrintCtrl keeps running in the background and starts when you log in."));
    {
        let r = rebuild.clone();
        let options = vec![
            (prefs::MODE_OFF.to_string(), t("Off").to_string()),
            (prefs::MODE_POLL.to_string(), t("Check every 15 minutes").to_string()),
            (prefs::MODE_PUSH.to_string(), t("Instantly, through ntfy").to_string()),
        ];
        g.add(&widgets::choice_row(win, t("When something happens"), None, options, s.notify_mode.clone(), move |m| {
            update(|p| {
                if m == prefs::MODE_PUSH && p.push_topic.is_empty() {
                    p.push_topic = notify::new_topic();
                }
                p.notify_mode = m;
            });
            if prefs::load().notify_on() {
                notify::check_now();
            }
            r();
        }));
    }
    body.append(&g.root);

    if s.notify_mode == prefs::MODE_PUSH {
        let push = Group::new(Some(t("ntfy"))).with_footer(t("Use your own ntfy server, or ntfy.sh. PrintCtrl listens on its own random topic there, so nothing goes through any other service."));
        let entry = widgets::entry_row(t("ntfy server"), &s.push_server);
        entry.set_input_purpose(gtk::InputPurpose::Url);
        entry.set_show_apply_button(true);
        {
            let (w, r) = (win.clone(), rebuild.clone());
            entry.connect_apply(move |e| match normalize_server(&e.text()) {
                Some(server) => {
                    update(|p| {
                        p.push_server = server;
                        if p.push_topic.is_empty() {
                            p.push_topic = notify::new_topic();
                        }
                    });
                    r();
                }
                None => w.toast(t("Enter the address of your ntfy server, like https://ntfy.example.com")),
            });
        }
        push.add(&entry);
        match s.push_endpoint() {
            None => push.add(&widgets::row(t("Get an address from ntfy"), Some(t("Enter your ntfy server above.")), None)),
            Some(endpoint) => {
                match notify::push_state() {
                    PushState::Unavailable => push.add(&widgets::row(t("ntfy temporarily unavailable"), Some(t("ntfy can't reach your ntfy server right now. The address stays the same, and alerts arrive again once it's back.")), Some("network-offline-symbolic"))),
                    PushState::Connecting | PushState::Off => push.add(&widgets::row(t("Waiting for ntfy…"), None, None)),
                    PushState::Connected => {}
                }
                let r = widgets::row(t("Address for Bambuddy"), Some(&endpoint), None);
                r.add_css_class("mono-subtitle");
                push.add(&r);
                let (w, e) = (win.clone(), endpoint.clone());
                push.add(&widgets::button_row(t("Copy address"), None, Some("edit-copy-symbolic"), move || widgets::copy(&w, &e)));
                let (w, e) = (win.clone(), endpoint.clone());
                push.add(&widgets::button_row(t("Send a test notification"), None, Some("mail-send-symbolic"), move || {
                    let (w, e) = (w.clone(), e.clone());
                    rt::spawn_local(async move {
                        let ok = rt::run(notify::send_test(e)).await;
                        w.toast(if ok { t("Sent. It should appear in a few seconds.") } else { t("Couldn't reach your ntfy server.") });
                    });
                }));
                let r2 = rebuild.clone();
                push.add(&widgets::button_row(t("New address"), Some(t("The old address stops working; paste the new one into Bambuddy")), Some("view-refresh-symbolic"), move || {
                    update(|p| p.push_topic = notify::new_topic());
                    r2();
                }));
            }
        }
        body.append(&push.root);
        let steps = widgets::text(t("In Bambuddy, open Settings › Notifications and add a provider of type Webhook. Paste the address above as the webhook URL, keep the payload format Generic, and turn off \"attach photo\" (pictures are too big for push messages). Then pick the events you want and send a test: it shows up here."), &["dim-label", "caption"]);
        steps.set_margin_start(22);
        steps.set_margin_end(22);
        steps.set_margin_top(8);
        body.append(&steps);
    }

    if s.notify_on() {
        let g = Group::new(Some(t("Tell me about")));
        for e in prefs::EVENTS {
            g.add(&widgets::switch_row(event_label(e), None, None, s.event_on(e), move |on| {
                update(|p| {
                    if on {
                        p.events.insert(e.to_string());
                    } else {
                        p.events.remove(e);
                    }
                });
            }));
        }
        g.add(&widgets::switch_row(t("AMS drying finished"), Some(t("When an AMS 2 Pro or AMS HT is done drying (worked out by PrintCtrl, also with push)")), None, s.drying_done, |on| update(|p| p.drying_done = on)));
        g.add(&widgets::switch_row(t("Spools running low"), Some(&f("When a Spoolman spool drops below {a0} g, checked with the alerts above and right after a print", &[("a0", &s.low_stock_grams)])), None, s.low_stock_alerts, |on| update(|p| p.low_stock_alerts = on)));
        body.append(&g.root);
    }

    let g = Group::new(Some(t("Running in the background"))).with_footer(if s.run_in_background {
        t("PrintCtrl checks your printers itself in the background, so it keeps running with the window closed while alerts are on or a print is followed, and starts when you log in.")
    } else {
        t("Off: PrintCtrl stops when you close it and doesn't start when you log in. No alerts, progress notification or drying timers while it's closed.")
    });
    {
        let r = rebuild.clone();
        g.add(&widgets::switch_row(t("Run in the background"), Some(t("Keeps PrintCtrl running after you close it, and starts it when you log in")), None, s.run_in_background, move |on| {
            update(|p| p.run_in_background = on);
            r();
        }));
    }
    body.append(&g.root);
}

pub fn open(win: &Window) {
    let body = widgets::column();
    let me: Rc<std::cell::RefCell<std::rc::Weak<dyn Fn()>>> = Rc::new(std::cell::RefCell::new(std::rc::Weak::<Box<dyn Fn()>>::new() as std::rc::Weak<dyn Fn()>));
    let rebuild: Rc<dyn Fn()> = {
        let (w, b, me) = (win.clone(), body.clone(), me.clone());
        Rc::new(move || {
            if let Some(r) = me.borrow().upgrade() {
                fill(&w, &b, &r);
            }
        })
    };
    me.replace(Rc::downgrade(&rebuild));
    rebuild();
    {
        // The watcher keeps the rebuild alive for as long as the page lives.
        let r = rebuild.clone();
        notify::watch(&body, move || r());
    }
    let (page, _) = widgets::page(t("Notifications"), &widgets::scroll(&body));
    win.push(&page);
}
