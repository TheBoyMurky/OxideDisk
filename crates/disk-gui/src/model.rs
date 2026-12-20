use disk_core::{Attribute, AttributeMeaning, Health, Report, Snapshot};
use std::collections::{HashMap, VecDeque};

const HISTORY_POINTS: usize = 120;
const HISTORY_DEVICES: usize = 32;

#[derive(Clone, Copy)]
pub enum Metric {
    Temperature,
    Pending,
    Reallocated,
    Uncorrectable,
    PowerHours,
    Endurance,
}

impl Metric {
    pub const ALL: [Self; 6] = [
        Self::Temperature,
        Self::Pending,
        Self::Reallocated,
        Self::Uncorrectable,
        Self::PowerHours,
        Self::Endurance,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Temperature => "Temperature",
            Self::Pending => "Pending sectors",
            Self::Reallocated => "Reallocated sectors",
            Self::Uncorrectable => "Uncorrectable sectors",
            Self::PowerHours => "Power-on hours",
            Self::Endurance => "Endurance used",
        }
    }

    pub fn recorded(self, metrics: &disk_core::monitoring::Metrics) -> Option<f64> {
        match self {
            Self::Temperature => metrics.temperature_celsius.map(|value| value as f64),
            Self::Pending => metrics.pending_sectors.map(|value| value as f64),
            Self::Reallocated => metrics.reallocated_sectors.map(|value| value as f64),
            Self::Uncorrectable => metrics.uncorrectable_sectors.map(|value| value as f64),
            Self::PowerHours => metrics.power_on_hours.map(|value| value as f64),
            Self::Endurance => metrics.endurance_used.map(|value| value as f64),
        }
    }

    fn value(self, snapshot: &Snapshot) -> Option<f64> {
        let attr = |meaning| {
            snapshot
                .attributes
                .iter()
                .find(|entry| entry.meaning == Some(meaning))
                .and_then(|entry| entry.raw_value)
                .map(|value| value as f64)
        };
        match self {
            Self::Temperature => snapshot.temperature_celsius.map(|value| value as f64),
            Self::Pending => attr(AttributeMeaning::Pending),
            Self::Reallocated => attr(AttributeMeaning::Reallocated),
            Self::Uncorrectable => attr(AttributeMeaning::Uncorrectable),
            Self::PowerHours => snapshot.power_on_hours.map(|value| value as f64),
            Self::Endurance => snapshot.percentage_used.map(|value| value as f64),
        }
    }
}

pub struct Sample {
    pub unix_seconds: u64,
    values: [Option<f64>; 6],
    attributes: HashMap<u8, u64>,
}

impl Sample {
    pub fn value(&self, metric: Metric) -> Option<f64> {
        self.values[metric as usize]
    }
}

#[derive(Default)]
pub struct History {
    devices: HashMap<String, VecDeque<Sample>>,
    order: VecDeque<String>,
}

impl History {
    pub fn record(&mut self, report: &Report, unix_seconds: u64) {
        if !matches!(
            report.diagnostics.collection,
            disk_core::Collection::Complete | disk_core::Collection::Partial
        ) {
            return;
        }
        let identity = history_key(report);
        self.order.retain(|id| id != &identity);
        self.order.push_back(identity.clone());
        if self.order.len() > HISTORY_DEVICES
            && let Some(oldest) = self.order.pop_front()
        {
            self.devices.remove(&oldest);
        }
        let history = self.devices.entry(identity).or_default();
        history.push_back(Sample {
            unix_seconds,
            values: Metric::ALL.map(|metric| metric.value(&report.diagnostics)),
            attributes: report
                .diagnostics
                .attributes
                .iter()
                .filter_map(|attr| Some((attr.id, attr.raw_value?)))
                .collect(),
        });
        if history.len() > HISTORY_POINTS {
            history.pop_front();
        }
    }

    pub fn samples(&self, report: &Report) -> impl DoubleEndedIterator<Item = &Sample> {
        self.devices.get(&history_key(report)).into_iter().flatten()
    }

    pub fn previous_attributes(&self, report: &Report) -> HashMap<u8, u64> {
        let skip_current = usize::from(matches!(
            report.diagnostics.collection,
            disk_core::Collection::Complete | disk_core::Collection::Partial
        ));
        self.samples(report)
            .rev()
            .nth(skip_current)
            .map(|sample| sample.attributes.clone())
            .unwrap_or_default()
    }
}

fn history_key(report: &Report) -> String {
    if report.device.persistent_id {
        return report.device.id.clone();
    }
    format!(
        "{}:{:?}:{}",
        report.device.id, report.device.disk_sequence, report.device.major_minor
    )
}

pub fn severity(report: &Report, id: u8) -> Option<Health> {
    report
        .assessment
        .findings
        .iter()
        .find(|finding| finding.attribute_id == Some(id))
        .map(|finding| finding.severity)
}

pub fn matches_attribute(attribute: &Attribute, query: &str) -> bool {
    query.trim().is_empty()
        || attribute.name.to_lowercase().contains(query.trim())
        || query.trim().parse::<u8>() == Ok(attribute.id)
}
