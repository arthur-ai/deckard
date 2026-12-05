//! What every cloud whose VMs carry the collector's payload shares. Port of
//! `discovery/cloud/vm_inventory.py`; its module docstring is the spec.
//!
//! A VM serves its last values whether or not it still reports, so each is dated by the
//! newest timestamp on its `arthur/status` line, and the lookback applies to that.

use std::{collections::BTreeSet, sync::LazyLock};

use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use deckard_classify::Matcher;
use deckard_core::{coverage::DeviceCoverage, py, scan::ScanError, time::pydantic_datetime};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Value, json};

use crate::endpoint::{
    records::{Device, SourceType, records_for},
    scope::{DeviceScope, parse_group_names},
};

pub const READ_FAILED: &str = "read-failed";
pub const NOT_REPORTED_IN_WINDOW: &str = "not-reported-in-window";
pub const STATUS_ATTRIBUTE: &str = "arthur/status";
const CLOCK_AHEAD_MARGIN_MINUTES: i64 = 15;

static STATUS_TIMESTAMP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z)").unwrap());

/// `VmInventoryReader`: dates, decodes and counts one VM at a time.
pub struct VmInventoryReader<'m> {
    matcher: &'m Matcher,
    vendor: &'static str,
    since: Option<DateTime<Utc>>,
    pub not_running: IndexMap<String, u64>,
    pub failed_runs: IndexMap<String, u64>,
}

impl<'m> VmInventoryReader<'m> {
    pub fn new(matcher: &'m Matcher, vendor: &'static str, since: Option<DateTime<Utc>>) -> Self {
        Self { matcher, vendor, since, not_running: IndexMap::new(), failed_runs: IndexMap::new() }
    }

