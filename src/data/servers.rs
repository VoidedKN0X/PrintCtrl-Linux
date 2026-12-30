// SPDX-License-Identifier: GPL-3.0-only
//! The Bambuddy and Spoolman servers (Servers.kt): each optional, each with one or two addresses of
//! which the user picks the one in use, and never switched by PrintCtrl itself. A JSON file in
//! ~/.config/printctrl. The Bambuddy API key and the Spoolman proxy password are AES-GCM encrypted
//! with the credentials key from the keyring, and with the app lock on (and nothing running in the
//! background) also sealed with the lock's vault key first. While locked, sealed secrets read as empty.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use serde::{Deserialize, Serialize};

use crate::data::{keys, lock, prefs};
use crate::i18n::t;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    #[serde(rename = "BAMBUDDY")]
    Bambuddy,
    #[serde(rename = "SPOOLMAN")]
    Spoolman,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Bambuddy => "Bambuddy",
            Kind::Spoolman => "Spoolman",
        }
    }
    pub fn of(s: &str) -> Option<Kind> {
        match s {
            "bambuddy" => Some(Kind::Bambuddy),
            "spoolman" => Some(Kind::Spoolman),
            _ => None,
        }
    }
}

/// One server as the user set it up (ServerConfig), without its secrets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Server {
    /// One or two base addresses, e.g. https://bambuddy.lan:8000 (a path prefix is kept).
    pub addresses: Vec<String>,
    /// Index of the address in use.
    pub active: usize,
    /// Login asked for by a reverse proxy in front of Spoolman (Basic auth), if any.
    pub username: String,
    /// SHA-256 (hex) of self-signed certificates the user trusted, by "host:port".
    pub pins: BTreeMap<String, String>,
    /// Whether an API key (Bambuddy) or proxy password (Spoolman) is saved.
    pub has_key: bool,
    pub has_password: bool,
}

impl Server {
    /// The address in use: the one the user picked, or the first one if that's gone.
    pub fn active_address(&self) -> Option<&str> {
        self.addresses.get(self.active).or(self.addresses.first()).map(|s| s.as_str())
    }
    pub fn active_index(&self) -> usize {
        if self.active < self.addresses.len() { self.active } else { 0 }
    }
    /// The pin for the address in use.
    pub fn pin_for(&self, address: &str) -> Option<String> {
        origin(address).and_then(|o| self.pins.get(&o).cloned())
    }
}

/// "host:port" of an address, the key pins are saved under.
pub fn origin(address: &str) -> Option<String> {
    let u = url::Url::parse(address).ok()?;
    Some(format!("{}:{}", u.host_str()?.to_lowercase(), u.port_or_known_default()?))
}

pub fn host(address: &str) -> String {
    url::Url::parse(address).ok().and_then(|u| u.host_str().map(|h| h.to_string())).unwrap_or_else(|| address.to_string())
}

/// Secrets for one server, held in memory only while needed.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secrets {
    pub api_key: String,
    pub password: String,
}

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secrets(redacted)")
    }
}

/// What the user typed → a base address (ServerSetupScreen.normalize): https:// is added when there is
/// no scheme, a path prefix stays, the query and fragment go. None for unusable input.
pub fn normalize(input: &str) -> Option<String> {
    let text = input.trim().trim_end_matches('/');
    if text.is_empty() {
        return None;
    }
    let lower = text.to_lowercase();
    let has_scheme = lower.starts_with("http://") || lower.starts_with("https://");
    if !has_scheme && text.contains("://") {
        return None;
    }
    let with = if has_scheme { text.to_string() } else { format!("https://{text}") };
    let mut u = url::Url::parse(&with).ok()?;
    if u.host_str().is_none_or(|h| h.is_empty()) {
        return None;
    }
    u.set_query(None);
    u.set_fragment(None);
    Some(u.as_str().trim_end_matches('/').to_string())
}

