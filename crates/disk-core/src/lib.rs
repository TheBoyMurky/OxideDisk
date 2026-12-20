pub mod monitoring;

use serde::Serialize;
use serde_json::Value;
use std::{fmt, path::PathBuf};

#[derive(Debug)]
pub enum Error {
    MissingTool(&'static str),
    InvalidDevice(String),
    DeviceChanged,
    Process(String),
    InvalidData(String),
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTool(tool) => {
                write!(f, "{tool} is unavailable at the supported system paths")
            }
            Self::InvalidDevice(id) => write!(f, "unknown or ambiguous device selector {id:?}"),
            Self::DeviceChanged => f.write_str("device changed or disappeared during inspection"),
            Self::Process(message) => write!(f, "diagnostic process: {message}"),
            Self::InvalidData(message) => write!(f, "invalid diagnostic data: {message}"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::InvalidData(error.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Physical,
    Virtual,
    UnknownDisk,
    Partition,
    Loop,
    Raid,
    LogicalVolume,
    Other,
}

#[derive(Debug, Clone, Serialize)]
pub struct Device {
    pub id: String,
    pub persistent_id: bool,
    pub path: PathBuf,
    pub kernel_name: String,
    pub major_minor: String,
    pub disk_sequence: Option<u64>,
    pub kind: DeviceKind,
    pub parent: Option<String>,
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub firmware: Option<String>,
    pub wwn: Option<String>,
    pub capacity_bytes: Option<u64>,
    pub transport: Option<String>,
    pub logical_sector_bytes: Option<u32>,
    pub physical_sector_bytes: Option<u32>,
    pub rotational: Option<bool>,
    pub partition_table: Option<String>,
    pub filesystem: Option<String>,
    pub filesystem_used_bytes: Option<u64>,
    pub filesystem_size_bytes: Option<u64>,
    pub mount_points: Vec<String>,
    pub read_only: Option<bool>,
    pub smart: Support,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    Supported,
    Partial,
    Unsupported,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Collection {
    Complete,
    Partial,
    Unavailable,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Ata,
    Nvme,
    Scsi,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributeMeaning {
    Reallocated,
    SpinRetry,
    LoadCycles,
    CommandTimeout,
    Pending,
    Uncorrectable,
    Crc,
    VendorEncoded,
}

#[derive(Debug, Serialize)]
pub struct Attribute {
    pub id: u8,
    pub name: String,
    pub normalized: Option<u8>,
    pub worst: Option<u8>,
    pub threshold: Option<u8>,
    pub raw_value: Option<u64>,
    pub raw_display: Option<String>,
    pub meaning: Option<AttributeMeaning>,
    pub interpretation: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TestOutcome {
    Passed,
    ReadFailure,
    ElectricalFailure,
    MechanicalFailure,
    OtherFailure,
    Aborted,
    Interrupted,
    InProgress,
    Unknown,
}

impl TestOutcome {
    pub fn failed(self) -> bool {
        matches!(
            self,
            Self::ReadFailure
                | Self::ElectricalFailure
                | Self::MechanicalFailure
                | Self::OtherFailure
        )
    }
}

#[derive(Debug, Serialize)]
pub struct SelfTest {
    pub outcome: TestOutcome,
    pub first_error_lba: Option<u64>,
    pub power_on_hours: Option<u64>,
}

#[derive(Debug, Default, Serialize)]
pub struct Logs {
    pub ata_summary: Option<Value>,
    pub ata_extended: Option<Value>,
    pub scsi_counters: Option<Value>,
    pub nvme_error_log: Option<Value>,
    pub error_count: Option<u64>,
}

#[derive(Debug, Default, Serialize)]
pub struct TestCapabilities {
    pub short: Option<bool>,
    pub extended: Option<bool>,
    pub conveyance: Option<bool>,
    pub selective: Option<bool>,
    pub offline: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct Snapshot {
    pub collection: Collection,
    pub support: Support,
    pub protocol: Protocol,
    pub smartctl_device_type: Option<String>,
    pub exit_mask: Option<u8>,
    pub messages: Vec<String>,
    pub overall_passed: Option<bool>,
    pub temperature_celsius: Option<i64>,
    pub power_on_hours: Option<u64>,
    pub power_cycles: Option<u64>,
    pub rotation_rpm: Option<u64>,
    pub negotiated_speed_bits_per_second: Option<u64>,
    pub available_spare_percent: Option<u64>,
    pub percentage_used: Option<u64>,
    pub critical_warning: Option<u64>,
    pub media_errors: Option<u64>,
    pub bytes_read: Option<u128>,
    pub bytes_written: Option<u128>,
    pub attributes: Vec<Attribute>,
    pub self_tests: Vec<SelfTest>,
    pub test_capabilities: TestCapabilities,
    pub test_execution: TestExecution,
    pub test_completed_percent: Option<u8>,
    pub temperature_history: Option<Value>,
    pub model_family: Option<String>,
    pub logs: Logs,
    pub raw_json: Option<String>,
}

impl Snapshot {
    pub fn empty(collection: Collection, support: Support) -> Self {
        Self {
            collection,
            support,
            protocol: Protocol::Unknown,
            smartctl_device_type: None,
            exit_mask: None,
            messages: vec![],
            overall_passed: None,
            temperature_celsius: None,
            power_on_hours: None,
            power_cycles: None,
            rotation_rpm: None,
            negotiated_speed_bits_per_second: None,
            available_spare_percent: None,
            percentage_used: None,
            critical_warning: None,
            media_errors: None,
            bytes_read: None,
            bytes_written: None,
            attributes: vec![],
            self_tests: vec![],
            test_capabilities: TestCapabilities::default(),
            test_execution: TestExecution::default(),
            test_completed_percent: None,
            temperature_history: None,
            model_family: None,
            logs: Logs::default(),
            raw_json: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    Healthy,
    Warning,
    Degraded,
    Critical,
    Failed,
    Unknown,
    Unsupported,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Backup,
    Replace,
    InspectCable,
    Monitor,
    InspectCooling,
    AdditionalDiagnostics,
    ProfessionalRecovery,
}

#[derive(Debug, Serialize)]
pub struct Finding {
    pub rule: &'static str,
    pub severity: Health,
    pub description: &'static str,
    pub value: Option<u64>,
    pub attribute_id: Option<u8>,
}

#[derive(Debug, Serialize)]
pub struct Assessment {
    pub health: Health,
    pub severity: Option<Health>,
    pub confidence: Confidence,
    pub classification_rule: &'static str,
    pub findings: Vec<Finding>,
    pub recommendations: Vec<Action>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub schema_version: u8,
    pub device: Device,
    pub diagnostics: Snapshot,
    pub assessment: Assessment,
}

pub fn resolve_device(discovery: &impl Discovery, selector: &str) -> Result<Device, Error> {
    let mut devices = discovery
        .discover()?
        .into_iter()
        .filter(|device| device.id == selector || device.path.as_os_str() == selector);
    devices
        .next()
        .filter(|_| devices.next().is_none())
        .ok_or_else(|| Error::InvalidDevice(selector.into()))
}

pub trait Discovery {
    fn discover(&self) -> Result<Vec<Device>, Error>;
}

pub trait Diagnostics {
    fn collect(&self, device: &Device) -> Result<Snapshot, Error>;
}

pub trait Assess {
    fn assess(&self, snapshot: &Snapshot) -> Assessment;
}

impl<A: Assess + ?Sized> Assess for &A {
    fn assess(&self, snapshot: &Snapshot) -> Assessment {
        (**self).assess(snapshot)
    }
}

pub struct Inspection<D, P, A> {
    pub discovery: D,
    pub diagnostics: P,
    pub assessor: A,
}

impl<D: Discovery, P: Diagnostics, A: Assess> Inspection<D, P, A> {
    pub fn inspect(&self, selector: &str) -> Result<Report, Error> {
        let mut device = resolve_device(&self.discovery, selector)?;
        let diagnostics = self.diagnostics.collect(&device)?;
        device.smart = diagnostics.support;
        let assessment = self.assessor.assess(&diagnostics);
        Ok(Report {
            schema_version: 1,
            device,
            diagnostics,
            assessment,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TestRequest {
    Short,
    Extended,
    Conveyance,
    Selective { first_lba: u64, last_lba: u64 },
    Offline,
    Cancel,
}

#[derive(Debug, Default, Serialize)]
pub struct TestExecution {
    pub running: Option<bool>,
    pub offline_running: Option<bool>,
    pub offline_outcome: Option<TestOutcome>,
    pub offline_abort_supported: Option<bool>,
    pub short_minutes: Option<u64>,
    pub extended_minutes: Option<u64>,
    pub conveyance_minutes: Option<u64>,
    pub offline_seconds: Option<u64>,
}
