//! What a log line says: who called which destination. Port of
//! `discovery/network/extractor.py`.
//!
//! DIFFERENCES. Python's `regex` module with a 50 ms timeout per line becomes
//! `fancy-regex` (which has the lookaheads the presets need) with its backtrack limit:
//! a line that exhausts it counts as timed out. An invalid custom pattern is reported in
//! fancy-regex's words, not Python's `re`.

use chrono::{DateTime, Datelike, FixedOffset, TimeZone, Utc};
use fancy_regex::Regex;

pub const REQUIRED_GROUPS: &[&str] = &["src", "dest"];
pub const OPTIONAL_GROUPS: &[&str] = &["instance_id", "interface_id", "vpc_id", "account_id", "timestamp"];
pub const MAX_PATTERN_LENGTH: usize = 2048;
pub const MAX_LINE_LENGTH: usize = 16384;
const BACKTRACK_LIMIT: usize = 1_000_000;

pub const ROUTE53_RESOLVER_QUERY_LOG: &str = "route53_resolver_query_log";
pub const VPC_FLOW_LOG_V2: &str = "vpc_flow_log_v2";

/// The engine's preset, each optional lookahead `(?:(?=X))?` written `(?:(?=X)|)`, which
/// fancy-regex accepts and which matches the same: the lookahead if it holds, else nothing.
const ROUTE53_RESOLVER: &str = r#"^(?=.*?"query_name"\s*:\s*"(?P<dest>[^"]+)")(?=.*?"srcaddr"\s*:\s*"(?P<src>[^"]+)")(?:(?=.*?"srcids"\s*:\s*\{[^}]*"instance"\s*:\s*"(?P<instance_id>[^"]+)")|)(?:(?=.*?"vpc_id"\s*:\s*"(?P<vpc_id>[^"]+)")|)(?:(?=.*?"account_id"\s*:\s*"(?P<account_id>[^"]+)")|)(?:(?=.*?"query_timestamp"\s*:\s*"(?P<timestamp>[^"]+)")|)"#;
const VPC_FLOW_LOG_V2_PATTERN: &str = r"^2 (?P<account_id>\d{12}) (?P<interface_id>\S+) (?P<src>[0-9A-Fa-f.:]+) (?P<dest>[0-9A-Fa-f.:]+) \d+ \d+ \d+ \d+ \d+ (?P<timestamp>\d+) \d+ (?:ACCEPT|REJECT) OK$";

/// `PRESETS`, sorted by name.
pub const PRESETS: &[(&str, &str)] =
    &[(ROUTE53_RESOLVER_QUERY_LOG, ROUTE53_RESOLVER), (VPC_FLOW_LOG_V2, VPC_FLOW_LOG_V2_PATTERN)];

fn compile(pattern: &str) -> Result<Regex, fancy_regex::Error> {
    fancy_regex::RegexBuilder::new(pattern).backtrack_limit(BACKTRACK_LIMIT).build()
}

/// `pattern_problem`.
pub fn pattern_problem(pattern: &str) -> Option<String> {
    if pattern.chars().count() > MAX_PATTERN_LENGTH {
        return Some(format!("is longer than {MAX_PATTERN_LENGTH} characters"));
    }
    let compiled = match compile(pattern) {
        Ok(c) => c,
        Err(e) => return Some(format!("is not a valid regular expression ({e})")),
    };
    let names: Vec<&str> = compiled.capture_names().flatten().collect();
    let missing: Vec<String> =
        REQUIRED_GROUPS.iter().filter(|g| !names.contains(g)).map(|g| format!("(?P<{g}>...)")).collect();
    if !missing.is_empty() {
        return Some(format!("has no named group {}", missing.join(", ")));
    }
    let mut unknown: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| !REQUIRED_GROUPS.contains(n) && !OPTIONAL_GROUPS.contains(n))
        .collect();
    unknown.sort();
    unknown.dedup();
    if !unknown.is_empty() {
        let read: Vec<&str> = REQUIRED_GROUPS.iter().chain(OPTIONAL_GROUPS).copied().collect();
        return Some(format!("has named group(s) {}; the names read are {}", unknown.join(", "), read.join(", ")));
    }
    None
}

#[derive(Debug, Clone, Default)]
pub struct Extracted {
    pub src: String,
    pub dest: String,
    pub instance_id: String,
    pub interface_id: String,
    pub vpc_id: String,
    pub account_id: String,
    pub timestamp: Option<DateTime<FixedOffset>>,
}

