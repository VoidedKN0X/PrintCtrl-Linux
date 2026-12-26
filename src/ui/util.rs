// SPDX-License-Identifier: GPL-3.0-only
//! Errors in plain words, the same everywhere (Loaders.kt friendlyMessage).

use crate::api::ApiError;
use crate::data::servers::Locked;
use crate::i18n::t;

/// The failure `err` in plain words. Never shows a raw network error.
pub fn humanize(err: &anyhow::Error) -> String {
    if err.downcast_ref::<Locked>().is_some() {
        return t("PrintCtrl is locked. Unlock it and try again.").into();
    }
    if err.downcast_ref::<std::io::Error>().is_some() {
        return t("This couldn't be saved. Is this phone's storage full?").into();
    }
    if let Some(m) = err.downcast_ref::<Message>() {
        return m.0.clone();
    }
    if let Some(e) = err.downcast_ref::<ApiError>() {
        return e.message();
    }
    t("Something went wrong").into()
}

/// An error whose text is already meant for people (shown as is).
#[derive(Debug)]
pub struct Message(pub String);
impl std::fmt::Display for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Message {}

/// A 403 with the permission the action needs, in Android's words.
pub fn needs_permission(e: &anyhow::Error, permission: &str) -> String {
    match e.downcast_ref::<ApiError>() {
        Some(ApiError::Status(403, _)) => crate::i18n::f("Your API key isn't allowed to do this. Turn on \"{a0}\" for the key in Bambuddy (Settings › API Keys).", &[("a0", &permission)]),
        _ => humanize(e),
    }
}
