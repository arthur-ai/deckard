//! Where Deckard keeps a source's credentials: the OS keychain.
//!
//!   macOS   the login Keychain, service `ai.arthur.deckard`, one item per key (untested)
//!   Linux   the Secret Service (gnome-keyring, KWallet, KeePassXC) over D-Bus, items
//!           labelled "Deckard: <key>" with attributes {application, key}
//!
//! When no keychain answers (a minimal Wayland session with no Secret Service running,
//! say), the secrets go to `secrets.json` in Deckard's data folder, readable by this user
//! only (0600). That is weaker than a keychain, which can encrypt at rest and lock: the app
//! says so where it stores one ([`OsSecrets::warning`]).
//!
//! `DECKARD_SECRETS=file` forces the file, for tests and headless runs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use deckard_core::secrets::{SecretError, SecretStore};

pub const SERVICE: &str = "ai.arthur.deckard";
const FILE_NAME: &str = "secrets.json";

/// Which store the secrets are in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Backend {
    Keychain,
    /// The private file, and why the keychain wasn't used.
    File { path: PathBuf, reason: String },
}

pub struct OsSecrets {
    backend: Backend,
    file_lock: Mutex<()>,
}

impl OsSecrets {
    /// The keychain if one answers, else the file in `data_dir`.
    pub fn open(data_dir: &Path) -> Self {
        let file = data_dir.join(FILE_NAME);
        let backend = if std::env::var("DECKARD_SECRETS").as_deref() == Ok("file") {
            Backend::File { path: file, reason: "DECKARD_SECRETS=file".into() }
        } else {
            match keychain::probe() {
                Ok(()) => Backend::Keychain,
                Err(reason) => Backend::File { path: file, reason },
            }
        };
        Self { backend, file_lock: Mutex::new(()) }
    }

    /// A store in the private file only.
    pub fn file(data_dir: &Path) -> Self {
        Self {
            backend: Backend::File { path: data_dir.join(FILE_NAME), reason: "chosen".into() },
            file_lock: Mutex::new(()),
        }
    }

    pub fn backend(&self) -> &Backend {
        &self.backend
    }

    /// Where secrets are kept, for the UI.
    pub fn describe(&self) -> String {
        match &self.backend {
            Backend::Keychain if cfg!(target_os = "macos") => "your login Keychain".into(),
            Backend::Keychain => "your keyring (Secret Service)".into(),
            Backend::File { path, .. } => format!("{}, readable only by you", path.display()),
        }
    }

    /// What the UI should warn about where it stores a secret, if anything.
    pub fn warning(&self) -> Option<String> {
        match &self.backend {
            Backend::Keychain => None,
            Backend::File { path, reason } => Some(format!(
                "No keychain is available ({reason}), so Deckard keeps credentials in {}, \
                 readable only by you but not encrypted.",
                path.display()
            )),
        }
    }
}

impl SecretStore for OsSecrets {
    fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
        match &self.backend {
            Backend::Keychain => keychain::get(key),
            Backend::File { path, .. } => {
                let _g = self.file_lock.lock().unwrap();
                Ok(file::read(path)?.remove(key))
            }
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
        match &self.backend {
            Backend::Keychain => keychain::set(key, value),
            Backend::File { path, .. } => {
                let _g = self.file_lock.lock().unwrap();
                let mut all = file::read(path)?;
                all.insert(key.to_string(), value.to_string());
                file::write(path, &all)
            }
        }
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        match &self.backend {
            Backend::Keychain => keychain::delete(key),
            Backend::File { path, .. } => {
                let _g = self.file_lock.lock().unwrap();
                let mut all = file::read(path)?;
                if all.remove(key).is_some() {
                    file::write(path, &all)?;
                }
                Ok(())
            }
        }
    }
}

mod file {
    use super::*;
    use std::io::Write as _;

    pub fn read(path: &Path) -> Result<BTreeMap<String, String>, SecretError> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| SecretError(format!("{} is damaged: {e}", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(SecretError(format!("could not read {}: {e}", path.display()))),
        }
    }

    /// Written to a 0600 temporary file and renamed into place, so the secrets are never
    /// readable by anyone else, even for a moment, and never half-written.
    pub fn write(path: &Path, all: &BTreeMap<String, String>) -> Result<(), SecretError> {
        let err = |e: std::io::Error| SecretError(format!("could not write {}: {e}", path.display()));
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        let tmp = path.with_extension("json.tmp");
        let _ = std::fs::remove_file(&tmp);
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp).map_err(err)?;
        f.write_all(&serde_json::to_vec_pretty(all).expect("strings serialize")).map_err(err)?;
        f.sync_all().map_err(err)?;
        std::fs::rename(&tmp, path).map_err(err)
    }
}

#[cfg(target_os = "linux")]
mod keychain {
    use super::*;
    use oo7::dbus::{Collection, Service};

    fn attributes(key: &str) -> Vec<(&str, &str)> {
        vec![("application", SERVICE), ("key", key)]
    }

    fn err(e: impl std::fmt::Display) -> SecretError {
        SecretError(format!("the keyring refused: {e}"))
    }

    /// The default collection, unlocked (the keyring may ask the user to unlock it).
    async fn collection() -> Result<Collection, oo7::dbus::Error> {
        let service = Service::new().await?;
        let c = service.default_collection().await?;
        if c.is_locked().await? {
            c.unlock(None).await?;
        }
        Ok(c)
    }