#[derive(Debug, Default)]
pub struct ExtractionCounts {
    pub lines: usize,
    pub extracted: usize,
    pub unmatched: usize,
    pub too_long: usize,
    pub timed_out: usize,
}

pub struct Extractor {
    compiled: Regex,
    pub counts: ExtractionCounts,
}

impl Extractor {
    pub fn new(pattern: &str) -> Result<Self, String> {
        if let Some(problem) = pattern_problem(pattern) {
            return Err(format!("extraction pattern {problem}"));
        }
        Ok(Extractor { compiled: compile(pattern).map_err(|e| e.to_string())?, counts: ExtractionCounts::default() })
    }

    pub fn extract(&mut self, line: &str) -> Option<Extracted> {
        self.counts.lines += 1;
        if line.chars().count() > MAX_LINE_LENGTH {
            self.counts.too_long += 1;
            return None;
        }
        let found = match self.compiled.captures(line) {
            Ok(found) => found,
            Err(_) => {
                self.counts.timed_out += 1;
                return None;
            }
        };
        let group = |name: &str| found.as_ref().and_then(|c| c.name(name)).map(|m| m.as_str().to_string());
        let src = group("src").map(|s| deckard_core::py::strip(&s).to_string()).unwrap_or_default();
        let dest = group("dest").map(|s| deckard_core::py::strip(&s).to_string()).unwrap_or_default();
        if src.is_empty() || dest.is_empty() || src == "-" || dest == "-" {
            self.counts.unmatched += 1;
            return None;
        }
        self.counts.extracted += 1;
        Some(Extracted {
            src,
            dest,
            instance_id: value(group("instance_id")),
            interface_id: value(group("interface_id")),
            vpc_id: value(group("vpc_id")),
            account_id: value(group("account_id")),
            timestamp: parse_timestamp(group("timestamp").as_deref()),
        })
    }
}

fn value(raw: Option<String>) -> String {
    let text = deckard_core::py::strip(raw.as_deref().unwrap_or_default());
    if text == "-" { String::new() } else { text.to_string() }
}

/// `parse_timestamp`: epoch seconds or milliseconds, or ISO 8601 (UTC when it names no
/// offset).
pub fn parse_timestamp(raw: Option<&str>) -> Option<DateTime<FixedOffset>> {
    let text = deckard_core::py::strip(raw.unwrap_or_default());
    if text.is_empty() {
        return None;
    }
    if text.chars().all(|c| c.is_ascii_digit()) {
        let value: i128 = text.parse().ok()?;
        let (secs, micros) =
            if value > 100_000_000_000 { (value.div_euclid(1000), value.rem_euclid(1000) * 1000) } else { (value, 0) };
        let secs = i64::try_from(secs).ok()?;
        let t = Utc.timestamp_opt(secs, (micros * 1000) as u32).single()?;
        return (t.year() <= 9999).then(|| t.fixed_offset());
    }
    let (naive, offset) = crate::network::fromisoformat(text)?;
    let offset = offset.unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
    offset.from_local_datetime(&naive).single()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route53_preset() {
        let mut e = Extractor::new(ROUTE53_RESOLVER).unwrap();
        let line = r#"{"version":"1.100000","account_id":"123456789012","region":"us-east-1","vpc_id":"vpc-0a1","query_timestamp":"2026-11-30T10:00:00Z","query_name":"api.openai.com.","srcaddr":"10.0.1.5","srcids":{"instance":"i-0abc12345678def01"}}"#;
        let x = e.extract(line).unwrap();
        assert_eq!(x.dest, "api.openai.com.");
        assert_eq!(x.instance_id, "i-0abc12345678def01");
        assert_eq!(x.vpc_id, "vpc-0a1");
        assert!(x.timestamp.is_some());
    }

    #[test]
    fn vpc_preset() {
        let mut e = Extractor::new(VPC_FLOW_LOG_V2_PATTERN).unwrap();
        let x = e.extract("2 123456789012 eni-0a 10.0.0.5 10.1.2.3 443 49152 6 10 840 1764496800 1764496860 ACCEPT OK").unwrap();
        assert_eq!(x.interface_id, "eni-0a");
        assert_eq!(x.timestamp.unwrap().to_rfc3339(), "2025-11-30T10:00:00+00:00");
    }
}
