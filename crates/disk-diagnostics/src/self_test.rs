//! Admission rules for device self-tests. All observations come from a fresh probe.
use disk_core::{Collection, Device, Error, Health, Protocol, Snapshot, TestOutcome, TestRequest};

pub fn admit(
    device: &Device,
    snapshot: &Snapshot,
    health: Health,
    request: TestRequest,
    confirmed: bool,
) -> Result<Option<u64>, Error> {
    if matches!(
        snapshot.collection,
        Collection::Unavailable | Collection::Unsupported
    ) {
        return Err(Error::Process(
            "self-test capability could not be verified".into(),
        ));
    }
    if !matches!(snapshot.protocol, Protocol::Ata | Protocol::Nvme) {
        return Err(Error::Process(
            "self-test commands are unavailable for this protocol".into(),
        ));
    }
    let execution = &snapshot.test_execution;
    let tests = &snapshot.test_capabilities;
    if request == TestRequest::Cancel {
        if execution.running == Some(true)
            || (execution.offline_running == Some(true)
                && execution.offline_abort_supported == Some(true))
        {
            return Ok(None);
        }
        return Err(Error::Process(
            "no abortable test is confirmed to be running".into(),
        ));
    }
    if execution.running != Some(false)
        || (snapshot.protocol == Protocol::Ata && execution.offline_running != Some(false))
    {
        return Err(Error::Process(
            "a diagnostic is active or idle state could not be verified".into(),
        ));
    }
    let (support, duration) = match request {
        TestRequest::Short => (tests.short, minutes(execution.short_minutes)),
        TestRequest::Extended => (tests.extended, minutes(execution.extended_minutes)),
        TestRequest::Conveyance => (tests.conveyance, minutes(execution.conveyance_minutes)),
        TestRequest::Offline => (tests.offline, execution.offline_seconds),
        TestRequest::Selective {
            first_lba,
            last_lba,
        } => {
            let end = device
                .capacity_bytes
                .zip(device.logical_sector_bytes)
                .and_then(|(bytes, sector)| bytes.checked_div(u64::from(sector)))
                .ok_or_else(|| {
                    Error::InvalidData("selective test requires known disk geometry".into())
                })?;
            if first_lba > last_lba || last_lba >= end {
                return Err(Error::InvalidData(
                    "selective self-test range is outside the device".into(),
                ));
            }
            (tests.selective, None)
        }
        TestRequest::Cancel => return Ok(None),
    };
    if support != Some(true) {
        return Err(Error::Process(
            "the selected self-test is unsupported or unverified".into(),
        ));
    }
    if matches!(health, Health::Critical | Health::Failed) && !confirmed {
        return Err(Error::Process("the disk is critically unhealthy. Back up important data first and use --confirm-critical to proceed".into()));
    }
    Ok(duration)
}

fn minutes(value: Option<u64>) -> Option<u64> {
    value.and_then(|value| value.checked_mul(60))
}

#[derive(Debug, PartialEq, Eq)]
pub struct Observation {
    pub active: Option<bool>,
    pub outcome: Option<TestOutcome>,
    pub first_error_lba: Option<u64>,
    pub lifetime_hours: Option<u64>,
    pub history_count: usize,
}

pub fn observe(snapshot: &Snapshot, request: TestRequest) -> Observation {
    if request == TestRequest::Offline {
        return Observation {
            active: snapshot.test_execution.offline_running,
            outcome: snapshot.test_execution.offline_outcome,
            first_error_lba: None,
            lifetime_hours: None,
            history_count: 0,
        };
    }
    let latest = snapshot
        .self_tests
        .iter()
        .find(|test| test.outcome != TestOutcome::InProgress);
    Observation {
        active: snapshot.test_execution.running,
        outcome: latest.map(|test| test.outcome),
        first_error_lba: latest.and_then(|test| test.first_error_lba),
        lifetime_hours: latest.and_then(|test| test.power_on_hours),
        history_count: snapshot
            .self_tests
            .iter()
            .filter(|test| test.outcome != TestOutcome::InProgress)
            .count(),
    }
}

/// Holds the per-device diagnostic lock between admission and command dispatch.
pub struct PreparedTest<'a> {
    session: disk_security::self_test::Session<'a>,
    backend: disk_security::self_test::Backend,
    request: TestRequest,
    pub estimated_seconds: Option<u64>,
    pub health: Health,
    pub snapshot: Snapshot,
}

impl PreparedTest<'_> {
    pub fn execute(&self) -> Result<disk_security::Output, Error> {
        self.session.execute(self.backend, self.request)
    }
}

pub fn prepare<'a>(
    device: &'a Device,
    diagnostics: &impl disk_core::Diagnostics,
    assessor: &impl disk_core::Assess,
    request: TestRequest,
    confirmed: bool,
) -> Result<PreparedTest<'a>, Error> {
    use disk_security::self_test::{Backend, Session};
    let session = Session::open(device)?;
    let snapshot = diagnostics.collect(device)?;
    let health = assessor.assess(&snapshot).health;
    let estimated_seconds = admit(device, &snapshot, health, request, confirmed)?;
    let backend = Backend::from_probe(snapshot.protocol, snapshot.smartctl_device_type.as_deref())
        .ok_or_else(|| {
            Error::Process("self-test transport is unavailable for this device".into())
        })?;
    Ok(PreparedTest {
        session,
        backend,
        request,
        estimated_seconds,
        health,
        snapshot,
    })
}
