// SPDX-License-Identifier: GPL-3.0-only
//! First start and server setup (WelcomeScreen.kt, ServerSetupScreen.kt). Each address is tested
//! before saving: it must answer like Bambuddy or Spoolman, and Bambuddy must accept the API key. A
//! self-signed certificate can be trusted after checking its fingerprint; that exact certificate is
//! then pinned for that address. An address typed without http(s):// that has no HTTPS can use plain
//! HTTP after a warning.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use adw::prelude::*;

use crate::api::{Api, ApiError, tls};
use crate::data::servers::{self, Kind, Secrets, Server};
use crate::i18n::{f, p, t};
use crate::rt;
use crate::ui::widgets::{self};
use crate::ui::window::Window;

/// First start: pick which server to connect. Either one is enough.
pub fn welcome(win: &Window) -> adw::NavigationPage {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 14);
    body.set_margin_start(24);
    body.set_margin_end(24);
    body.set_margin_top(24);
    body.set_margin_bottom(24);
    body.append(&widgets::wordmark());
    body.append(&gtk::Label::builder().label("VKNXWORKS · CTRL").xalign(0.0).css_classes(["lock-brand"]).build());
    body.append(&widgets::text(t("Your Bambuddy printers and Spoolman spools in one app. Connect the server you use; you can add the other one later from the You page (tap your profile picture)."), &[]));
    if let Some(why) = crate::ui::backup_whole::why_empty(&servers::path(), false) {
        body.append(&widgets::text(why, &["error-text"]));
    }
    for (kind, icon, sub) in [(Kind::Bambuddy, "printer-symbolic", t("Printers, live camera, controls and errors")), (Kind::Spoolman, "package-x-generic-symbolic", t("Filament spools and what's left on them"))] {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        let ic = gtk::Image::builder().icon_name(icon).pixel_size(24).css_classes(["accent-text"]).valign(gtk::Align::Center).build();
        row.append(&ic);
        let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
        texts.set_hexpand(true);
        texts.append(&gtk::Label::builder().label(kind.name()).xalign(0.0).css_classes(["card-title"]).build());
        texts.append(&widgets::text(sub, &["dim-label", "caption"]));
        row.append(&texts);
        row.append(&gtk::Image::from_icon_name("go-next-symbolic"));
        let w = win.clone();
        let c = widgets::card(&row, Some(Box::new(move || open(&w, kind))));
        c.set_margin_start(0);
        c.set_margin_end(0);
        body.append(&c);
    }
    body.append(&widgets::text(t("Either server is enough on its own. PrintCtrl talks only to your servers, never to the printers directly."), &["dim-label", "caption"]));
    let clamp = adw::Clamp::builder().maximum_size(460).child(&body).build();
    let sc = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();
    let tv = adw::ToolbarView::new();
    let h = adw::HeaderBar::new();
    h.set_show_title(false);
    tv.add_top_bar(&h);
    tv.set_content(Some(&sc));
    adw::NavigationPage::builder().title("PrintCtrl").tag("home").child(&tv).build()
}

struct Ctx {
    win: Window,
    kind: Kind,
    existing: Option<Server>,
    address: adw::EntryRow,
    second: adw::EntryRow,
    key: adw::PasswordEntryRow,
    username: adw::EntryRow,
    password: adw::PasswordEntryRow,
    warn1: gtk::Label,
    warn2: gtk::Label,
    error: gtk::Label,
    result: gtk::Label,
    button: gtk::Button,
    spinner: adw::Spinner,
    pins: RefCell<BTreeMap<String, String>>,
    page: adw::NavigationPage,
}