    fn block<T>(f: impl std::future::Future<Output = T>) -> T {
        futures_lite::future::block_on(f)
    }

    /// Whether a Secret Service answers, without unlocking anything or prompting. Bounded:
    /// a service that's registered but hung must not hold up the app's start.
    pub fn probe() -> Result<(), String> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let r = block(async {
                let service = Service::new().await?;
                service.default_collection().await.map(|_| ())
            });
            let _ = tx.send(r.map_err(|e| e.to_string()));
        });
        match rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(format!("no Secret Service answered: {e}")),
            Err(_) => Err("the Secret Service didn't answer within 5 s".into()),
        }
    }

    pub fn get(key: &str) -> Result<Option<String>, SecretError> {
        block(async {
            let c = collection().await.map_err(err)?;
            let items = c.search_items(&attributes(key)).await.map_err(err)?;
            let Some(item) = items.first() else { return Ok(None) };
            let secret = item.secret().await.map_err(err)?;
            String::from_utf8(secret.as_bytes().to_vec())
                .map(Some)
                .map_err(|_| SecretError("a stored credential is not text".into()))
        })
    }

    pub fn set(key: &str, value: &str) -> Result<(), SecretError> {
        block(async {
            let c = collection().await.map_err(err)?;
            c.create_item(&format!("Deckard: {key}"), &attributes(key), oo7::Secret::text(value), true, None)
                .await
                .map_err(err)?;
            Ok(())
        })
    }

    pub fn delete(key: &str) -> Result<(), SecretError> {
        block(async {
            let c = collection().await.map_err(err)?;
            for item in c.search_items(&attributes(key)).await.map_err(err)? {
                item.delete(None).await.map_err(err)?;
            }
            Ok(())
        })
    }
}

// UNTESTED: written against security-framework 3's documented API; no Mac here.
#[cfg(target_os = "macos")]
mod keychain {
    use super::*;
    use security_framework::passwords;

    const NOT_FOUND: i32 = -25300; // errSecItemNotFound

    pub fn probe() -> Result<(), String> {
        Ok(())
    }

    pub fn get(key: &str) -> Result<Option<String>, SecretError> {
        match passwords::get_generic_password(SERVICE, key) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| SecretError("a stored credential is not text".into())),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(SecretError(format!("the Keychain refused: {e}"))),
        }
    }

    pub fn set(key: &str, value: &str) -> Result<(), SecretError> {
        passwords::set_generic_password(SERVICE, key, value.as_bytes())
            .map_err(|e| SecretError(format!("the Keychain refused: {e}")))
    }

    pub fn delete(key: &str) -> Result<(), SecretError> {
        match passwords::delete_generic_password(SERVICE, key) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == NOT_FOUND => Ok(()),
            Err(e) => Err(SecretError(format!("the Keychain refused: {e}"))),
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod keychain {
    use super::*;
    pub fn probe() -> Result<(), String> {
        Err("this platform's keychain isn't supported yet".into())
    }
    pub fn get(_: &str) -> Result<Option<String>, SecretError> {
        unreachable!()
    }
    pub fn set(_: &str, _: &str) -> Result<(), SecretError> {
        unreachable!()
    }
    pub fn delete(_: &str) -> Result<(), SecretError> {
        unreachable!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_store_keeps_deletes_and_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let s = OsSecrets::file(dir.path());
        assert_eq!(s.get("a").unwrap(), None);
        s.set("a", "one").unwrap();
        s.set("b", "two").unwrap();
        s.set("a", "uno").unwrap();
        assert_eq!(s.get("a").unwrap().as_deref(), Some("uno"));
        s.delete("b").unwrap();
        s.delete("missing").unwrap();
        assert_eq!(s.get("b").unwrap(), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(dir.path().join(FILE_NAME)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(s.warning().is_some(), "the file store is announced");
        assert!(!dir.path().join("secrets.json.tmp").exists());
    }

    #[test]
    fn a_damaged_file_is_an_error_not_an_empty_store() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE_NAME), "{not json").unwrap();
        let s = OsSecrets::file(dir.path());
        assert!(s.get("a").is_err());
        assert!(s.set("a", "x").is_err(), "a write must not wipe what it couldn't read");
    }

    /// Writes one item to this user's real keychain and removes it. Opt in:
    /// DECKARD_KEYCHAIN_TEST=1 cargo test -p deckard-secrets
    #[test]
    fn the_os_keychain_round_trips() {
        if std::env::var("DECKARD_KEYCHAIN_TEST").as_deref() != Ok("1") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let s = OsSecrets::open(dir.path());
        assert_eq!(s.backend(), &Backend::Keychain, "{:?}", s.warning());
        let key = format!("deckard-test-{}", std::process::id());
        s.set(&key, "hunter2").unwrap();
        assert_eq!(s.get(&key).unwrap().as_deref(), Some("hunter2"));
        s.set(&key, "replaced").unwrap();
        assert_eq!(s.get(&key).unwrap().as_deref(), Some("replaced"));
        s.delete(&key).unwrap();
        assert_eq!(s.get(&key).unwrap(), None);
        assert!(!dir.path().join(FILE_NAME).exists(), "nothing went to the file");
    }
}
