//! One Deckard per user and data folder.
//!
//! The first instance takes an exclusive lock on `instance.lock` in the data folder and
//! listens on a Unix socket. A later launch can't take the lock, so it connects and asks
//! the running one to show its window, passing its `XDG_ACTIVATION_TOKEN` so that on
//! Wayland the window may take focus, then exits. The lock decides who runs: two first
//! launches at the same moment can't both win, and the loser retries the socket while the
//! winner is still binding it. A crashed instance's lock goes with its process.

use std::fs::File;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What another launch asks of the running instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Show the window. The token, if any, is the asking launch's activation token.
    Open { activation_token: Option<String> },
}

pub enum Launch {
    /// This is the only instance. Keep the guard for as long as the process runs.
    First(Guard),
    /// Another instance was running and has been asked to open its window.
    HandedOff,
}

pub struct Guard {
    _lock: File,
    socket: PathBuf,
    listener: Option<UnixListener>,
}

impl Guard {
    /// Serve other launches' requests on a thread of its own.
    pub fn serve(&mut self, mut on_request: impl FnMut(Request) + Send + 'static) -> std::io::Result<()> {
        let listener = self.listener.take().expect("served once");
        std::thread::Builder::new().name("single-instance".into()).spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                if BufReader::new(stream).read_line(&mut line).is_ok() {
                    if let Some(rest) = line.trim_end().strip_prefix("open") {
                        let token = rest.trim();
                        on_request(Request::Open {
                            activation_token: (!token.is_empty()).then(|| token.to_string()),
                        });
                    }
                }
            }
        })?;
        Ok(())
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// The socket for the instance that owns `data_dir`: in `XDG_RUNTIME_DIR`, named for the
/// folder, so separate data folders (tests, other users' homes) are separate instances.
pub fn socket_path(data_dir: &Path) -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("deckard-{}", unsafe { libc::getuid() })));
    let _ = std::fs::create_dir_all(&dir);
    let canonical = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    dir.join(format!("ai.arthur.deckard-{:016x}.sock", fnv1a(canonical.as_os_str().as_encoded_bytes())))
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
}

/// Become the instance for `data_dir`, or hand off to the one that is.
pub fn claim(data_dir: &Path, activation_token: Option<&str>) -> std::io::Result<Launch> {
    std::fs::create_dir_all(data_dir)?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(data_dir.join("instance.lock"))?;
    let socket = socket_path(data_dir);
    // SAFETY: a valid fd for the call's duration.
    let locked = unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&lock), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    if locked {
        let _ = std::fs::remove_file(&socket); // left by an instance that crashed
        let listener = UnixListener::bind(&socket)?;
        return Ok(Launch::First(Guard { _lock: lock, socket, listener: Some(listener) }));
    }
    // Someone holds the lock: they may still be binding the socket.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match UnixStream::connect(&socket) {
            Ok(mut stream) => {
                writeln!(stream, "open {}", activation_token.unwrap_or(""))?;
                return Ok(Launch::HandedOff);
            }
            Err(e) if Instant::now() >= deadline => {
                return Err(std::io::Error::new(
                    e.kind(),
                    format!("Deckard is already running but didn't answer at {}: {e}", socket.display()),
                ));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_second_launch_hands_its_token_to_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let Launch::First(mut guard) = claim(dir.path(), None).unwrap() else { panic!("first") };
        let (tx, rx) = mpsc::channel();
        guard.serve(move |r| tx.send(r).unwrap()).unwrap();
        assert!(matches!(claim(dir.path(), Some("tok-123")).unwrap(), Launch::HandedOff));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            Request::Open { activation_token: Some("tok-123".into()) }
        );
        drop(guard);
        assert!(!socket_path(dir.path()).exists());
        // With the first gone, the next launch is first again.
        assert!(matches!(claim(dir.path(), None).unwrap(), Launch::First(_)));
    }

    #[test]
    fn two_first_launches_at_once_make_one_instance() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let results: Vec<_> = (0..8)
            .map(|_| {
                let (path, barrier) = (path.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    // flock is per open file description, so threads contend as processes do.
                    match claim(&path, None).unwrap() {
                        Launch::First(mut g) => {
                            g.serve(|_| {}).unwrap();
                            std::thread::sleep(Duration::from_millis(500));
                            true
                        }
                        Launch::HandedOff => false,
                    }
                })
            })
            .collect();
        let firsts = results.into_iter().map(|h| h.join().unwrap()).filter(|f| *f).count();
        assert_eq!(firsts, 1);
    }
}
