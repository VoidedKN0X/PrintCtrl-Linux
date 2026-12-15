// SPDX-License-Identifier: GPL-3.0-only
//! Formatting shared by the screens (Format.kt): durations, clock times in sentences, money, AMS
//! names, temperatures and filament colours. Times in the phone's time zone.

use gtk::glib;

use crate::api::bambuddy::Phase;
use crate::i18n::{f, t};

pub fn now() -> i64 {
    glib::real_time() / 1_000_000
}

pub fn now_ms() -> i64 {
    glib::real_time() / 1_000
}

/// Uses the phone's decimal separator (a comma in Dutch, French and German).
pub fn decimal(s: &str) -> String {
    if matches!(crate::i18n::language(), "nl" | "fr" | "de") { s.replace('.', ",") } else { s.to_string() }
}

/// "2 h 05 min", "45 min", "under a minute".
pub fn minutes(m: i64) -> String {
    if m <= 0 {
        t("under a minute").to_string()
    } else if m < 60 {
        f("{a0} min", &[("a0", &m)])
    } else {
        f("{a0} h {a1} min", &[("a0", &(m / 60)), ("a1", &format!("{:02}", m % 60))])
    }
}

/// Seconds as a duration ("2 h 05 min").
pub fn seconds(s: i64) -> String {
    minutes((s + 30) / 60)
}

fn local_ms(ms: i64) -> Option<glib::DateTime> {
    glib::DateTime::from_unix_local(ms.div_euclid(1000)).ok()
}

fn days_from_today(d: &glib::DateTime) -> i64 {
    let Ok(now) = glib::DateTime::now_local() else { return 0 };
    let start = |x: &glib::DateTime| glib::DateTime::from_local(x.year(), x.month(), x.day_of_month(), 0, 0, 0.0).ok().map(|y| y.to_unix()).unwrap_or(0);
    ((start(d) - start(&now)) as f64 / 86_400.0).round() as i64
}

fn clock_of(d: &glib::DateTime) -> String {
    d.format("%H:%M").map(|s| s.to_string()).unwrap_or_default()
}

fn weekday_day_month(d: &glib::DateTime) -> String {
    d.format("%a %e %b").map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default()
}

/// The clock time, with the day when it isn't today: "14:05", "tomorrow 14:05", "Mon 3 Nov 14:05".
pub fn clock(ms: i64) -> String {
    let Some(d) = local_ms(ms) else { return String::new() };
    let c = clock_of(&d);
    match days_from_today(&d) {
        0 => c,
        1 => f("tomorrow {a0}", &[("a0", &c)]),
        _ => f("{a0} {a1}", &[("a0", &weekday_day_month(&d)), ("a1", &c)]),
    }
}

/// [clock] with the words that go before a time in a sentence: "at 14:05", "tomorrow at 14:05",
/// "on Mon 3 Nov at 14:05".
pub fn at(ms: i64) -> String {
    let Some(d) = local_ms(ms) else { return String::new() };
    let c = clock_of(&d);
    match days_from_today(&d) {
        0 => f("at {a0}", &[("a0", &c)]),
        1 => f("tomorrow at {a0}", &[("a0", &c)]),
        _ => f("on {a0} at {a1}", &[("a0", &weekday_day_month(&d)), ("a1", &c)]),
    }
}

/// "12 Mar 2026".
pub fn date(ms: i64) -> String {
    local_ms(ms).and_then(|d| d.format("%e %b %Y").ok()).map(|s| s.trim().to_string()).unwrap_or_default()
}

pub fn server_date(text: &str) -> String {
    crate::api::bambuddy::parse_instant(text).map(date).unwrap_or_else(|| text.to_string())
}

/// Binary sizes: 1.5 MB.
pub fn bytes(n: i64) -> String {
    if n < 1024 {
        return format!("{} B", n.max(0));
    }
    let units = ["KB", "MB", "GB", "TB"];
    let mut d = n as f64 / 1024.0;
    let mut i = 0;
    while d >= 1024.0 && i < units.len() - 1 {
        d /= 1024.0;
        i += 1;
    }
    decimal(&if d >= 100.0 { format!("{:.0} {}", d, units[i]) } else { format!("{:.1} {}", d, units[i]) })
}

/// Minor units per currency (ISO 4217), for the few that differ from 2.
fn currency_digits(code: &str) -> usize {
    match code {
        "JPY" | "KRW" | "VND" | "CLP" | "ISK" | "HUF" | "TWD" | "UGX" | "XAF" | "XOF" | "PYG" => 0,
        "BHD" | "KWD" | "OMR" | "JOD" | "TND" | "IQD" | "LYD" => 3,
        _ => 2,
    }
}

fn currency_symbol(code: &str) -> String {
    match code {
        "EUR" => "€",
        "USD" => "$",
        "GBP" => "£",
        "JPY" => "¥",
        "CNY" => "CN¥",
        "CHF" => "CHF",
        "CAD" => "CA$",
        "AUD" => "A$",
        "NZD" => "NZ$",
        "SEK" => "kr",
        "NOK" => "kr",
        "DKK" => "kr.",
        "PLN" => "zł",
        "CZK" => "Kč",
        "INR" => "₹",
        "KRW" => "₩",
        "BRL" => "R$",
        "RUB" => "₽",
        "UAH" => "₴",
        "TRY" => "₺",
        _ => return code.to_string(),
    }
    .to_string()
}