    /// `read`: the VM's records, dated no later than now, or none with the reason
    /// counted. `state` is the provider's state for a VM that is not running.
    pub fn read(
        &mut self,
        coverage: &mut DeviceCoverage,
        device: &Device,
        state: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<Vec<Value>, ScanError> {
        let status = device.attribute(STATUS_ATTRIBUTE).map(str::to_string);
        let reported = last_reported(status.as_deref());
        let mut device = device.clone();
        if let Some(r) = reported {
            device.last_reported = Some(isoformat(r));
        }
        if before(reported, self.since) {
            coverage.count_unreadable(NOT_REPORTED_IN_WINDOW, Some(device.unreadable(NOT_REPORTED_IN_WINDOW)));
            return Ok(Vec::new());
        }
        let read = records_for(&device, self.matcher, self.vendor, SourceType::Cloud)
            .map_err(|e| ScanError::other("ValidationError", e.0))?;
        let mut dated = reported;
        if reported.is_none() && read.last_seen.is_some() {
            dated = read.last_seen;
            if before(dated, self.since) {
                coverage.count_unreadable(NOT_REPORTED_IN_WINDOW, Some(device.unreadable(NOT_REPORTED_IN_WINDOW)));
                return Ok(Vec::new());
            }
        }
        if let Some(when) = dated.filter(|w| *w > now + Duration::minutes(CLOCK_AHEAD_MARGIN_MINUTES)) {
            log::warn!(
                "{} is dated {} min ahead of this scan's clock, so its clock is at least that fast, and it counts as \
                 reporting that much longer once it stops. Fix its time sync.",
                device.device_key,
                (when - now).num_seconds().div_euclid(60)
            );
        }
        if let Some(state) = state {
            *self.not_running.entry(if state.is_empty() { "UNKNOWN".into() } else { state.to_string() }).or_default() += 1;
        }
        for cause in failed_run(status.as_deref()) {
            *self.failed_runs.entry(cause).or_default() += 1;
        }
        if let Some(why) = read.unreadable {
            coverage.count_unreadable(why, Some(device.unreadable(why)));
            return Ok(Vec::new());
        }
        coverage.devices_decoded += 1;
        let mut records = read.records;
        if read.last_seen.is_some_and(|seen| seen > now) {
            for record in &mut records {
                record["last_seen"] = json!(pydantic_datetime(now.fixed_offset()));
            }
        }
        Ok(records)
    }

    /// `log_summary`.
    pub fn log_summary(&self, coverage: &DeviceCoverage, provider: &str, noun: &str, journal: &str) {
        log::info!(
            "{provider} scan read {} {noun}(s): {} decoded, {} unreadable{}",
            coverage.devices_read,
            coverage.devices_decoded,
            coverage.devices_unreadable,
            breakdown(coverage.unreadable_by_reason.iter().map(|(k, v)| (k.as_str(), *v)))
        );
        if !self.not_running.is_empty() {
            log::info!(
                "{provider} scan: {} in-scope {noun}(s) were not running{}. Their values are from before they stopped, \
                 and their records are dated by the scan inside them, not by this read.",
                self.not_running.values().sum::<u64>(),
                breakdown(self.not_running.iter().map(|(k, v)| (k.as_str(), *v)))
            );
        }
        if !self.failed_runs.is_empty() {
            log::warn!(
                "{provider} scan: {} {noun}(s) report that their collector's latest run failed{}; their inventory is \
                 the last scan that succeeded. The journal on each {noun} says why ({journal}).",
                self.failed_runs.get("failed").copied().unwrap_or(0),
                breakdown(self.failed_runs.iter().filter(|(k, _)| *k != "failed").map(|(k, v)| (k.as_str(), *v)))
            );
        }
    }
}

/// A UTC time as Python's `datetime.isoformat` writes one with no microseconds.
fn isoformat(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}

/// `parse_selectors`: `key=value` pairs from a comma-separated field; a part without
/// `=`, or with a key the provider could not have, fails the scan.
pub fn parse_selectors(
    value: Option<&str>,
    field: &str,
    source: &str,
    selector: &str,
    key_ok: impl Fn(&str) -> bool,
    key_rule: &str,
) -> Result<Vec<String>, ScanError> {
    let mut selectors: Vec<String> = Vec::new();
    let mut bad: Vec<String> = Vec::new();
    for part in parse_group_names(value) {
        let (key, sep, pair_value) = match part.split_once('=') {
            Some((k, v)) => (k, true, v),
            None => (part.as_str(), false, ""),
        };
        let (key, pair_value) = (py::strip(key), py::strip(pair_value));
        if !sep || !key_ok(key) {
            bad.push(part.clone());
            continue;
        }
        let pair = format!("{key}={pair_value}");
        if !selectors.contains(&pair) {
            selectors.push(pair);
        }
    }
    if !bad.is_empty() {
        return Err(ScanError::Configuration(format!(
            "{source}'s '{field}' has selector(s) that are not key=value {selector}s: {}. {key_rule}",
            bad.iter().map(|b| py::repr(b)).collect::<Vec<_>>().join(", ")
        )));
    }
    Ok(selectors)
}

/// `last_reported`: the newest timestamp on the status line.
pub fn last_reported(status: Option<&str>) -> Option<DateTime<Utc>> {
    STATUS_TIMESTAMP
        .captures_iter(status.unwrap_or_default())
        .filter_map(|c| NaiveDateTime::parse_from_str(&c[1], "%Y-%m-%dT%H:%M:%SZ").ok())
        .map(|t| t.and_utc())
        .max()
}

fn before(when: Option<DateTime<Utc>>, since: Option<DateTime<Utc>>) -> bool {
    matches!((when, since), (Some(w), Some(s)) if w < s)
}

/// `failed_run`: `failed` and its named causes, when the status line says the
/// collector's latest run failed.
pub fn failed_run(status: Option<&str>) -> Vec<String> {
    let tokens: Vec<&str> = status.unwrap_or_default().split_whitespace().collect();
    if !tokens.iter().any(|t| t.starts_with("failed=")) {
        return Vec::new();
    }
    let mut out = vec!["failed".to_string()];
    out.extend(
        tokens.iter().filter(|t| **t == "osquery=absent" || t.starts_with("inventory=refused:")).map(|t| t.to_string()),
    );
    out
}

/// What `report_scope` logs about a tag or label scope.
pub struct ScopeReport<'a> {
    pub provider: &'a str,
    pub noun: &'a str,
    pub selector: &'a str,
    pub fields: &'a str,
}

