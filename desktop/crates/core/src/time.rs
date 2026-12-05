//! Timestamps written exactly as the engine writes them. Two formats reach the wire:
//! `datetime.isoformat()` (event and outcome times, error messages) and pydantic's JSON
//! dump (a record's `last_seen`), which differ in how they spell UTC.

use chrono::{DateTime, FixedOffset, SecondsFormat, TimeZone, Utc};

/// Python's `datetime.isoformat()`: `+00:00`, microseconds only when set.
pub fn python_isoformat(t: DateTime<FixedOffset>) -> String {
    let micros = t.timestamp_subsec_micros();
    let base = t.format("%Y-%m-%dT%H:%M:%S").to_string();
    let offset = t.format("%:z").to_string();
    if micros == 0 { format!("{base}{offset}") } else { format!("{base}.{micros:06}{offset}") }
}

/// `python_isoformat` for a UTC time.
pub fn isoformat_utc(t: DateTime<Utc>) -> String {
    python_isoformat(t.into())
}

/// How pydantic dumps a datetime in JSON mode: as `isoformat`, but UTC as `Z`.
pub fn pydantic_datetime(t: DateTime<FixedOffset>) -> String {
    if t.offset().local_minus_utc() == 0 {
        let micros = t.timestamp_subsec_micros();
        let base = t.to_utc().to_rfc3339_opts(SecondsFormat::Secs, true);
        let base = base.trim_end_matches('Z');
        if micros == 0 { format!("{base}Z") } else { format!("{base}.{micros:06}Z") }
    } else {
        python_isoformat(t)
    }
}

/// `datetime.fromtimestamp(seconds, tz=timezone.utc)`, or None where Python raises:
/// outside years 1 to 9999.
pub fn from_unix_seconds(seconds: i128) -> Option<DateTime<Utc>> {
    const MIN: i128 = -62_135_596_800; // 0001-01-01T00:00:00Z
    const MAX: i128 = 253_402_300_799; // 9999-12-31T23:59:59Z
    if !(MIN..=MAX).contains(&seconds) {
        return None;
    }
    Utc.timestamp_opt(i64::try_from(seconds).ok()?, 0).single()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_is_spelled_both_ways() {
        let t = from_unix_seconds(1_700_000_000).unwrap();
        assert_eq!(isoformat_utc(t), "2023-11-14T22:13:20+00:00");
        assert_eq!(pydantic_datetime(t.into()), "2023-11-14T22:13:20Z");
        assert!(from_unix_seconds(253_402_300_800).is_none());
    }
}