/// An amount in `currency` (ISO code) the way the phone writes money: "€ 12,50", "$12.50".
pub fn money(amount: f64, currency: Option<&str>) -> String {
    let Some(code) = currency.map(|c| c.trim().to_uppercase()).filter(|c| c.len() == 3 && c.chars().all(|x| x.is_ascii_alphabetic())) else {
        return decimal(&format!("{amount:.2}"));
    };
    let digits = currency_digits(&code);
    let number = decimal(&format!("{amount:.digits$}"));
    let sym = currency_symbol(&code);
    match crate::i18n::language() {
        "nl" => format!("{sym} {number}"),
        "fr" | "de" => format!("{number} {sym}"),
        _ => {
            if sym.chars().count() > 2 && sym == code { format!("{sym} {number}") } else { format!("{sym}{number}") }
        }
    }
}

/// An AMS unit's name the way Bambuddy writes it: "AMS-A", "HT-A" (ids from 128), "AMS Lite" (id 6).
pub fn ams_unit_name(ams: i64) -> String {
    let letter = |n: i64| (b'A' + n.clamp(0, 25) as u8) as char;
    if ams == 6 {
        "AMS Lite".into()
    } else if ams >= 128 {
        format!("HT-{}", letter(ams - 128))
    } else {
        format!("AMS-{}", letter(ams))
    }
}

/// A slot's name the way Bambuddy writes it: "A1" … "D4", or "HT-A" for an AMS HT's single slot.
pub fn ams_slot_name(ams: i64, tray: i64) -> String {
    let letter = |n: i64| (b'A' + n.clamp(0, 25) as u8) as char;
    if ams >= 128 { format!("HT-{}", letter(ams - 128)) } else { format!("{}{}", letter(ams), tray + 1) }
}

/// "214°" or "214° / 220°" with the target.
pub fn temp(current: Option<f64>, target: Option<f64>) -> String {
    let Some(c) = current else { return "–".into() };
    match target.filter(|t| *t > 0.0) {
        Some(tg) => format!("{}° / {}°", c.round() as i64, tg.round() as i64),
        None => format!("{}°", c.round() as i64),
    }
}

/// Bambu and Spoolman colours: "RRGGBB" or "RRGGBBAA", with or without '#'. A fully transparent colour
/// from the AMS means "unknown". Returns (r, g, b) 0..1.
pub fn parse_hex(hex: Option<&str>) -> Option<(f32, f32, f32)> {
    let h = hex?.trim().trim_start_matches('#');
    if !h.is_ascii() {
        // Slicing below counts bytes; anything else isn't a colour anyway.
        return None;
    }
    let rgb = match h.len() {
        6 => h,
        8 => {
            if u8::from_str_radix(&h[6..8], 16).ok()? == 0 {
                return None;
            }
            &h[..6]
        }
        _ => return None,
    };
    let n = u32::from_str_radix(rgb, 16).ok()?;
    Some((((n >> 16) & 0xff) as f32 / 255.0, ((n >> 8) & 0xff) as f32 / 255.0, (n & 0xff) as f32 / 255.0))
}

pub fn luminance(c: (f32, f32, f32)) -> f32 {
    let lin = |v: f32| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * lin(c.0) + 0.7152 * lin(c.1) + 0.0722 * lin(c.2)
}

pub fn phase_label(p: Phase) -> &'static str {
    match p {
        Phase::Offline => t("Offline"),
        Phase::Idle => t("Idle"),
        Phase::Preparing => t("Preparing"),
        Phase::Printing => t("Printing"),
        Phase::Paused => t("Paused"),
        Phase::Finished => t("Finished"),
        Phase::Failed => t("Failed"),
        Phase::Unknown => t("Unknown"),
    }
}

/// CSS class for a phase's colour.
pub fn phase_class(p: Phase) -> &'static str {
    match p {
        Phase::Printing | Phase::Preparing => "accent-text",
        Phase::Paused => "warning-text",
        Phase::Finished => "",
        Phase::Failed => "error-text",
        _ => "muted",
    }
}

pub fn speed_label(level: i64) -> &'static str {
    match level {
        1 => t("Silent"),
        3 => t("Sport"),
        4 => t("Ludicrous"),
        _ => t("Standard"),
    }
}

/// Grams without decimals.
pub fn grams(g: f64) -> String {
    f("{a0} g", &[("a0", &(g.round() as i64))])
}

#[cfg(test)]
mod tests {
    use super::parse_hex;

    #[test]
    fn colours_from_servers() {
        assert!(parse_hex(Some("#FF8000")).is_some());
        assert!(parse_hex(Some("FF800000")).is_none());
        assert!(parse_hex(Some("FF8000FF")).is_some());
        // Multi-byte text of the right byte length must not panic.
        assert!(parse_hex(Some("ééééé")).is_none());
        assert!(parse_hex(Some("abcdeé1")).is_none());
        assert!(parse_hex(Some("")).is_none());
        assert!(parse_hex(None).is_none());
    }
}
