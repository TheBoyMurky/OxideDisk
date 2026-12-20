pub mod config;
pub mod runtime;
mod scheduling;

use config::Config;
use disk_core::{
    Assess, Collection, Device, DeviceKind, Diagnostics, Discovery, Health, Snapshot,
    monitoring::{AlertEvent, Condition, Metrics, Severity, inventory_key},
};
use disk_health::Policy;
use disk_smart::Smartctl;
use disk_storage::{Sample, Store};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    error,
    time::{SystemTime, UNIX_EPOCH},
};

pub type Error = Box<dyn error::Error>;

/// Probe ports allow a normal or power-deferred observation without a physical disk.
pub trait Probe {
    fn poll(&self, device: &Device) -> Result<Option<Snapshot>, disk_core::Error>;
}

pub struct LinuxProbe {
    pub wake_disks: bool,
}

impl Probe for LinuxProbe {
    fn poll(&self, device: &Device) -> Result<Option<Snapshot>, disk_core::Error> {
        if self.wake_disks {
            Smartctl.collect(device).map(Some)
        } else {
            disk_smart::collect_without_waking(device)
        }
    }
}

pub trait Journal {
    fn reconcile(
        &mut self,
        disks: &[(&str, &Device)],
        now: i64,
        cooldown: i64,
    ) -> Result<(Vec<i64>, Vec<AlertEvent>), Error>;
    fn record(
        &mut self,
        row: i64,
        now: i64,
        input: Observation<'_>,
        config: &Config,
    ) -> Result<Vec<AlertEvent>, Error>;
    fn status(&mut self, now: i64, counts: Counts) -> Result<(), Error>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub devices: u32,
    pub failures: u32,
    pub skipped: u32,
}

pub struct Observation<'a> {
    pub sample: Sample<'a>,
    pub overall_failed: Option<bool>,
}

pub fn timestamp() -> Result<i64, Error> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_secs()
        .try_into()?)
}

pub fn policy(config: &Config) -> Policy {
    Policy {
        temperature_warning_celsius: config.temperature_warning_celsius,
        endurance_warning_percent: config.endurance_warning_percent,
        ..Policy::default()
    }
}

pub struct Collector<'a, D, P> {
    pub discovery: D,
    pub probe: P,
    pub config: &'a Config,
    pub boot: &'a str,
}

impl<D: Discovery, P: Probe> Collector<'_, D, P> {
    pub fn collect<J: Journal>(
        &self,
        store: &mut J,
        now: i64,
        stopped: impl Fn() -> bool,
        mut alert: impl FnMut(AlertEvent),
        mut after_probe: impl FnMut(&mut J, &str, &Device, Option<&Snapshot>),
    ) -> Result<Counts, Error> {
        let devices = self.discovery.discover()?;
        let mut disk_keys: HashMap<String, usize> = HashMap::new();
        let candidates: Vec<_> = devices
            .iter()
            .filter(|device| matches!(device.kind, DeviceKind::Physical | DeviceKind::UnknownDisk))
            .filter_map(|device| {
                let key = inventory_key(device, self.boot)?;
                *disk_keys.entry(key.clone()).or_default() += 1;
                Some((key, device))
            })
            .collect();
        let disks: Vec<_> = candidates
            .iter()
            .filter(|(key, _)| disk_keys.get(key) == Some(&1))
            .map(|(key, device)| (key.as_str(), *device))
            .collect();
        let (rows, events) = store.reconcile(&disks, now, self.config.alert_cooldown_seconds)?;
        for event in events {
            alert(event);
        }
        let mut counts = Counts::default();
        let assessor = policy(self.config);
        for ((key, device), row) in disks.iter().zip(rows) {
            if stopped() {
                return Ok(counts);
            }
            let started = std::time::Instant::now();
            let result = self.probe.poll(device);
            counts.devices += 1;
            let mut observed = None;
            let input;
            let metrics;
            let report;
            match result {
                Ok(Some(mut snapshot)) => {
                    let collection = collection(snapshot.collection);
                    let assessment = assessor.assess(&snapshot);
                    let has_data = matches!(
                        snapshot.collection,
                        Collection::Complete | Collection::Partial
                    );
                    if snapshot.collection == Collection::Unavailable {
                        counts.failures += 1;
                    }
                    if !self.config.preserve_raw {
                        snapshot.raw_json = None;
                    }
                    metrics = has_data.then(|| Metrics::from(&snapshot));
                    report = json!({"schema_version":1,"device":device,"diagnostics":snapshot,"assessment":assessment});
                    input = Observation {
                        sample: Sample {
                            collection,
                            health: health(assessment.health),
                            metrics: metrics.as_ref(),
                            report: Some(&report),
                        },
                        overall_failed: if has_data {
                            if snapshot.protocol == disk_core::Protocol::Nvme {
                                None
                            } else if snapshot.exit_mask.is_some_and(|bits| bits & 8 != 0) {
                                Some(true)
                            } else {
                                snapshot.overall_passed.map(|value| !value)
                            }
                        } else {
                            None
                        },
                    };
                    observed = Some(snapshot);
                }
                Ok(None) => {
                    counts.skipped += 1;
                    input = empty("deferred");
                }
                Err(ref error) => {
                    counts.failures += 1;
                    tracing::warn!(
                        device_row = row,
                        kind = error_class(error),
                        "collection failed"
                    );
                    input = empty("unavailable");
                }
            }
            for event in store.record(row, now, input, self.config)? {
                alert(event);
            }
            if !stopped() {
                after_probe(store, key, device, observed.as_ref());
            }
            tracing::debug!(
                device_row = row,
                duration_ms = started.elapsed().as_millis() as u64,
                "collection finished"
            );
        }
        store.status(now, counts)?;
        Ok(counts)
    }
}

