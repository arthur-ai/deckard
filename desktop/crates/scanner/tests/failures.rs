//! The ways a scan fails, against a stand-in runner: the bundle layout is real, the
//! `bin/discover` is a script that misbehaves on purpose.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use deckard_scanner::{scan, Bundle, Options, ScanError, INVENTORY_FILE};

fn bundle_with(dir: &Path, discover: &str, with_osqueryi: bool) -> Bundle {
    let res = dir.join("resources");
    fs::create_dir_all(res.join("ai-detection-spec/bin")).unwrap();
    let d = res.join("ai-detection-spec/bin/discover");
    fs::write(&d, discover).unwrap();
    fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
    write_sums(&res.join("ai-detection-spec"));
    if with_osqueryi {
        fs::create_dir_all(res.join("osquery")).unwrap();
        let o = res.join("osquery/osqueryi");
        fs::write(&o, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&o, fs::Permissions::from_mode(0o755)).unwrap();
    }
    Bundle::at(&res)
}

/// SHA256SUMS for everything under the spec root, as the vendored tree carries.
fn write_sums(spec_root: &Path) {
    use sha2::{Digest, Sha256};
    let d = spec_root.join("bin/discover");
    let hex: String = Sha256::digest(fs::read(&d).unwrap()).iter().map(|b| format!("{b:02x}")).collect();
    fs::write(spec_root.join("SHA256SUMS"), format!("{hex}  ./bin/discover\n")).unwrap();
}

// The stand-in writes its arguments' --write/--status targets like the real runner.
const WRITES_OK: &str = r#"#!/bin/bash
while [ $# -gt 0 ]; do case "$1" in --write) w="$2"; shift 2;; --status) s="$2"; shift 2;; *) shift;; esac; done
printf '[{"kind":"file","id":"x","loc":"/x","ver":"","extra":"","perms":""}]' > "$w"
echo "ok 2026-12-05T00:00:00Z rows=1 filesystem-linux=ok" > "$s"
"#;

fn opts(secs: u64) -> Options {
    Options { timeout: Duration::from_secs(secs), ..Options::default() }
}

#[test]
fn a_good_run_writes_the_local_sources_folder() {
    let t = tempfile::tempdir().unwrap();
    let b = bundle_with(t.path(), WRITES_OK, true);
    let out = t.path().join("local-scan");
    let s = scan(&b, &out, &opts(10)).unwrap();
    assert_eq!(s.rows.len(), 1);
    for f in ["inventory.json", "machine.json", "status.txt"] {
        assert!(out.join(f).is_file(), "{f}");
    }
}

#[test]
fn missing_osqueryi_is_an_install_problem_not_a_fallback() {
    let t = tempfile::tempdir().unwrap();
    let b = bundle_with(t.path(), WRITES_OK, false);
    let e = scan(&b, &t.path().join("o"), &opts(10)).unwrap_err();
    assert!(matches!(e, ScanError::Bundle(_)), "{e}");
}

#[test]
fn nonzero_exit_fails_and_keeps_the_last_good_scan() {
    let t = tempfile::tempdir().unwrap();
    let out = t.path().join("local-scan");
    let good = bundle_with(t.path(), WRITES_OK, true);
    scan(&good, &out, &opts(10)).unwrap();
    let before = fs::read(out.join(INVENTORY_FILE)).unwrap();

    let bad = bundle_with(t.path(), "#!/bin/bash\necho 'discover: no osqueryi found' >&2\nexit 1\n", true);
    let e = scan(&bad, &out, &opts(10)).unwrap_err();
    assert!(matches!(e, ScanError::Failed { .. }), "{e}");
    assert!(e.to_string().contains("no osqueryi found"));
    assert_eq!(fs::read(out.join(INVENTORY_FILE)).unwrap(), before);
}

#[test]
fn malformed_payload_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let script = r#"#!/bin/bash
while [ $# -gt 0 ]; do case "$1" in --write) w="$2"; shift 2;; --status) s="$2"; shift 2;; *) shift;; esac; done
printf '[{"kind":' > "$w"; echo "ok 2026-12-05T00:00:00Z rows=1" > "$s"
"#;
    let b = bundle_with(t.path(), script, true);
    let e = scan(&b, &t.path().join("o"), &opts(10)).unwrap_err();
    assert!(matches!(e, ScanError::Malformed(_)), "{e}");
}

#[test]
fn a_hung_run_is_killed_with_its_children() {
    let t = tempfile::tempdir().unwrap();
    let marker = t.path().join("child.pid");
    let script = format!("#!/bin/bash\nsleep 300 &\necho $! > {}\nwait\n", marker.display());
    let b = bundle_with(t.path(), &script, true);
    let started = std::time::Instant::now();
    let e = scan(&b, &t.path().join("o"), &opts(1)).unwrap_err();
    assert!(matches!(e, ScanError::TimedOut { .. }), "{e}");
    assert!(started.elapsed() < Duration::from_secs(5));
    let pid: i32 = fs::read_to_string(&marker).unwrap().trim().parse().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    // The grandchild went with the group.
    assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "child {pid} survived");
}

#[test]
fn an_edited_runner_fails_its_checksum() {
    let t = tempfile::tempdir().unwrap();
    let b = bundle_with(t.path(), WRITES_OK, true);
    fs::write(b.spec_root.join("bin/discover"), format!("{WRITES_OK}\necho tampered\n")).unwrap();
    let e = scan(&b, &t.path().join("o"), &opts(10)).unwrap_err();
    assert!(matches!(e, ScanError::Bundle(_)), "{e}");
    assert!(e.to_string().contains("checksum"), "{e}");
}

#[test]
fn the_vendored_runner_matches_its_checksums() {
    let res = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/resources");
    Bundle::at(&res).verify().expect("packaging/resources/ai-detection-spec is intact");
}