/// Sets up (or edits) one server.
pub fn open(win: &Window, kind: Kind) {
    let existing = servers::get(kind);
    let bambuddy = kind == Kind::Bambuddy;
    let body = gtk::Box::new(gtk::Orientation::Vertical, 14);
    body.set_margin_start(18);
    body.set_margin_end(18);
    body.set_margin_bottom(24);
    body.append(&gtk::Label::builder().label(kind.name()).xalign(0.0).css_classes(["setup-title"]).build());
    body.append(&widgets::text(if bambuddy { t("Connect to your Bambuddy server with the address you'd open in a browser and an API key.") } else { t("Connect to your Spoolman server with the address you'd open in a browser.") }, &["dim-label"]));

    let scan = widgets::pill(t("Scan the QR code from Bambuddy"), Some("camera-photo-symbolic"), "", |_| {});
    crate::ui::fit::button(&scan);
    let scan_help = widgets::text(t("When you create an API key, Bambuddy shows a QR code for mobile apps. Scanning it fills in the address and key."), &["dim-label", "caption"]);
    if bambuddy {
        body.append(&scan);
        body.append(&scan_help);
    }

    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let address = adw::EntryRow::builder().title(t("Server address")).text(existing.as_ref().and_then(|s| s.addresses.first().cloned()).unwrap_or_default()).build();
    crate::ui::hint::fits(&address);
    address.set_input_purpose(gtk::InputPurpose::Url);
    list.append(&address);
    body.append(&list);
    let hint = widgets::text(if bambuddy { "bambuddy.lan:8000" } else { "spoolman.lan:7912" }, &["dim-label", "caption", "mono"]);
    body.append(&hint);
    let warn1 = widgets::text(t("Not encrypted (HTTP). Fine on your home network, risky anywhere else."), &["warning-text", "caption"]);
    body.append(&warn1);
    let list2 = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let second = adw::EntryRow::builder().title(t("Second address (optional)")).text(existing.as_ref().and_then(|s| s.addresses.get(1).cloned()).unwrap_or_default()).build();
    crate::ui::hint::fits(&second);
    second.set_input_purpose(gtk::InputPurpose::Url);
    list2.append(&second);
    body.append(&list2);
    let warn2 = widgets::text(t("Not encrypted (HTTP). Fine on your home network, risky anywhere else."), &["warning-text", "caption"]);
    body.append(&warn2);
    body.append(&widgets::text(t("For example your home address first and the one you use away from home second. PrintCtrl starts on the first address and never switches by itself: pick the one to use on the You page (tap your profile picture) under Address in use, and it stays on that address until you change it."), &["dim-label", "caption"]));

    let key = adw::PasswordEntryRow::builder().title(t("API key")).build();
    crate::ui::hint::fits(&key);
    let username = adw::EntryRow::builder().title(t("Username (optional)")).text(existing.as_ref().map(|s| s.username.clone()).unwrap_or_default()).build();
    crate::ui::hint::fits(&username);
    let password = adw::PasswordEntryRow::builder().title(t("Password (optional)")).build();
    crate::ui::hint::fits(&password);
    let secrets = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    if bambuddy {
        secrets.append(&key);
        body.append(&secrets);
        if existing.as_ref().is_some_and(|s| s.has_key) {
            body.append(&widgets::text(t(kept(kind, |s| &s.api_key)), &["dim-label", "caption"]));
        }
        body.append(&widgets::text(t("Create a key in Bambuddy under Settings › API Keys. Turn on Read Status to see your printers, and Control Printer to pause, resume and stop prints from here."), &["dim-label", "caption"]));
    } else {
        secrets.append(&username);
        secrets.append(&password);
        body.append(&secrets);
        if existing.as_ref().is_some_and(|s| s.has_password) {
            body.append(&widgets::text(t(kept(kind, |s| &s.password)), &["dim-label", "caption"]));
        }
        body.append(&widgets::text(t("Spoolman has no login of its own. Only fill these in if a reverse proxy in front of it asks for one."), &["dim-label", "caption"]));
    }
    let error = widgets::text("", &["error-text"]);
    error.set_visible(false);
    body.append(&error);
    let result = widgets::text("", &["accent-text"]);
    result.set_visible(false);
    body.append(&result);
    let spinner = adw::Spinner::builder().visible(false).halign(gtk::Align::Center).build();
    spinner.set_size_request(28, 28);
    body.append(&spinner);
    let button = widgets::cta(t("Test and save"), None, |_| {});
    crate::ui::fit::button(&button);
    body.append(&button);
    // Enter in the last field you need saves, like the keyboard's Go key on Android.
    {
        let rows: [adw::EntryRow; 5] = [address.clone(), second.clone(), key.clone().upcast(), username.clone(), password.clone().upcast()];
        for r in rows {
            let b = button.clone();
            r.connect_entry_activated(move |_| {
                if b.is_sensitive() && b.is_visible() {
                    b.emit_clicked();
                }
            });
        }
    }
    if existing.is_some() {
        let remove = gtk::Button::builder().css_classes(["flat", "destructive-action"]).build();
        remove.set_child(Some(&adw::ButtonContent::builder().icon_name("user-trash-symbolic").label(t("Remove this server")).build()));
        crate::ui::fit::button(&remove);
        let w = win.clone();
        remove.connect_clicked(move |_| {
            let w2 = w.clone();
            widgets::confirm(&w, if kind == Kind::Bambuddy { t("Remove Bambuddy?") } else { t("Remove Spoolman?") }, Some(t("PrintCtrl forgets the address and key. Nothing changes on the server.")), t("Remove"), true, move || {
                if let Err(e) = servers::remove(kind) {
                    w2.toast(&crate::plain::cause(&e.to_string()));
                    return;
                }
                // Pictures, printer and job names kept from this server go with it.
                crate::app::forget_server_data(kind);
                crate::notify::apply();
                if !servers::is_empty() {
                    w2.select_tab(if kind == Kind::Bambuddy { "spools" } else { "printers" });
                }
            });
        });
        body.append(&remove);
    }
    body.append(&widgets::text(t("Keys and passwords are stored encrypted on this phone and are only sent to this server."), &["dim-label", "caption"]));

    let clamp = adw::Clamp::builder().maximum_size(460).child(&body).build();
    let sc = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&clamp).build();
    let (page, _) = widgets::page(kind.name(), &sc);
    let ctx = Rc::new(Ctx {
        win: win.clone(),
        kind,
        pins: RefCell::new(existing.as_ref().map(|s| s.pins.clone()).unwrap_or_default()),
        existing,
        address,
        second,
        key,
        username,
        password,
        warn1,
        warn2,
        error,
        result,
        button: button.clone(),
        spinner,
        page: page.clone(),
    });
    let update = {
        let c = ctx.clone();
        move || {
            c.warn1.set_visible(c.address.text().trim().to_lowercase().starts_with("http://"));
            c.warn2.set_visible(c.second.text().trim().to_lowercase().starts_with("http://"));
            c.button.set_sensitive(!c.address.text().trim().is_empty() && !c.spinner.is_visible());
        }
    };
    update();
    for e in [&ctx.address, &ctx.second] {
        let u = update.clone();
        e.connect_changed(move |_| u());
    }
    {
        let c = ctx.clone();
        button.connect_clicked(move |_| attempt(&c));
    }
    {
        let c = ctx.clone();
        scan.connect_clicked(move |_| {
            let c2 = c.clone();
            crate::ui::qr::scan(&c.win, t("Scan the QR code from Bambuddy"), t("Point the camera at the QR code Bambuddy shows with the new API key."), move |data| {
                match parse_bambuddy_qr(&String::from_utf8_lossy(&data)) {
                    Some((url, key)) => {
                        c2.address.set_text(&url);
                        c2.key.set_text(&key);
                        c2.result.set_label(t("Address and key filled in. Tap Test and save."));
                        c2.result.set_visible(true);
                    }
                    None => c2.win.toast(t("That isn't Bambuddy's API key code.")),
                }
            });
        });
    }
    win.push(&page);
}

