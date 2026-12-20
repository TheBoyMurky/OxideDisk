//! Observations and conditions exchanged by the monitoring service and persistence adapter.
use crate::{AttributeMeaning, Device, Snapshot};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Metrics {
    pub temperature_celsius: Option<i64>,
    pub pending_sectors: Option<u64>,
    pub reallocated_sectors: Option<u64>,
    pub uncorrectable_sectors: Option<u64>,
    pub power_on_hours: Option<u64>,
    pub endurance_used: Option<u64>,
    pub nvme_warning: Option<u64>,
    pub nvme_media_errors: Option<u64>,
    pub latest_test_failed: Option<bool>,
}

impl From<&Snapshot> for Metrics {
    fn from(snapshot: &Snapshot) -> Self {
        let find = |meaning| {
            snapshot
                .attributes
                .iter()
                .find(|attribute| attribute.meaning == Some(meaning))
                .and_then(|attribute| attribute.raw_value)
        };
        Self {
            temperature_celsius: snapshot.temperature_celsius,
            pending_sectors: find(AttributeMeaning::Pending),
            reallocated_sectors: find(AttributeMeaning::Reallocated),
            uncorrectable_sectors: find(AttributeMeaning::Uncorrectable),
            power_on_hours: snapshot.power_on_hours,
            endurance_used: snapshot.percentage_used,
            nvme_warning: snapshot.critical_warning,
            nvme_media_errors: snapshot.media_errors,
            latest_test_failed: snapshot
                .self_tests
                .iter()
                .find_map(|test| match test.outcome {
                    crate::TestOutcome::Passed => Some(false),
                    outcome if outcome.failed() => Some(true),
                    _ => None,
                }),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Warning,
    Critical,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Critical => "critical",
        }
    }
}

pub struct Condition {
    pub rule: &'static str,
    /// Unknown measurements leave an existing condition unchanged.
    pub active: Option<bool>,
    pub severity: Severity,
}

#[derive(Debug, Clone, Serialize)]
pub struct AlertEvent {
    pub time: i64,
    pub device_row: i64,
    pub rule: String,
    pub severity: String,
    pub state: &'static str,
}

/// Stable only within a boot when discovery could not identify the physical disk.
pub fn inventory_key(device: &Device, boot: &str) -> Option<String> {
    if device.persistent_id {
        Some(device.id.clone())
    } else {
        Some(format!(
            "attachment:{boot}:{}:{}",
            device.major_minor, device.disk_sequence?
        ))
    }
}
