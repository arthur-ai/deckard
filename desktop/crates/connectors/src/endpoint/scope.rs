//! Which devices a source covers, by group. Port of `discovery/endpoint/scope.py`.
//!
//! A scope is two maps of group id to the name the source gave it. An MDM's groups are
//! resolved from names to ids against its own registry; a VM's tags or labels are
//! `key=value` pairs that stand as their own ids. Exclude wins over include.

use deckard_core::{coverage::DeviceCoverage, py, scan::ScanError};
use indexmap::IndexMap;

use super::records::Device;

/// `DeviceGroup`: one of the MDM's own groups.
#[derive(Debug, Clone)]
pub struct DeviceGroup {
    pub id: String,
    pub name: String,
}

/// `parse_group_names`: a comma-separated field, each name stripped, blanks dropped,
/// duplicates dropped keeping the first.
pub fn parse_group_names(value: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in value.unwrap_or_default().split(',') {
        let name = py::strip(part);
        if !name.is_empty() && !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    }
    out
}

/// `DeviceScope`.
#[derive(Debug, Clone, Default)]
pub struct DeviceScope {
    pub include: IndexMap<String, String>,
    pub exclude: IndexMap<String, String>,
}

impl DeviceScope {
    pub fn everything() -> Self {
        Self::default()
    }

    /// Selectors that are their own ids: a VM's `key=value` tags or labels.
    pub fn of_pairs(include: &[String], exclude: &[String]) -> Self {
        Self {
            include: include.iter().map(|p| (p.clone(), p.clone())).collect(),
            exclude: exclude.iter().map(|p| (p.clone(), p.clone())).collect(),
        }
    }

    /// `resolve`: the source's group names, as the MDM's group ids. A name that is
    /// missing or matches several groups fails the scan (`DeviceGroupError`).
    pub fn resolve(include_names: &[String], exclude_names: &[String], groups: &[DeviceGroup]) -> Result<Self, ScanError> {
        let mut ids_by_name: IndexMap<&str, Vec<&str>> = IndexMap::new();
        for group in groups {
            ids_by_name.entry(group.name.as_str()).or_default().push(group.id.as_str());
        }
        let mut names: Vec<&String> = Vec::new();
        for name in include_names.iter().chain(exclude_names) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let mut faults = Vec::new();
        for name in names {
            match ids_by_name.get(name.as_str()).map_or(0, Vec::len) {
                0 => faults.push(format!("{} not found", py::repr(name))),
                1 => {}
                n => faults.push(format!("{} matches {n} groups", py::repr(name))),
            }
        }
        if !faults.is_empty() {
            return Err(ScanError::Configuration(format!(
                "Device group scope cannot be applied: {}. Names are matched exactly against the MDM's computer \
                 groups, so a group renamed in the MDM has to be renamed in the source too.",
                faults.join("; ")
            )));
        }
        let by_id = |names: &[String]| -> IndexMap<String, String> {
            names.iter().map(|n| (ids_by_name[n.as_str()][0].to_string(), n.clone())).collect()
        };
        Ok(Self { include: by_id(include_names), exclude: by_id(exclude_names) })
    }

    pub fn is_restricted(&self) -> bool {
        !self.include.is_empty() || !self.exclude.is_empty()
    }

    /// `new_coverage`: every named group counted from zero.
    pub fn new_coverage(&self) -> DeviceCoverage {
        DeviceCoverage {
            excluded_by_group: self.exclude.values().map(|n| (n.clone(), 0)).collect(),
            included_by_group: self.include.values().map(|n| (n.clone(), 0)).collect(),
            ..Default::default()
        }
    }

    /// `admit`: whether the device is in scope, counting it either way.
    pub fn admit(&self, device: &Device, coverage: &mut DeviceCoverage) -> bool {
        coverage.devices_read += 1;
        let excluded_by: Vec<&String> =
            self.exclude.iter().filter(|(id, _)| device.group_ids.contains(*id)).map(|(_, n)| n).collect();
        if !excluded_by.is_empty() {
            coverage.devices_excluded += 1;
            for name in excluded_by {
                *coverage.excluded_by_group.entry(name.clone()).or_default() += 1;
            }
            return false;
        }
        if !self.include.is_empty() {
            let included_by: Vec<&String> =
                self.include.iter().filter(|(id, _)| device.group_ids.contains(*id)).map(|(_, n)| n).collect();
            if included_by.is_empty() {
                coverage.devices_outside_included_groups += 1;
                return false;
            }
            for name in included_by {
                *coverage.included_by_group.entry(name.clone()).or_default() += 1;
            }
        }
        coverage.devices_in_scope += 1;
        true
    }

    /// `describe`, for the log.
    pub fn describe(&self) -> String {
        if !self.is_restricted() {
            return "all devices".into();
        }
        let mut parts = Vec::new();
        if !self.include.is_empty() {
            parts.push(format!("include {}", self.include.values().cloned().collect::<Vec<_>>().join(", ")));
        }
        if !self.exclude.is_empty() {
            parts.push(format!("exclude {}", self.exclude.values().cloned().collect::<Vec<_>>().join(", ")));
        }
        parts.join("; ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_resolution() {
        assert_eq!(parse_group_names(Some(" a, b ,, a,c ")), vec!["a", "b", "c"]);
        let groups = vec![
            DeviceGroup { id: "1".into(), name: "Eng".into() },
            DeviceGroup { id: "2".into(), name: "Dup".into() },
            DeviceGroup { id: "3".into(), name: "Dup".into() },
        ];
        let e = DeviceScope::resolve(&["Eng".into(), "Gone".into()], &["Dup".into()], &groups).unwrap_err();
        assert!(e.message().starts_with("Device group scope cannot be applied: 'Gone' not found; 'Dup' matches 2 groups."));
        let scope = DeviceScope::resolve(&["Eng".into()], &[], &groups).unwrap();
        assert_eq!(scope.describe(), "include Eng");
        let mut coverage = scope.new_coverage();
        let mut device = Device { device_key: "d".into(), ..Default::default() };
        assert!(!scope.admit(&device, &mut coverage));
        device.group_ids.insert("1".into());
        assert!(scope.admit(&device, &mut coverage));
        assert_eq!((coverage.devices_read, coverage.devices_in_scope, coverage.devices_outside_included_groups), (2, 1, 1));
    }
}
