//! `DeviceCoverage` and `UnreadableDevice` from `job_executors/discovery_scan.py`: which
//! devices an endpoint scan read, and which it could not, listed by identity.

use std::collections::BTreeMap;

use serde_json::{Value, json};

/// `MAX_UNREADABLE_DEVICES`.
pub const MAX_UNREADABLE_DEVICES: usize = 1000;

/// One device the scan could not read: identifiers only, never a payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableDevice {
    pub device_key: String,
    pub name: Option<String>,
    pub location: Option<String>,
    pub reason: String,
    pub last_reported: Option<String>,
}

/// `DeviceCoverage`, serialized as `dataclasses.asdict` writes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceCoverage {
    pub devices_read: u64,
    pub devices_in_scope: u64,
    pub devices_decoded: u64,
    pub devices_unreadable: u64,
    pub unreadable_by_reason: BTreeMap<String, u64>,
    pub unreadable_devices: Vec<UnreadableDevice>,
    pub unreadable_devices_truncated: u64,
    pub devices_excluded: u64,
    pub excluded_by_group: BTreeMap<String, u64>,
    pub devices_outside_included_groups: u64,
    pub included_by_group: BTreeMap<String, u64>,
}

impl DeviceCoverage {
    /// `count_unreadable`: count one unreadable device, and list it when the caller can
    /// name it, under the reason it was counted by.
    pub fn count_unreadable(&mut self, reason: &str, device: Option<UnreadableDevice>) {
        self.devices_unreadable += 1;
        *self.unreadable_by_reason.entry(reason.to_string()).or_default() += 1;
        let Some(device) = device else { return };
        if self.unreadable_devices.len() >= MAX_UNREADABLE_DEVICES {
            self.unreadable_devices_truncated += 1;
            return;
        }
        self.unreadable_devices.push(UnreadableDevice { reason: reason.to_string(), ..device });
    }

    pub fn to_json(&self) -> Value {
        json!({
            "devices_read": self.devices_read,
            "devices_in_scope": self.devices_in_scope,
            "devices_decoded": self.devices_decoded,
            "devices_unreadable": self.devices_unreadable,
            "unreadable_by_reason": self.unreadable_by_reason,
            "unreadable_devices": self.unreadable_devices.iter().map(|d| json!({
                "device_key": d.device_key,
                "name": d.name,
                "location": d.location,
                "reason": d.reason,
                "last_reported": d.last_reported,
            })).collect::<Vec<_>>(),
            "unreadable_devices_truncated": self.unreadable_devices_truncated,
            "devices_excluded": self.devices_excluded,
            "excluded_by_group": self.excluded_by_group,
            "devices_outside_included_groups": self.devices_outside_included_groups,
            "included_by_group": self.included_by_group,
        })
    }
}
