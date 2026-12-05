//! A SIEM query's result rows as records. Port of `discovery/siem/records.py` and
//! `job_executors/discovery_output_contract.py`'s column check.
//!
//! A row becomes a record only if pydantic would accept it as a `DiscoveryOutputRecord`:
//! the checks below are pydantic's lax-mode ones for each field's type, so a row the
//! engine skips is skipped here too. Rows are only skipped, never fatal; the reasons are
//! logged in this port's own words.

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use serde_json::{Map, Value, json};

use deckard_core::{scan::Record, scan::ScanError, time::isoformat_utc};

const REQUIRED: &[&str] = &["external_id", "name", "last_seen"];
const OPTIONAL: &[&str] = &["llm_models", "tools", "sub_agents", "data_sources", "runs_on", "platform"];
const CONNECTOR_SUPPLIED: &[&str] = &["creation_source", "task_id"];

/// `check_columns`: (missing, unmapped), each sorted.
pub fn check_columns(columns: &[String]) -> (Vec<String>, Vec<String>) {
    let supplied: std::collections::BTreeSet<&str> = columns.iter().map(String::as_str).collect();
    let mut missing: Vec<String> = REQUIRED.iter().filter(|c| !supplied.contains(*c)).map(|c| c.to_string()).collect();
    missing.sort();
    let unmapped = supplied
        .iter()
        .filter(|c| !REQUIRED.contains(c) && !OPTIONAL.contains(c) && !CONNECTOR_SUPPLIED.contains(c))
        .map(|c| c.to_string())
        .collect();
    (missing, unmapped)
}

/// `require_contract_columns`: the failing check, for the outcome, with the error.
pub fn require_contract_columns(columns: &[String], subject: &str) -> Result<(), (ScanError, Value)> {
    let (missing, unmapped) = check_columns(columns);
    if missing.is_empty() && unmapped.is_empty() {
        return Ok(());
    }
    let mut parts = Vec::new();
    if !missing.is_empty() {
        parts.push(format!("missing {}", missing.join(", ")));
    }
    if !unmapped.is_empty() {
        parts.push(format!("{} not described by the contract", unmapped.join(", ")));
    }
    let check = json!({
        "outcome": "fail",
        "missing_columns": missing,
        "unmapped_columns": unmapped,
        "checked_at": isoformat_utc(Utc::now()),
    });
    Err((
        ScanError::Contract(format!(
            "{subject} does not satisfy the discovery output contract: {}.",
            parts.join("; ")
        )),
        check,
    ))
}

/// A pydantic datetime, as it dumps: aware, or naive (no offset written).
enum PyDateTime {
    Aware(DateTime<FixedOffset>),
    Naive(NaiveDateTime),
}

impl PyDateTime {
    fn dump(&self) -> String {
        match self {
            PyDateTime::Aware(t) => deckard_core::time::pydantic_datetime(*t),
            PyDateTime::Naive(n) => {
                let micros = n.and_utc().timestamp_subsec_micros();
                let base = n.format("%Y-%m-%dT%H:%M:%S").to_string();
                if micros == 0 { base } else { format!("{base}.{micros:06}") }
            }
        }
    }
}

/// pydantic's datetime from a unix time: milliseconds past 2e10.
fn from_unix(value: f64) -> Option<PyDateTime> {
    let seconds = if value.abs() > 20_000_000_000.0 { value / 1000.0 } else { value };
    let whole = seconds.floor();
    let mut micros = ((seconds - whole) * 1_000_000.0).round() as i64;
    let mut whole = whole as i64;
    if micros >= 1_000_000 {
        whole += 1;
        micros -= 1_000_000;
    }
    let t = Utc.timestamp_opt(whole, (micros * 1000) as u32).single()?;
    Some(PyDateTime::Aware(t.fixed_offset()))
}

/// speedate's datetime: `YYYY-MM-DD`, optionally `[T t _ space]HH:MM[:SS[.f+]]` and
/// `Z`, `±HH:MM` or `±HHMM`; else a number, as a unix time.
fn parse_datetime(text: &str) -> Option<PyDateTime> {
    if let Some(t) = parse_iso(text) {
        return Some(t);
    }
    let number = text.parse::<f64>().ok().filter(|n| n.is_finite())?;
    if !text.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b'-' || b == b'+') {
        return None;
    }
    from_unix(number)
}

