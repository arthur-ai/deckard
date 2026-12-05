//! What the network connectors share: reading a line, matching its destination, and
//! folding calls into one record per calling host. Port of `discovery/network/`.

pub mod extractor;
pub mod hosts;
pub mod records;

use chrono::{FixedOffset, NaiveDate, NaiveDateTime, NaiveTime};
use deckard_core::scan::ScanError;
use std::collections::BTreeMap;

/// `datetime.fromisoformat` (Python 3.13), for the forms logs write: `YYYY-MM-DD` or
/// `YYYYMMDD`, then any one separator and `HH[:MM[:SS[.f+]]]` (or `HHMM[SS]`), then `Z`
/// or `±HH[:MM[:SS]]`. Fractions past microseconds are cut. Week dates are not read.
pub fn fromisoformat(text: &str) -> Option<(NaiveDateTime, Option<FixedOffset>)> {
    if !text.is_ascii() {
        return None;
    }
    let b = text.as_bytes();
    let digits = |s: &[u8]| -> Option<u32> {
        (!s.is_empty() && s.iter().all(u8::is_ascii_digit)).then(|| std::str::from_utf8(s).ok()?.parse().ok())?
    };
    let (date, rest) = if b.len() >= 10 && b[4] == b'-' && b[7] == b'-' {
        (NaiveDate::from_ymd_opt(digits(&b[0..4])? as i32, digits(&b[5..7])?, digits(&b[8..10])?)?, &text[10..])
    } else if b.len() >= 8 && b[..8].iter().all(u8::is_ascii_digit) && (b.len() == 8 || !b[8].is_ascii_digit()) {
        (NaiveDate::from_ymd_opt(digits(&b[0..4])? as i32, digits(&b[4..6])?, digits(&b[6..8])?)?, &text[8..])
    } else {
        return None;
    };
    if chrono::Datelike::year(&date) < 1 {
        return None;
    }
    if rest.is_empty() {
        return Some((date.and_hms_opt(0, 0, 0)?, None));
    }
    let time = &rest[1..];
    let tz_pos = time.find(['+', '-', 'Z']);
    let (clock, tz) = match tz_pos {
        Some(i) => (&time[..i], Some(&time[i..])),
        None => (time, None),
    };
    let (hms, fraction) = match clock.find(['.', ',']) {
        Some(i) => (&clock[..i], Some(&clock[i + 1..])),
        None => (clock, None),
    };
    let hb = hms.as_bytes();
    let parts: Vec<u32> = if hms.contains(':') {
        let pieces: Vec<&str> = hms.split(':').collect();
        if pieces.len() > 3 || pieces.iter().any(|p| p.len() != 2) {
            return None;
        }
        pieces.iter().map(|p| digits(p.as_bytes())).collect::<Option<_>>()?
    } else {
        if !matches!(hb.len(), 2 | 4 | 6) {
            return None;
        }
        hb.chunks(2).map(digits).collect::<Option<_>>()?
    };
    if fraction.is_some() && parts.len() != 3 {
        return None;
    }
    let micros = match fraction {
        None => 0,
        Some(f) => {
            let fb = f.as_bytes();
            if fb.is_empty() || !fb.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let six: String = f.chars().take(6).collect();
            digits(six.as_bytes())? * 10u32.pow(6 - six.len() as u32)
        }
    };
    let (h, m, s) = (parts[0], *parts.get(1).unwrap_or(&0), *parts.get(2).unwrap_or(&0));
    let naive = if h == 24 && m == 0 && s == 0 && micros == 0 {
        date.succ_opt()?.and_hms_opt(0, 0, 0)?
    } else {
        date.and_time(NaiveTime::from_hms_micro_opt(h, m, s, micros)?)
    };
    let offset = match tz {
        None => None,
        Some("Z") => Some(FixedOffset::east_opt(0)?),
        Some(tz) => {
            let sign = if tz.starts_with('-') { -1 } else { 1 };
            let body = &tz[1..];
            let pieces: Vec<u32> = if body.contains(':') {
                let p: Vec<&str> = body.split(':').collect();
                if p.len() > 3 || p.iter().any(|x| x.len() != 2) {
                    return None;
                }
                p.iter().map(|x| digits(x.as_bytes())).collect::<Option<_>>()?
            } else {
                if !matches!(body.len(), 2 | 4 | 6) {
                    return None;
                }
                body.as_bytes().chunks(2).map(digits).collect::<Option<_>>()?
            };
            let secs = pieces[0] * 3600 + pieces.get(1).unwrap_or(&0) * 60 + pieces.get(2).unwrap_or(&0);
            if pieces[0] > 23 || *pieces.get(1).unwrap_or(&0) > 59 {
                return None;
            }
            Some(FixedOffset::east_opt(sign * secs as i32)?)
        }
    };
    Some((naive, offset))
}

/// `_list`: a field's entries, split on commas and newlines.
pub fn list(raw: Option<&String>) -> Vec<String> {
    raw.map(String::as_str)
        .unwrap_or_default()
        .split([',', '\n'])
        .map(|p| deckard_core::py::strip(p).to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// `extra_destinations_from` (cloudwatch_logs/connector.py), which the GCP connector
/// shares, error wording and all.
pub fn extra_destinations_from(source_fields: &BTreeMap<String, String>) -> Result<Vec<String>, ScanError> {
    const FIELD: &str = "extra_inference_hosts";
    let entries: Vec<String> =
        list(source_fields.get(FIELD)).iter().map(|e| e.to_lowercase().trim_end_matches('.').to_string()).collect();
    if entries.len() > hosts::MAX_EXTRA_DESTINATIONS {
        return Err(ScanError::Configuration(format!(
            "CloudWatch Logs {FIELD} lists {} entries; at most {} are read.",
            entries.len(),
            hosts::MAX_EXTRA_DESTINATIONS
        )));
    }
    for (i, entry) in entries.iter().enumerate() {
        if let Some(problem) = hosts::destination_problem(entry) {
            return Err(ScanError::Configuration(format!("CloudWatch Logs {FIELD} entry {} {problem}.", i + 1)));
        }
    }
    let mut out: Vec<String> = Vec::new();
    for e in entries {
        if !out.contains(&e) {
            out.push(e);
        }
    }
    Ok(out)
}

/// `_named`: up to three providers by name, then how many more.
pub fn named(providers: &[String]) -> String {
    const NAMED_PROVIDERS: usize = 3;
    if providers.len() <= NAMED_PROVIDERS {
        return providers.join(", ");
    }
    format!("{} and {} more", providers[..NAMED_PROVIDERS].join(", "), providers.len() - NAMED_PROVIDERS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isoformat() {
        let (n, o) = fromisoformat("2026-11-30T10:00:01.1234567+02:00").unwrap();
        assert_eq!(n.to_string(), "2026-11-30 10:00:01.123456");
        assert_eq!(o.unwrap().local_minus_utc(), 7200);
        assert!(fromisoformat("2026-11-30 10:00").unwrap().1.is_none());
        assert!(fromisoformat("2026-11-30").is_some());
        assert!(fromisoformat("20261130T100000Z").unwrap().1.is_some());
        assert!(fromisoformat("nope").is_none());
        assert!(fromisoformat("2026-13-01").is_none());
    }
}