/// The QR code Bambuddy shows when an API key is created: bambuddy://config?v=1&url=…&key=…
pub fn parse_bambuddy_qr(text: &str) -> Option<(String, String)> {
    let u = url::Url::parse(text.trim()).ok()?;
    if u.scheme() != "bambuddy" || u.host_str() != Some("config") {
        return None;
    }
    let get = |k: &str| u.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.trim().to_string());
    let address = get("url").filter(|a| servers::has_scheme(a))?;
    let key = get("key").filter(|k| !k.is_empty() && k.len() <= 512 && !k.chars().any(char::is_whitespace))?;
    Some((address.trim_end_matches('/').to_string(), key))
}

enum Outcome {
    Ok(String),
    Failed(String),
    /// HTTPS didn't work for an address typed without http(s)://; plain HTTP may.
    OfferHttp(usize, String),
    /// The certificate isn't trusted: show it so the user can pin it.
    OfferTrust(tls::CertInfo, String),
}

fn set_busy(c: &Ctx, busy: bool) {
    c.spinner.set_visible(busy);
    c.button.set_visible(!busy);
}

fn show_error(c: &Ctx, text: &str) {
    c.error.set_label(text);
    c.error.set_visible(!text.is_empty());
}

const GONE: &str = "This can't be read any more. Enter it again.";