/// `report_scope`: how the scope split the VMs read, and selectors nothing carried.
pub fn report_scope(
    scope: &DeviceScope,
    coverage: &DeviceCoverage,
    carried: &BTreeSet<String>,
    stopped_early: bool,
    r: &ScopeReport<'_>,
) {
    if !scope.is_restricted() {
        return;
    }
    let (provider, noun, selector, fields) = (r.provider, r.noun, r.selector, r.fields);
    log::info!(
        "{provider} scan scope kept {} of {} {noun}(s); excluded {}{}",
        coverage.devices_in_scope,
        coverage.devices_read,
        coverage.devices_excluded,
        breakdown(coverage.excluded_by_group.iter().map(|(k, v)| (k.as_str(), *v)))
    );
    if !scope.include.is_empty() {
        log::info!(
            "{provider} scan scope: {} {noun}(s) carry none of the included {selector}s; in scope{}",
            coverage.devices_outside_included_groups,
            breakdown(coverage.included_by_group.iter().map(|(k, v)| (k.as_str(), *v)))
        );
    }
    let unmatched: Vec<&String> =
        scope.include.values().chain(scope.exclude.values()).filter(|p| !carried.contains(*p)).collect();
    if !unmatched.is_empty() && !stopped_early {
        log::warn!(
            "{provider} scan: no {noun} read carries {selector} selector(s) {}, so they matched nothing. If that is \
             not intended, check the source's {fields}; {selector}s are matched exactly.",
            unmatched.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
        );
    }
    if coverage.devices_read > 0 && coverage.devices_in_scope == 0 {
        log::warn!(
            "{provider} scan left all {} {noun}(s) it read out of scope ({}). If that is not intended, check the \
             source's {fields}.",
            coverage.devices_read,
            scope.describe()
        );
    }
}

/// `breakdown`: ` (a: 1, b: 2)`, or nothing.
pub fn breakdown<'a>(counts: impl IntoIterator<Item = (&'a str, u64)>) -> String {
    let parts: Vec<String> = counts.into_iter().map(|(k, v)| format!("{k}: {v}")).collect();
    if parts.is_empty() { String::new() } else { format!(" ({})", parts.join(", ")) }
}

/// `_named`: ` (a, b, c, ...)` naming the first ten, or nothing.
pub fn named(items: &[String]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let shown = items.iter().take(10).cloned().collect::<Vec<_>>().join(", ");
    format!(" ({shown}{})", if items.len() > 10 { ", ..." } else { "" })
}

/// A `DeniedScope` as the outcome carries it.
pub fn denied(scope: &str, reason: &str) -> Value {
    json!({"scope": scope, "reason": reason})
}

pub const DENIED_PERMISSION: &str = "permission_denied";
pub const DENIED_UNREACHABLE: &str = "unreachable";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_lines() {
        let s = "ok 2026-11-30T10:00:00Z runner=ok last=2026-12-01T09:00:00Z failed=1 osquery=absent";
        assert_eq!(isoformat(last_reported(Some(s)).unwrap()), "2026-12-01T09:00:00+00:00");
        assert_eq!(failed_run(Some(s)), vec!["failed", "osquery=absent"]);
        assert!(last_reported(Some("x2026-11-30T10:00:00Z")).is_none());
        let e = parse_selectors(Some("env=prod, team, =x"), "include_tags", "EC2 source", "tag", |k| !k.is_empty(), "R.")
            .unwrap_err();
        assert_eq!(
            e.message(),
            "EC2 source's 'include_tags' has selector(s) that are not key=value tags: 'team', '=x'. R."
        );
    }
}