pub fn has_scheme(text: &str) -> bool {
    let l = text.trim().to_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

// ---------------------------------------------------------------- storage

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
struct Stored {
    server: Server,
    api_key: String,
    password: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct File {
    bambuddy: Option<Stored>,
    spoolman: Option<Stored>,
}

impl File {
    fn get(&self, k: Kind) -> &Option<Stored> {
        match k {
            Kind::Bambuddy => &self.bambuddy,
            Kind::Spoolman => &self.spoolman,
        }
    }
    fn get_mut(&mut self, k: Kind) -> &mut Option<Stored> {
        match k {
            Kind::Bambuddy => &mut self.bambuddy,
            Kind::Spoolman => &mut self.spoolman,
        }
    }
}

static FILE_LOCK: Mutex<()> = Mutex::new(());

pub fn path() -> std::path::PathBuf {
    prefs::dir().join("servers.json")
}

fn read_file() -> File {
    crate::intact::load(&path())
}

fn write_file(f: &File) -> anyhow::Result<()> {
    crate::intact::write(&path(), &serde_json::to_vec_pretty(f)?)?;
    Ok(())
}

/// Whether secrets are sealed with the app lock when saved: lock on, nothing in the background.
pub fn seal_policy() -> bool {
    policy(lock::enabled(), &prefs::read())
}

fn policy(lock_on: bool, p: &prefs::Prefs) -> bool {
    lock_on && !p.background_use()
}

/// The app lock is being turned off: nothing may be sealed with it any more, as its key goes in a moment.
static LEAVING: AtomicBool = AtomicBool::new(false);

/// [LEAVING] for as long as this lives.
struct Leaving;

impl Leaving {
    fn new() -> Leaving {
        LEAVING.store(true, SeqCst);
        Leaving
    }
}

impl Drop for Leaving {
    fn drop(&mut self) {
        LEAVING.store(false, SeqCst);
    }
}

/// Whether secrets written now are sealed. Asked under [FILE_LOCK], or it can be out of date when they are written.
fn seal_now() -> bool {
    !LEAVING.load(SeqCst) && seal_policy()
}

fn enc(plain: &str, seal: bool) -> anyhow::Result<String> {
    if plain.is_empty() {
        return Ok(String::new());
    }
    let inner = if seal { lock::seal(plain).ok_or_else(|| anyhow::Error::new(Locked))? } else { plain.to_string() };
    keys::encrypt_secret(&inner)
}

fn dec(stored: &str) -> String {
    let inner = keys::decrypt_secret(stored);
    if lock::is_sealed(&inner) { lock::open(&inner).unwrap_or_default() } else { inner }
}

fn is_sealed_secret(e: &str) -> bool {
    !e.is_empty() && lock::is_sealed(&keys::decrypt_secret(e))
}

fn has_sealed(f: &File) -> bool {
    [&f.bambuddy, &f.spoolman].iter().filter_map(|s| s.as_ref()).any(|s| is_sealed_secret(&s.api_key) || is_sealed_secret(&s.password))
}

/// Saving was refused because the logins are sealed and PrintCtrl is locked.
#[derive(Debug)]
pub struct Locked;
impl std::fmt::Display for Locked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(t("PrintCtrl is locked. Unlock it and try again."))
    }
}
impl std::error::Error for Locked {}

thread_local! {
    static CACHE: RefCell<Option<(Option<Server>, Option<Server>)>> = const { RefCell::new(None) };
    static WATCHERS: RefCell<Vec<(gtk::glib::WeakRef<gtk::Widget>, std::rc::Weak<dyn Fn()>)>> = const { RefCell::new(Vec::new()) };
}

fn current_pair() -> (Option<Server>, Option<Server>) {
    let f = read_file();
    (f.bambuddy.map(|s| s.server), f.spoolman.map(|s| s.server))
}

/// The saved server of `kind` (any thread; cached on the main thread).
pub fn get(kind: Kind) -> Option<Server> {
    let pair = CACHE.try_with(|c| c.borrow().clone()).ok().flatten().unwrap_or_else(|| {
        let p = current_pair();
        let _ = CACHE.try_with(|c| c.replace(Some(p.clone())));
        p
    });
    match kind {
        Kind::Bambuddy => pair.0,
        Kind::Spoolman => pair.1,
    }
}

/// Reads the stored server directly (any thread, no cache).
pub fn read(kind: Kind) -> Option<Server> {
    read_file().get(kind).clone().map(|s| s.server)
}

pub fn is_empty() -> bool {
    get(Kind::Bambuddy).is_none() && get(Kind::Spoolman).is_none()
}

/// The decrypted secrets of `kind` (any thread). Empty fields while sealed and locked.
pub fn secrets(kind: Kind) -> Secrets {
    let f = read_file();
    let Some(s) = f.get(kind) else { return Secrets::default() };
    Secrets { api_key: dec(&s.api_key), password: dec(&s.password) }
}