/// What stands below the field of a saved key or password.
fn kept(kind: Kind, part: fn(&servers::Secrets) -> &String) -> &'static str {
    let s = servers::secrets(kind);
    if part(&s).is_empty() && !servers::unread(kind) && !servers::shut(kind, &s) { GONE } else { "Saved. Leave empty to keep it" }
}

fn attempt(c: &Rc<Ctx>) {
    show_error(c, "");
    c.result.set_visible(false);
    let typed: Vec<String> = [c.address.text().to_string(), c.second.text().to_string()].into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let mut urls = vec![];
    for t2 in &typed {
        match servers::normalize(t2) {
            // A new address over plain HTTP only on your own network or VPN (a saved one stays).
            Some(u) if crate::nethost::public_plain_http(&u) && !c.existing.as_ref().is_some_and(|s| s.addresses.contains(&u)) => {
                show_error(c, t(crate::nethost::REFUSED));
                return;
            }
            Some(u) => urls.push(u),
            None => {
                show_error(c, &f("\"{a0}\" isn't a valid address.", &[("a0", t2)]));
                return;
            }
        }
    }
    let saved_key = servers::secrets(c.kind);
    let key = {
        let k = c.key.text().trim().to_string();
        if k.is_empty() && c.existing.as_ref().is_some_and(|s| s.has_key) { saved_key.api_key.clone() } else { k }
    };
    let user = c.username.text().trim().to_string();
    let pass = {
        let p = c.password.text().to_string();
        if p.is_empty() && !user.is_empty() && c.existing.as_ref().is_some_and(|s| s.has_password) { saved_key.password.clone() } else { p }
    };
    // A saved one that can't be read isn't sent as an empty one.
    let has = |f: fn(&Server) -> bool| c.existing.as_ref().is_some_and(f);
    if (key.is_empty() && has(|s| s.has_key)) || (pass.is_empty() && !user.is_empty() && has(|s| s.has_password)) {
        show_error(c, &match crate::api::missing(c.kind) {
            ApiError::LoginGone(_) => t(GONE).to_string(),
            e => message(&e),
        });
        return;
    }
    set_busy(c, true);
    let pins = c.pins.borrow().clone();
    let kind = c.kind;
    let c2 = c.clone();
    let typed2 = typed.clone();
    rt::spawn_local(async move {
        let (k2, u2, p2, urls2) = (key.clone(), user.clone(), pass.clone(), urls.clone());
        let outcome: Vec<Outcome> = rt::run(async move {
            let mut out = vec![];
            for (i, url) in urls2.iter().enumerate() {
                let pin = servers::origin(url).and_then(|o| pins.get(&o).cloned());
                match test(kind, url, &k2, &u2, &p2, pin.clone()).await {
                    Ok(s) => out.push(Outcome::Ok(s)),
                    Err(e) => {
                        let https = url.to_lowercase().starts_with("https://");
                        if https && matches!(e, ApiError::UntrustedCertificate) {
                            let u3 = url.clone();
                            if let Ok(Ok(cert)) = tokio::task::spawn_blocking(move || tls::fetch_cert(&u3)).await {
                                out.push(Outcome::OfferTrust(cert, url.clone()));
                                return out;
                            }
                        }
                        let typed_scheme = servers::has_scheme(&typed2[i]);
                        if https && !typed_scheme && !matches!(e, ApiError::Status(..) | ApiError::Message(_) | ApiError::PinMismatch) {
                            let mut u = url::Url::parse(url).expect("url");
                            let port = u.port();
                            let _ = u.set_scheme("http");
                            if port.is_none() || port == Some(443) {
                                let _ = u.set_port(None);
                            }
                            out.push(Outcome::OfferHttp(i, u.as_str().trim_end_matches('/').to_string()));
                            return out;
                        }
                        out.push(Outcome::Failed(format!("{}: {}", servers::host(url), message(&e))));
                    }
                }
            }
            out
        })
        .await;
        set_busy(&c2, false);
        let mut summaries = vec![];
        let mut failures = vec![];
        for o in outcome {
            match o {
                Outcome::Ok(s) => summaries.push(s),
                Outcome::Failed(f) => failures.push(f),
                Outcome::OfferHttp(i, http) => {
                    let c3 = c2.clone();
                    let d = adw::AlertDialog::new(Some(t("Use an unencrypted connection?")), Some(&f("PrintCtrl couldn't connect over HTTPS. It can use {a0} instead, but then your API key and everything else is sent unencrypted and anyone on the network can read it. Only do this on a network you trust.", &[("a0", &http)])));
                    d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Use HTTP"))]);
                    d.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
                    d.set_close_response("cancel");
                    d.connect_response(None, move |_, r| {
                        if r == "ok" {
                            if i == 0 { c3.address.set_text(&http) } else { c3.second.set_text(&http) }
                            attempt(&c3);
                        } else {
                            show_error(&c3, t("Couldn't connect securely (HTTPS)."));
                        }
                    });
                    d.present(Some(c2.win.widget()));
                    return;
                }
                Outcome::OfferTrust(cert, url) => {
                    let (c3, sha) = (c2.clone(), cert.sha256.clone());
                    trust_dialog(&c2.win, &cert, move |ok| {
                        if ok {
                            if let Some(o) = servers::origin(&url) {
                                c3.pins.borrow_mut().insert(o, sha.clone());
                            }
                            attempt(&c3);
                        } else {
                            show_error(&c3, t("The server's certificate isn't trusted by this phone."));
                        }
                    });
                    return;
                }
            }
        }
        let origins: Vec<String> = urls.iter().filter_map(|u| servers::origin(u)).collect();
        let pins: BTreeMap<String, String> = c2.pins.borrow().iter().filter(|(o, _)| origins.contains(o)).map(|(a, b)| (a.clone(), b.clone())).collect();
        // Keep the address the user picked if it's still there; otherwise start on the first one.
        let active = c2.existing.as_ref().and_then(|s| s.active_address()).and_then(|a| urls.iter().position(|u| u == a)).unwrap_or(0);
        let server = Server { addresses: urls.clone(), active, username: user.clone(), pins, has_key: false, has_password: false };
        let secrets = Secrets { api_key: key.clone(), password: if user.is_empty() { String::new() } else { pass.clone() } };
        if summaries.is_empty() {
            show_error(&c2, &failures.join("\n"));
            return;
        }
        if !failures.is_empty() {
            let c3 = c2.clone();
            widgets::confirm(&c2.win, t("Some addresses didn't answer"), Some(&f("{a0}\n\nThis is normal for an address that only works away from home. Save anyway?", &[("a0", &failures.join("\n"))])), t("Save"), false, move || save(&c3, server.clone(), &secrets));
            return;
        }
        c2.result.set_label(&summaries[0]);
        c2.result.set_visible(true);
        save(&c2, server, &secrets);
    });
}

