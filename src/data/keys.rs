// SPDX-License-Identifier: GPL-3.0-only
//! Keys kept in the keyring (gnome-keyring through org.freedesktop.secrets), the Linux
//! stand-in for the Android Keystore: the credentials key that encrypts saved API keys and
//! passwords (KeystoreCrypto.kt), the data key for what the notification checks remember
//! (DataKeyStore.kt), and the app lock's pepper and fingerprint keys (LockVault.kt).
//! Each is 32 random bytes, made the first time and never replaced.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use aes_gcm::aead::{Aead, KeyInit};
use base64::Engine;
use rand::RngCore;

use super::guard::{keyring, Secret};

static CACHE: Mutex<Option<HashMap<&'static str, [u8; 32]>>> = Mutex::new(None);

pub const CREDENTIALS: &str = "credentials-key";
pub const DATA: &str = "data-key";
pub const LOCK_PEPPER: &str = "lock-pepper";
pub const LOCK_BIOMETRIC: &str = "lock-biometric";

fn label(kind: &str) -> String {
    format!("PrintCtrl {kind}")
}

/// One request to the keyring, through the one keyring function the app has (guard.rs). None: the keyring didn't
/// answer or refused.
async fn ask(kind: &str, what: Secret) -> Option<Option<Vec<u8>>> {
    keyring(crate::app_id(), kind, what).await.ok()
}

/// When a request has to give up. Every step of one has its own limit in guard.rs (15 s for an answer, two minutes
/// for the question about the keyring's password, so there is time to type it), and other threads need no more than
/// that (None). The window's own thread stands still meanwhile: never longer than 15 s.
fn limit() -> Option<Instant> {
    (std::thread::current().name() == Some("main")).then(|| Instant::now() + Duration::from_secs(15))
}

/// Runs `fut` to completion from any thread. None: not in time.
fn block<T: Send + 'static>(until: Option<Instant>, fut: impl std::future::Future<Output = T> + Send + 'static) -> Option<T> {
    let fut = async move {
        match until {
            Some(t) => tokio::time::timeout(t.saturating_duration_since(Instant::now()), fut).await.ok(),
            None => Some(fut.await),
        }
    };
    // Always a runtime of its own: every worker of the shared one may be waiting for this very answer, and with none left
    // to look after its connections and timers it would never come.
    let run = move || tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime").block_on(fut);
    if tokio::runtime::Handle::try_current().is_ok() { std::thread::spawn(run).join().expect("keyring thread") } else { run() }
}

static GETTING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The turn for a lookup. Another one may have it as long as the keyring's question is up. None: not in time.
fn turn(until: Option<Instant>) -> Option<MutexGuard<'static, ()>> {
    let Some(t) = until else { return Some(GETTING.lock().unwrap_or_else(|e| e.into_inner())) };
    loop {
        match GETTING.try_lock() {
            Ok(g) => return Some(g),
            Err(TryLockError::Poisoned(e)) => return Some(e.into_inner()),
            Err(TryLockError::WouldBlock) if Instant::now() >= t => return None,
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

fn cached(kind: &str) -> Option<[u8; 32]> {
    CACHE.lock().ok()?.as_ref()?.get(kind).copied()
}

/// The key `kind`, made (and stored) the first time when `create`. None when the keyring can't be used.
pub fn get(kind: &'static str, create: bool) -> Option<[u8; 32]> {
    find(kind, create).ok().flatten()
}

/// Like [get], but a keyring that didn't answer (Err) isn't the same as one that has no such key (None).
pub fn find(kind: &'static str, create: bool) -> Result<Option<[u8; 32]>, ()> {
    if let Some(k) = cached(kind) {
        return Ok(Some(k));
    }
    // One lookup at a time: two stores loading at once must not each make (and store) a key.
    let until = limit();
    let _one_at_a_time = turn(until).ok_or(())?;
    // (Found by the one before, perhaps.)
    if let Some(k) = cached(kind) {
        return Ok(Some(k));
    }
    let key = block(until, async move {
        // A keyring that didn't answer is never taken for "no key yet": making a new key then would
        // replace the one everything on disk is sealed with. Nor is an item that isn't a key of ours.
        if let Some(s) = ask(kind, Secret::GetKey).await.ok_or(())? {
            let b = base64::engine::general_purpose::STANDARD.decode(&s).map_err(|_| ())?;
            return <[u8; 32]>::try_from(b.as_slice()).map(Some).map_err(|_| ());
        }
        if !create {
            return Ok(None);
        }
        let mut k = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut k);
        let v = base64::engine::general_purpose::STANDARD.encode(k);
        // Never in the place of one that is there, and only used once it reads back.
        ask(kind, Secret::PutNew { label: label(kind), value: v.clone().into_bytes() }).await.ok_or(())?;
        if ask(kind, Secret::GetKey).await.ok_or(())?.as_deref() != Some(v.as_bytes()) {
            return Err(());
        }
        Ok(Some(k))
    }).ok_or(())??;
    if kind == CREDENTIALS {
        GONE.store(key.is_none(), std::sync::atomic::Ordering::SeqCst);
    }
    if let (Some(key), Ok(mut c)) = (key, CACHE.lock()) {
        c.get_or_insert_with(HashMap::new).insert(kind, key);
    }
    Ok(key)
}

/// For tests: the key `kind` without a keyring.
#[cfg(test)]
pub fn remember(kind: &'static str, key: [u8; 32]) {
    CACHE.lock().unwrap().get_or_insert_with(HashMap::new).insert(kind, key);
}

/// For tests: as at the start, nothing is known.
#[cfg(test)]
pub fn forget(kind: &'static str) {
    if let Some(m) = CACHE.lock().unwrap().as_mut() {
        m.remove(kind);
    }
}

/// Deletes the key `kind` (turning the app lock off, fingerprint unlock off).
pub fn delete(kind: &'static str) {
    if let Ok(mut c) = CACHE.lock() {
        if let Some(m) = c.as_mut() {
            m.remove(kind);
        }
    }
    block(limit(), async move {
        ask(kind, Secret::Delete).await;
    });
}

/// AES-256-GCM with a random 12-byte nonce in front.
pub fn seal(key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
    let cipher = aes_gcm::Aes256Gcm::new_from_slice(key).expect("key length");
    let mut iv = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut iv);
    let mut out = iv.to_vec();
    out.extend(cipher.encrypt(aes_gcm::Nonce::from_slice(&iv), plain).expect("encrypt"));
    out
}