fn parse_iso(text: &str) -> Option<PyDateTime> {
    if !text.is_ascii() || text.len() < 10 {
        return None;
    }
    let b = text.as_bytes();
    let num = |s: &[u8]| -> Option<u32> {
        (s.iter().all(u8::is_ascii_digit) && !s.is_empty()).then(|| std::str::from_utf8(s).ok()?.parse().ok())?
    };
    if b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(num(&b[0..4])? as i32, num(&b[5..7])?, num(&b[8..10])?)?;
    if b.len() == 10 {
        return Some(PyDateTime::Naive(date.and_hms_opt(0, 0, 0)?));
    }
    if !matches!(b[10], b'T' | b't' | b'_' | b' ') || b.len() < 16 || b[13] != b':' {
        return None;
    }
    let (h, m) = (num(&b[11..13])?, num(&b[14..16])?);
    let mut i = 16;
    let (mut s, mut micros) = (0, 0);
    if i < b.len() && b[i] == b':' {
        s = num(b.get(i + 1..i + 3)?)?;
        i += 3;
        if i < b.len() && (b[i] == b'.' || b[i] == b',') {
            let start = i + 1;
            let mut end = start;
            while end < b.len() && b[end].is_ascii_digit() {
                end += 1;
            }
            if end == start {
                return None;
            }
            let six = &text[start..end.min(start + 6)];
            micros = num(six.as_bytes())? * 10u32.pow(6 - six.len() as u32);
            i = end;
        }
    }
    let time = NaiveTime::from_hms_micro_opt(h, m, s, micros)?;
    let naive = date.and_time(time);
    let rest = &text[i..];
    if rest.is_empty() {
        return Some(PyDateTime::Naive(naive));
    }
    let offset = if rest == "Z" || rest == "z" {
        0
    } else {
        let sign = match rest.as_bytes()[0] {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        let body = rest[1..].replace(':', "");
        if body.len() != 4 || (rest.len() == 6 && rest.as_bytes()[3] != b':') {
            return None;
        }
        let (oh, om) = (num(&body.as_bytes()[0..2])?, num(&body.as_bytes()[2..4])?);
        if oh > 23 || om > 59 {
            return None;
        }
        sign * (oh * 3600 + om * 60) as i32
    };
    let offset = FixedOffset::east_opt(offset)?;
    Some(PyDateTime::Aware(offset.from_local_datetime(&naive).single()?))
}

fn last_seen(v: &Value) -> Option<PyDateTime> {
    match v {
        Value::String(s) => parse_datetime(s),
        Value::Number(n) => from_unix(n.as_f64()?),
        _ => None,
    }
}

/// A `str` field: a JSON string.
fn text(v: Option<&Value>) -> Option<&str> {
    v?.as_str()
}

/// One named object (`LLMModel`, `SubAgent`, `DataSource`) or a `Tool`.
fn named_object(column: &str, key: &str, item: &Value) -> Option<Value> {
    let item = match item {
        Value::String(s) => json!({key: s}),
        other => other.clone(),
    };
    let object = item.as_object()?;
    let value = text(object.get(key))?;
    if column != "tools" {
        return Some(json!({key: value}));
    }
    let arguments = match object.get("arguments") {
        None => Vec::new(),
        Some(Value::Array(args)) => args
            .iter()
            .map(|a| {
                let a = a.as_object()?;
                let name = text(a.get("name"))?;
                let kind = text(a.get("type").or_else(|| a.get("type_")))?;
                Some(json!({"name": name, "type_": kind}))
            })
            .collect::<Option<Vec<_>>>()?,
        Some(_) => return None,
    };
    Some(json!({"name": value, "arguments": arguments}))
}

/// `_as_named_objects` and the list's validation.
fn named_list(column: &str, key: &str, value: &Value) -> Result<Option<Value>, ()> {
    let items = match value {
        Value::Null => return Ok(None),
        Value::String(_) => vec![value.clone()],
        Value::Array(items) => items.clone(),
        _ => return Err(()),
    };
    items.iter().map(|i| named_object(column, key, i)).collect::<Option<Vec<_>>>().map(|v| Some(Value::Array(v))).ok_or(())
}

/// A row as a `DiscoveryOutputRecord`, dumped, or None if pydantic refuses it.
fn output_record(row: &Map<String, Value>) -> Option<Map<String, Value>> {
    let mut out = Map::new();
    for key in ["external_id", "name"] {
        let v = text(row.get(key))?;
        if v.is_empty() || deckard_core::py::strip(v).is_empty() {
            return None;
        }
        out.insert(key.into(), json!(v));
    }
    out.insert("last_seen".into(), json!(last_seen(row.get("last_seen")?)?.dump()));
    for (column, key) in [("llm_models", "name"), ("tools", "name"), ("sub_agents", "name"), ("data_sources", "url")] {
        if let Some(v) = row.get(column)
            && let Some(list) = named_list(column, key, v).ok()?
        {
            out.insert(column.into(), list);
        }
    }
    for (column, allowed) in
        [("runs_on", &["aws", "azure", "gcp", "endpoint", "unknown"][..]), ("platform", &["darwin", "linux", "windows"][..])]
    {
        match row.get(column) {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) if allowed.contains(&s.as_str()) => {
                out.insert(column.into(), json!(s));
            }
            Some(_) => return None,
        }
    }
    Some(out)
}