fn save(c: &Rc<Ctx>, server: Server, secrets: &Secrets) {
    let (c, kind, secrets) = (c.clone(), c.kind, secrets.clone());
    set_busy(&c, true);
    rt::spawn_local(async move {
        // (Not in the window's own thread: the keyring can take its time, or asks for its password.)
        let r = rt::run(async move { tokio::task::spawn_blocking(move || servers::save(kind, server, Some(&secrets))).await }).await;
        set_busy(&c, false);
        match r.unwrap_or_else(|e| Err(e.into())) {
            Ok(()) => {
                servers::reload();
                crate::notify::apply();
                if c.win.nav().find_page("home").is_some() && c.win.nav().visible_page().as_ref() == Some(&c.page) {
                    c.win.pop();
                }
            }
            Err(e) => {
                c.result.set_visible(false);
                show_error(&c, &crate::ui::util::humanize(&e));
            }
        }
    });
}

fn message(e: &ApiError) -> String {
    match e {
        ApiError::Message(m) if m == "needs-key" => t("This Bambuddy has logins turned on, so PrintCtrl needs an API key.").to_string(),
        other => other.message(),
    }
}

/// Talks to one address the way the app will; returns a short line about what answered.
async fn test(kind: Kind, url: &str, key: &str, user: &str, pass: &str, pin: Option<String>) -> Result<String, ApiError> {
    let api = Api::new(kind, url, Secrets { api_key: key.to_string(), password: pass.to_string() }, user, pin);
    match kind {
        Kind::Bambuddy => {
            let version = api.version().await?;
            let auth = api.auth_status().await.unwrap_or(false);
            if auth && key.is_empty() {
                return Err(ApiError::Message("needs-key".into()));
            }
            // Needs the key's "Read Status" permission; a wrong key fails here with 401.
            let printers = api.printers().await?;
            let n = printers.len() as i64;
            Ok(p("Connected to Bambuddy {a0} with {a1} printer.", "Connected to Bambuddy {a0} with {a1} printers.", n, &[("a0", &version), ("a1", &n)]))
        }
        Kind::Spoolman => {
            let v = api.spoolman_info().await?;
            Ok(f("Connected to Spoolman {a0}.", &[("a0", &v)]))
        }
    }
}