fn empty(collection: &'static str) -> Observation<'static> {
    Observation {
        sample: Sample {
            collection,
            health: "unknown",
            metrics: None,
            report: None,
        },
        overall_failed: None,
    }
}

fn error_class(error: &disk_core::Error) -> &'static str {
    match error {
        disk_core::Error::DeviceChanged => "device_changed",
        disk_core::Error::MissingTool(_) => "missing_tool",
        disk_core::Error::Io(_) => "io",
        disk_core::Error::InvalidData(_) => "invalid_data",
        _ => "process",
    }
}

fn health(health: Health) -> &'static str {
    match health {
        Health::Healthy => "healthy",
        Health::Warning => "warning",
        Health::Degraded => "degraded",
        Health::Critical => "critical",
        Health::Failed => "failed",
        Health::Unknown => "unknown",
        Health::Unsupported => "unsupported",
    }
}

fn collection(collection: Collection) -> &'static str {
    match collection {
        Collection::Complete => "complete",
        Collection::Partial => "partial",
        Collection::Unavailable => "unavailable",
        Collection::Unsupported => "unsupported",
    }
}

fn conditions(
    input: &Observation<'_>,
    previous: Option<&Metrics>,
    config: &Config,
) -> Vec<Condition> {
    let collection_failed = match input.sample.collection {
        "unavailable" => Some(true),
        "complete" | "partial" | "unsupported" => Some(false),
        _ => None,
    };
    let mut conditions = vec![Condition {
        rule: "collection_failure",
        active: collection_failed,
        severity: Severity::Warning,
    }];
    let Some(current) = input.sample.metrics else {
        return conditions;
    };
    let increasing = |current: Option<u64>, before: Option<u64>| {
        current
            .zip(before)
            .map(|(current, before)| current > before)
    };
    let absent = Metrics::default();
    let previous = previous.unwrap_or(&absent);
    for (rule, active, severity) in [
        (
            "pending_sectors",
            current.pending_sectors.map(|count| count > 0),
            Severity::Critical,
        ),
        (
            "reallocated_growth",
            increasing(current.reallocated_sectors, previous.reallocated_sectors),
            Severity::Warning,
        ),
        (
            "uncorrectable_growth",
            increasing(
                current.uncorrectable_sectors,
                previous.uncorrectable_sectors,
            ),
            Severity::Critical,
        ),
        (
            "nvme_media_error_growth",
            increasing(current.nvme_media_errors, previous.nvme_media_errors),
            Severity::Critical,
        ),
        (
            "self_test_failure",
            current.latest_test_failed,
            Severity::Critical,
        ),
        (
            "overall_smart_failure",
            input.overall_failed,
            Severity::Critical,
        ),
        (
            "nvme_critical_warning",
            current.nvme_warning.map(|warning| warning != 0),
            Severity::Critical,
        ),
        (
            "temperature",
            current
                .temperature_celsius
                .map(|temp| temp >= config.temperature_warning_celsius),
            Severity::Warning,
        ),
        (
            "endurance",
            current
                .endurance_used
                .map(|used| used >= config.endurance_warning_percent),
            Severity::Warning,
        ),
    ] {
        conditions.push(Condition {
            rule,
            active,
            severity,
        });
    }
    conditions
}

impl Journal for Store {
    fn reconcile(
        &mut self,
        disks: &[(&str, &Device)],
        now: i64,
        cooldown: i64,
    ) -> Result<(Vec<i64>, Vec<AlertEvent>), Error> {
        let cycle = self.cycle()?;
        let before = cycle.present()?;
        let mut rows = Vec::with_capacity(disks.len());
        let mut events = Vec::new();
        for (key, device) in disks {
            let row = cycle.inventory(key, device, now)?;
            rows.push(row);
            if let Some(event) = cycle.condition(row, now, &presence(false), cooldown)? {
                events.push(event);
            }
        }
        let current: HashSet<i64> = rows.iter().copied().collect();
        for row in before {
            if !current.contains(&row) {
                cycle.disconnected(row)?;
                if let Some(event) = cycle.condition(row, now, &presence(true), cooldown)? {
                    events.push(event);
                }
            }
        }
        cycle.commit()?;
        Ok((rows, events))
    }

    fn record(
        &mut self,
        row: i64,
        now: i64,
        input: Observation<'_>,
        config: &Config,
    ) -> Result<Vec<AlertEvent>, Error> {
        let cycle = self.cycle()?;
        let previous = cycle.previous(row)?;
        let conditions = conditions(&input, previous.as_ref(), config);
        cycle.sample(row, now, input.sample)?;
        let mut events = Vec::new();
        for condition in conditions {
            if let Some(event) =
                cycle.condition(row, now, &condition, config.alert_cooldown_seconds)?
            {
                events.push(event);
            }
        }
        cycle.commit()?;
        Ok(events)
    }

    fn status(&mut self, now: i64, counts: Counts) -> Result<(), Error> {
        let cycle = self.cycle()?;
        cycle.status(now, counts.devices, counts.failures, counts.skipped)?;
        Ok(cycle.commit()?)
    }
}

fn presence(disconnected: bool) -> Condition {
    Condition {
        rule: "device_disconnected",
        active: Some(disconnected),
        severity: Severity::Warning,
    }
}

/// Encode a monitored self-test baseline without persisting unrelated diagnostics.
pub(crate) fn fingerprint(snapshot: &Snapshot) -> Value {
    let observation = disk_diagnostics::self_test::observe(snapshot, disk_core::TestRequest::Short);
    json!({
        "count": observation.history_count, "outcome": observation.outcome,
        "lba": observation.first_error_lba, "hours": observation.lifetime_hours,
    })
}