/// `records_from_rows`.
pub fn records_from_rows(
    rows: &[Map<String, Value>],
    vendor: &str,
    instance: &str,
    query: &str,
    scope: Option<&str>,
) -> Vec<Record> {
    let mut records = Vec::new();
    let mut skipped = 0;
    for row in rows {
        let Some(mut record) = output_record(row) else {
            skipped += 1;
            continue;
        };
        let mut address = Map::new();
        address.insert("instance".into(), json!(instance));
        if let Some(scope) = scope {
            address.insert("scope".into(), json!(scope));
        }
        address.insert("resource_id".into(), record["external_id"].clone());
        address.insert("query".into(), json!(query));
        record.insert(
            "creation_source".into(),
            json!({
                "vendor": vendor,
                "address": address,
                "observations": {"occurrences": [], "permissions": [], "service_names": []},
                "type": "SIEM",
            }),
        );
        records.push(Record::Agent(Value::Object(record)));
    }
    if skipped > 0 {
        log::warn!("{vendor}: {skipped} of {} result row(s) skipped as invalid", rows.len());
    }
    records
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dump(v: Value) -> Option<String> {
        last_seen(&v).map(|t| t.dump())
    }

    #[test]
    fn datetimes_as_pydantic_reads_them() {
        assert_eq!(dump(json!("2026-01-01")).unwrap(), "2026-01-01T00:00:00");
        assert_eq!(dump(json!("2026-01-01T10:00")).unwrap(), "2026-01-01T10:00:00");
        assert_eq!(dump(json!("2026-01-01T10:00:00.1234567Z")).unwrap(), "2026-01-01T10:00:00.123456Z");
        assert_eq!(dump(json!("2026-01-01T10:00:00+0200")).unwrap(), "2026-01-01T10:00:00+02:00");
        assert!(dump(json!("2026-01-01T10:00:00+02")).is_none());
        assert_eq!(dump(json!("1767225600123")).unwrap(), "2026-01-01T00:00:00.123000Z");
        assert_eq!(dump(json!("1767225600.5")).unwrap(), "2026-01-01T00:00:00.500000Z");
        assert_eq!(dump(json!(1767225600.25)).unwrap(), "2026-01-01T00:00:00.250000Z");
        assert!(dump(json!(true)).is_none());
        assert_eq!(dump(json!("2026-01-01T10:00:00.000+00:00")).unwrap(), "2026-01-01T10:00:00Z");
        assert_eq!(dump(json!("20260101")).unwrap(), "1970-08-23T11:48:21Z");
        assert_eq!(dump(json!("2026-01-01T10:00:00-00:00")).unwrap(), "2026-01-01T10:00:00Z");
        assert!(dump(json!("  2026-01-01")).is_none());
        assert_eq!(dump(json!(-5)).unwrap(), "1969-12-31T23:59:55Z");
        assert!(dump(json!("2026-01-01T24:00:00")).is_none());
        assert!(dump(json!("2026-01-01T10:00:60")).is_none());
        assert_eq!(dump(json!("2026-01-01_10:00:00")).unwrap(), "2026-01-01T10:00:00");
    }

    #[test]
    fn rows() {
        let rows: Vec<Map<String, Value>> = serde_json::from_value(json!([
            {"external_id": "a", "name": "n", "last_seen": "2026-01-01T00:00:00Z", "tools": [{"name": "t", "arguments": [{"name": "x", "type": "str"}], "extra": 1}, "u"], "data_sources": "s3://b", "sub_agents": null, "runs_on": "aws"},
            {"external_id": " ", "name": "n", "last_seen": "2026-01-01T00:00:00Z"},
            {"external_id": "b", "name": "n", "last_seen": "2026-01-01T00:00:00Z", "llm_models": [1]},
            {"external_id": "c", "name": "n", "last_seen": "2026-01-01T00:00:00Z", "runs_on": "AWS"},
        ]))
        .unwrap();
        let records = records_from_rows(&rows, "v", "i", "q", None);
        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].body()["tools"],
            json!([{"name": "t", "arguments": [{"name": "x", "type_": "str"}]}, {"name": "u", "arguments": []}])
        );
    }
}
