//! Inbox items marked done outlive the app, and a file from before they existed opens.

use chrono::{TimeZone, Utc};
use deckard_store::Store;

#[test]
fn acknowledged_items_persist_and_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("inventory.sqlite");
    let at = Utc.with_ymd_and_hms(2026, 12, 8, 10, 0, 0).unwrap();
    {
        let mut s = Store::open(&path).unwrap();
        s.acknowledge(&["a".into(), "b".into()], at).unwrap();
        s.reopen(&["a".into()]).unwrap();
    }
    let s = Store::open(&path).unwrap();
    let done = s.acknowledged().unwrap();
    assert_eq!(done.len(), 1);
    assert_eq!(done.get("b"), Some(&at));
}

#[test]
fn a_version_one_file_gains_the_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("inventory.sqlite");
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch("CREATE TABLE events (id INTEGER PRIMARY KEY); PRAGMA user_version = 1;").unwrap();
    }
    let mut s = Store::open(&path).unwrap();
    s.acknowledge(&["x".into()], Utc::now()).unwrap();
    assert!(s.acknowledged().unwrap().contains_key("x"));
}
