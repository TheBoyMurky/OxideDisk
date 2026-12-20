use disk_core::{
    Assess, Device, DeviceKind, Diagnostics, Discovery, Error, Health, Inspection, Report,
    TestRequest,
};
use disk_diagnostics::{
    scan::{self, LinuxReader, Options, Progress},
    self_test::prepare,
};
use disk_discovery::LinuxDiscovery;
use disk_health::Policy;
use disk_smart::Smartctl;

pub fn is_whole_disk(device: &Device) -> bool {
    matches!(
        device.kind,
        DeviceKind::Physical | DeviceKind::Virtual | DeviceKind::UnknownDisk
    )
}

pub fn inspect<D: Discovery, P: Diagnostics, A: Assess>(
    discovery: D,
    diagnostics: P,
    assessor: A,
    device: &Device,
) -> Result<Report, Error> {
    // A path from the sidebar may now point to a different attachment. Verify
    // the complete discovery identity before the service attempts any probe.
    let fresh = disk_core::resolve_device(&discovery, &device.id)?;
    if !same_attachment(device, &fresh) {
        return Err(Error::DeviceChanged);
    }
    Inspection {
        discovery: Selected(fresh),
        diagnostics,
        assessor,
    }
    .inspect(&device.id)
}

pub fn same_attachment(left: &Device, right: &Device) -> bool {
    left.id == right.id
        && left.path == right.path
        && left.major_minor == right.major_minor
        && left.disk_sequence == right.disk_sequence
}

struct Selected(Device);

impl Discovery for Selected {
    fn discover(&self) -> Result<Vec<Device>, Error> {
        Ok(vec![self.0.clone()])
    }
}

pub struct TestReceipt {
    pub estimated_seconds: Option<u64>,
}

pub fn issue_test(
    device: &Device,
    policy: &Policy,
    request: TestRequest,
    confirmed: bool,
) -> Result<TestReceipt, Error> {
    let fresh = disk_core::resolve_device(&LinuxDiscovery, &device.id)?;
    if !same_attachment(device, &fresh) {
        return Err(Error::DeviceChanged);
    }
    let test = prepare(&fresh, &Smartctl, policy, request, confirmed)?;
    let output = test.execute()?;
    let raw =
        String::from_utf8(output.stdout).map_err(|error| Error::InvalidData(error.to_string()))?;
    let response = disk_smart::parse(raw, output.status)?;
    if output.status & 0x07 != 0 {
        return Err(Error::Process(format!(
            "smartctl: {}",
            response.messages.join(" ")
        )));
    }
    Ok(TestReceipt {
        estimated_seconds: test.estimated_seconds,
    })
}

pub fn surface_scan(
    device: &Device,
    policy: &Policy,
    options: &Options,
    confirmed: bool,
    cancelled: impl Fn() -> bool,
    progress: impl FnMut(Progress),
) -> Result<scan::Report, Error> {
    if cancelled() {
        return Err(Error::Process(
            "scan cancelled before opening device".into(),
        ));
    }
    let mut reader = LinuxReader::open(device, options.block_size)?;
    let report = inspect(LinuxDiscovery, Smartctl, policy, device)?;
    if report.diagnostics.test_execution.running == Some(true)
        || report.diagnostics.test_execution.offline_running == Some(true)
    {
        return Err(Error::Process(
            "a device self-test is already running".into(),
        ));
    }
    if matches!(report.assessment.health, Health::Critical | Health::Failed) && !confirmed {
        return Err(Error::Process(
            "critical health requires confirmation".into(),
        ));
    }
    scan::scan(device.id.clone(), &mut reader, options, cancelled, progress)
}

/// Returns locally readable monitoring samples without contacting the device.
pub fn recorded_history(
    device: &Device,
) -> Result<Vec<(u64, disk_core::monitoring::Metrics)>, disk_storage::Error> {
    if !device.persistent_id {
        return Ok(Vec::new());
    }
    let path = match std::env::var_os("OXIDEDISK_HISTORY_DB") {
        Some(path) => std::path::PathBuf::from(path),
        None => disk_storage::default_path()?,
    };
    let store = match disk_storage::Store::read_only(&path) {
        Ok(store) => store,
        Err(disk_storage::Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Vec::new());
        }
        Err(error) => return Err(error),
    };
    let Some(rows) = store.history_optional(&device.id, 120, false)? else {
        return Ok(Vec::new());
    };
    let mut result = Vec::new();
    for row in rows.into_iter().rev() {
        if let Some(time) = row["time"].as_u64()
            && !row["metrics"].is_null()
        {
            result.push((time, serde_json::from_value(row["metrics"].clone())?));
        }
    }
    Ok(result)
}