/// Shows a certificate's fingerprint and asks whether to trust it; `on` gets the answer.
pub fn trust_dialog(win: &Window, cert: &tls::CertInfo, on: impl Fn(bool) + 'static) {
    let d = adw::AlertDialog::new(Some(t("Trust this certificate?")), None);
    let b = gtk::Box::new(gtk::Orientation::Vertical, 10);
    b.append(&widgets::text(&f("{a0} uses a certificate this phone doesn't trust, such as a self-signed one. Only trust it if this fingerprint matches the one on your server:", &[("a0", &cert.host)]), &[]));
    b.append(&gtk::Label::builder().label(tls::pretty(&cert.sha256)).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).selectable(true).xalign(0.0).css_classes(["fingerprint"]).build());
    b.append(&widgets::text(&f("Issued to {a0}. PrintCtrl will accept this exact certificate for this address only.", &[("a0", &cert.subject)]), &["dim-label", "caption"]));
    d.set_extra_child(Some(&b));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Trust"))]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_close_response("cancel");
    d.connect_response(None, move |_, r| on(r == "ok"));
    d.present(Some(win.widget()));
}

#[cfg(test)]
mod tests {
    use super::parse_bambuddy_qr;

    #[test]
    fn qr() {
        assert_eq!(parse_bambuddy_qr("bambuddy://config?v=1&url=https%3A%2F%2Fb.lan%3A8000&key=bb_abc"), Some(("https://b.lan:8000".into(), "bb_abc".into())));
        assert_eq!(parse_bambuddy_qr("bambuddy:x"), None);
        assert_eq!(parse_bambuddy_qr("bambuddy://config?url=ftp://x&key=a"), None);
    }
}