/// The app is locked and `s`, the saved login of `kind`, reads as empty: a request without it would only be refused,
/// whatever the settings say about sealing.
pub fn shut(kind: Kind, s: &Secrets) -> bool {
    lock::enabled() && !lock::is_open() && read_file().get(kind).as_ref().is_some_and(|of| reads_empty(of, s))
}

/// Part of the saved login of `kind` reads as empty: its key is gone, or came only after it was read.
pub fn incomplete(kind: Kind, s: &Secrets) -> bool {
    read_file().get(kind).as_ref().is_some_and(|of| reads_empty(of, s))
}

fn reads_empty(of: &Stored, s: &Secrets) -> bool {
    [(&of.api_key, &s.api_key), (&of.password, &s.password)].iter().any(|(stored, read)| !stored.is_empty() && read.is_empty())
}

/// A saved login is there, but the keyring didn't give the key to read it. (After an attempt to read it.)
pub fn unread(kind: Kind) -> bool {
    keys::credentials_missing() && read_file().get(kind).as_ref().is_some_and(|s| !(s.api_key.is_empty() && s.password.is_empty()))
}

/// Whether a saved login can still only be read with the lock's key.
pub fn needs_lock() -> bool {
    let f = read_file();
    [&f.bambuddy, &f.spoolman].iter().filter_map(|s| s.as_ref()).any(|s| [&s.api_key, &s.password].iter().any(|e| lock::needs_key(&keys::decrypt_secret(e))))
}

/// Reads the servers again and tells every screen.
pub fn reload() {
    let p = current_pair();
    let _ = CACHE.try_with(|c| c.replace(Some(p)));
    let list: Vec<_> = WATCHERS
        .try_with(|w| {
            let mut w = w.borrow_mut();
            w.retain(|(r, f)| r.upgrade().is_some() && f.strong_count() > 0);
            w.iter().filter_map(|(_, f)| f.upgrade()).collect()
        })
        .unwrap_or_default();
    for f in list {
        f();
    }
}

/// Calls `f` whenever a server changes, while `owner` is alive.
pub fn watch(owner: &impl gtk::prelude::IsA<gtk::Widget>, f: impl Fn() + 'static) {
    use gtk::prelude::*;
    let weak = owner.upcast_ref::<gtk::Widget>().downgrade();
    WATCHERS.with(|w| w.borrow_mut().push((weak, crate::ui::release::tie(owner, std::rc::Rc::new(f) as std::rc::Rc<dyn Fn()>))));
}

fn after_change() {
    crate::api::forget_clients();
    if gtk::glib::MainContext::default().is_owner() {
        reload();
    }
}

/// Saves `server` for `kind`. `secrets` None keeps the saved ones; empty fields clear them.
pub fn save(kind: Kind, mut server: Server, secrets: Option<&Secrets>) -> anyhow::Result<()> {
    if secrets.is_some_and(|s| !(s.api_key.is_empty() && s.password.is_empty())) {
        // (The key is asked for before the file is held: nobody waits for it behind the keyring's question.)
        super::guard::ask_again();
        if keys::get(keys::CREDENTIALS, true).is_none() {
            return Err(crate::ui::util::Message(t("Couldn't open the keyring to keep your logins safe.").into()).into());
        }
    }
    {
        let _g = FILE_LOCK.lock();
        let mut f = read_file();
        let seal = seal_now();
        let old = f.get(kind).clone().unwrap_or_default();
        let (key, pass) = match secrets {
            Some(s) => {
                if seal && !lock::is_open() {
                    return Err(Locked.into());
                }
                (enc(&s.api_key, seal)?, enc(&s.password, seal)?)
            }
            None => (old.api_key.clone(), old.password.clone()),
        };
        server.has_key = !key.is_empty();
        server.has_password = !pass.is_empty();
        if server.active >= server.addresses.len() {
            server.active = 0;
        }
        *f.get_mut(kind) = Some(Stored { server, api_key: key, password: pass });
        write_file(&f)?;
    }
    after_change();
    Ok(())
}

/// The sign-in as it stands encrypted in the file, for refused.rs.
pub fn stored_sign_in(kind: Kind) -> String {
    read_file().get(kind).as_ref().map(|s| format!("{} {}", s.api_key, s.password)).unwrap_or_default()
}