pub fn open(key: &[u8; 32], data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 12 + 16 {
        return None;
    }
    let cipher = aes_gcm::Aes256Gcm::new_from_slice(key).ok()?;
    cipher.decrypt(aes_gcm::Nonce::from_slice(&data[..12]), &data[12..]).ok()
}

pub fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

pub fn unb64(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(s).ok()
}

/// A saved secret, encrypted with the credentials key ("" stays "").
pub fn encrypt_secret(plain: &str) -> anyhow::Result<String> {
    super::guard::ask_again();
    if plain.is_empty() {
        return Ok(String::new());
    }
    let key = get(CREDENTIALS, true).ok_or_else(|| anyhow::Error::new(crate::ui::util::Message(crate::i18n::t("Couldn't open the keyring to keep your logins safe.").into())))?;
    Ok(b64(&seal(&key, plain.as_bytes())))
}

/// The key of the saved secrets. The window never waits for a keyring that doesn't answer: it gets None after
/// 2 s, and everything is read again once the answer is there.
fn credentials() -> Option<[u8; 32]> {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    if !gtk::glib::MainContext::default().is_owner() {
        return get(CREDENTIALS, false);
    }
    if let Some(k) = CACHE.lock().ok().and_then(|c| c.as_ref().and_then(|m| m.get(CREDENTIALS).copied())) {
        return Some(k);
    }
    static ASKING: AtomicBool = AtomicBool::new(false);
    if ASKING.swap(true, SeqCst) {
        return None;
    }
    // Another lookup is under way: perhaps it waits for the keyring's password, and that can take minutes. (One that
    // is answered at once is over long before this.)
    let busy = matches!(GETTING.try_lock(), Err(std::sync::TryLockError::WouldBlock));
    let (tx, rx) = std::sync::mpsc::sync_channel(0);
    std::thread::spawn(move || {
        let k = get(CREDENTIALS, false);
        ASKING.store(false, SeqCst);
        if tx.send(k).is_err() && k.is_some() {
            gtk::glib::MainContext::default().invoke(|| {
                crate::api::forget_clients();
                super::servers::reload();
                crate::live::restart();
            });
        }
    });
    rx.recv_timeout(std::time::Duration::from_millis(if busy { 300 } else { 2000 })).ok().flatten()
}

/// The keyring answered that it has no key for the saved secrets: they are lost, and waiting doesn't help.
static GONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The keyring hasn't given the key of the saved secrets (yet): "" from [decrypt_secret] then says nothing about
/// the secret.
pub fn credentials_missing() -> bool {
    !GONE.load(std::sync::atomic::Ordering::SeqCst) && !CACHE.lock().is_ok_and(|c| c.as_ref().is_some_and(|m| m.contains_key(CREDENTIALS)))
}

/// The saved secret; "" when it can't be decrypted.
pub fn decrypt_secret(enc: &str) -> String {
    if enc.is_empty() {
        return String::new();
    }
    let Some(key) = credentials() else { return String::new() };
    unb64(enc).and_then(|d| open(&key, &d)).and_then(|p| String::from_utf8(p).ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_waits_for_its_turn_only_so_long() {
        let held = GETTING.lock().unwrap_or_else(|e| e.into_inner());
        let t = Instant::now();
        assert!(turn(Some(t + Duration::from_millis(200))).is_none());
        assert!(t.elapsed() < Duration::from_secs(2));
        drop(held);
        assert!(turn(Some(Instant::now() + Duration::from_secs(5))).is_some());
        assert!(turn(None).is_some());
    }

    #[test]
    fn an_answer_comes_while_every_worker_waits() {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let rx = std::sync::Arc::new(Mutex::new(rx));
        for _ in 0..8 {
            let rx = rx.clone();
            crate::rt::rt().spawn(async move { let _ = rx.lock().unwrap_or_else(|e| e.into_inner()).recv(); });
        }
        std::thread::sleep(Duration::from_millis(200));
        let (done, answer) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(block(None, async { tokio::time::sleep(Duration::from_millis(100)).await; 1u8 })));
        let got = answer.recv_timeout(Duration::from_secs(5));
        drop(tx);
        assert_eq!(got, Ok(Some(1)));
    }

    #[test]
    fn no_answer_in_time_is_none() {
        let t = Instant::now();
        let r: Option<u8> = block(Some(t + Duration::from_millis(200)), async {
            std::future::pending::<()>().await;
            1
        });
        assert_eq!(r, None);
        assert!(t.elapsed() < Duration::from_secs(2));
        // Without a limit it's waited for.
        assert_eq!(block(None, async { tokio::time::sleep(Duration::from_millis(300)).await; 1u8 }), Some(1));
    }
}