/// Removes the server of `kind` with its secrets.
pub fn remove(kind: Kind) -> anyhow::Result<()> {
    {
        let _g = FILE_LOCK.lock();
        let mut f = read_file();
        *f.get_mut(kind) = None;
        // (The last sign-in takes what was kept of a damaged list along.)
        if f.bambuddy.is_none() && f.spoolman.is_none() && !super::kept_copies::delete(&path()) {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into());
        }
        write_file(&f)?;
    }
    after_change();
    Ok(())
}

/// Makes saved address `index` the one used for `kind`, until the user picks another one.
pub fn set_active(kind: Kind, index: usize) -> anyhow::Result<()> {
    {
        let _g = FILE_LOCK.lock();
        let mut f = read_file();
        let Some(s) = f.get_mut(kind).as_mut() else { return Ok(()) };
        if index >= s.server.addresses.len() || s.server.active == index {
            return Ok(());
        }
        s.server.active = index;
        write_file(&f)?;
    }
    after_change();
    Ok(())
}

/// Stores every secret again, sealed with the app lock or not, as [seal_policy] says. Only while
/// unlocked (or nothing is sealed), so every secret can be read first.
pub fn reseal_all() -> anyhow::Result<()> {
    reseal(seal_now)
}

/// Turns the app lock off with `off` (true: it is off), after storing every secret without it. Whoever writes a secret
/// meanwhile, on any thread, does it without the lock too. Still on: they are sealed again, as before.
pub fn without_lock(off: impl FnOnce() -> bool) -> anyhow::Result<bool> {
    let leaving = Leaving::new();
    reseal(|| false)?;
    let off = off();
    drop(leaving);
    if !off {
        let _ = reseal_all();
    }
    Ok(off)
}

fn reseal(seal: fn() -> bool) -> anyhow::Result<()> {
    // What the keyring can't open now reads as empty: never written back like that, nor taken for unsealed.
    // (Asked before the file is held: nobody waits for it behind the keyring's question.)
    if keys::find(keys::CREDENTIALS, false).is_err() {
        return Err(crate::ui::util::Message(t("Couldn't open the keyring to keep your logins safe.").into()).into());
    }
    let _g = FILE_LOCK.lock();
    // (Asked now, not before the wait: of two changes in a row the last one counts.)
    let seal = seal();
    let mut f = read_file();
    if lock::enabled() && !lock::is_open() && has_sealed(&f) {
        return Err(Locked.into());
    }
    if reseal_in(&mut f, seal)? {
        write_file(&f)?;
    }
    crate::api::forget_clients();
    Ok(())
}

/// Whether anything changed.
fn reseal_in(f: &mut File, seal: bool) -> anyhow::Result<bool> {
    let mut changed = false;
    for k in [Kind::Bambuddy, Kind::Spoolman] {
        let Some(s) = f.get_mut(k).as_mut() else { continue };
        for e in [&mut s.api_key, &mut s.password] {
            if e.is_empty() || is_sealed_secret(e) == seal {
                continue;
            }
            let plain = dec(e);
            // Not readable now: kept as it is, never replaced by an empty one.
            if plain.is_empty() {
                continue;
            }
            *e = enc(&plain, seal)?;
            changed = true;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Turning the lock off: whoever writes a login meanwhile leaves none behind that only the lock's key can open.
    #[test]
    fn a_login_saved_while_the_lock_goes_off_stays_readable() {
        let _one = lock::ONE.lock().unwrap_or_else(|e| e.into_inner());
        keys::remember(keys::CREDENTIALS, [3; 32]);
        // (Nothing in the background, or nothing is sealed.)
        prefs::update(|p| p.progress_notification = false);
        let save = |key: &str| super::save(Kind::Bambuddy, Server { addresses: vec!["http://192.168.0.20:8000".into()], ..Default::default() }, Some(&Secrets { api_key: key.into(), password: String::new() }));
        let sealed = || read_file().bambuddy.iter().filter(|s| lock::is_sealed(&keys::decrypt_secret(&s.api_key))).count();
        let saved = || dec(&read_file().bambuddy.unwrap().api_key);
        lock::on_with([5; 32]);
        save("first").unwrap();
        assert_eq!(sealed(), 1);

        // It stays on: sealed again, with what came meanwhile.
        let r = without_lock(|| {
            assert_eq!(sealed(), 0);
            save("second").unwrap();
            reseal_all().unwrap();
            // Only what is written goes by it: a locked app doesn't use the logins meanwhile.
            assert!(sealed() == 0 && seal_policy());
            false
        });
        assert!(!r.unwrap() && sealed() == 1 && saved() == "second");

        // It breaks off: the next change of the settings (or unlock) seals them.
        let _ = std::panic::catch_unwind(|| without_lock(|| panic!("a test's own")));
        assert!(sealed() == 0 && seal_now());
        reseal_all().unwrap();
        assert_eq!(sealed(), 1);

        // It goes off, while another thread saves one login after the other.
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                while !stop.load(SeqCst) {
                    let _ = save("third");
                }
            });
            std::thread::sleep(std::time::Duration::from_millis(50));
            let r = without_lock(|| {
                std::thread::sleep(std::time::Duration::from_millis(100));
                lock::off_now()
            });
            std::thread::sleep(std::time::Duration::from_millis(50));
            stop.store(true, SeqCst);
            assert!(r.unwrap());
        });
        assert!(sealed() == 0 && saved() == "third");
        remove(Kind::Bambuddy).unwrap();
    }

    #[test]
    fn a_sealed_login_stays_sealed_and_is_never_sent_empty() {
        let _one = lock::ONE.lock().unwrap_or_else(|e| e.into_inner());
        keys::remember(keys::CREDENTIALS, [3; 32]);
        lock::open_with([5; 32]);
        let mut f = File { bambuddy: Some(Stored { api_key: enc("bb_key", true).unwrap(), ..Default::default() }), spoolman: None };
        let was = f.bambuddy.clone().unwrap().api_key;
        assert!(has_sealed(&f));
        // Damaged settings: as with everything in the background off.
        let damaged = prefs::Prefs { progress_notification: false, ..Default::default() };
        assert!(policy(true, &damaged) && !policy(false, &damaged) && !policy(true, &prefs::Prefs::default()));
        assert!(!reseal_in(&mut f, policy(true, &damaged)).unwrap());
        assert_eq!(f.bambuddy.as_ref().unwrap().api_key, was);
        // Open it can be read, locked it can't: then there is no client with an empty key.
        let read = |f: &File| Secrets { api_key: dec(&f.bambuddy.as_ref().unwrap().api_key), password: String::new() };
        assert_eq!(read(&f).api_key, "bb_key");
        assert!(!reads_empty(f.bambuddy.as_ref().unwrap(), &read(&f)));
        lock::close();
        assert!(read(&f).api_key.is_empty() && reads_empty(f.bambuddy.as_ref().unwrap(), &read(&f)));
        // Without a login (a Spoolman with none) there is nothing to miss.
        assert!(!reads_empty(&Stored::default(), &Secrets::default()));
    }

    #[test]
    fn a_keyring_that_refuses_leaves_the_file_as_it_is() {
        let _one = lock::ONE.lock().unwrap_or_else(|e| e.into_inner());
        keys::forget(keys::CREDENTIALS);
        // (There is no keyring where the tests run.)
        assert!(keys::find(keys::CREDENTIALS, false).is_err());
        let was = b"{\"bambuddy\":{\"server\":{},\"apiKey\":\"c2VhbGVk\",\"password\":\"\"},\"spoolman\":null}";
        std::fs::create_dir_all(prefs::dir()).unwrap();
        std::fs::write(path(), was).unwrap();
        assert!(reseal(|| false).is_err() && reseal(|| true).is_err());
        let new = Secrets { api_key: "other".into(), password: String::new() };
        assert!(save(Kind::Bambuddy, Server::default(), Some(&new)).is_err());
        assert_eq!(std::fs::read(path()).unwrap(), was);
        let _ = std::fs::remove_file(path());
    }

    #[test]
    fn addresses() {
        assert_eq!(normalize("bambuddy.lan:8000").as_deref(), Some("https://bambuddy.lan:8000"));
        assert_eq!(normalize("http://10.0.0.2:8000/").as_deref(), Some("http://10.0.0.2:8000"));
        assert_eq!(normalize("https://x.example.com/bambuddy/?a=1").as_deref(), Some("https://x.example.com/bambuddy"));
        assert_eq!(normalize("ftp://x"), None);
        assert_eq!(normalize(""), None);
    }
}
