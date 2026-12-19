use clap::{Args, Subcommand, ValueEnum};
use disk_core::{Collection, Diagnostics, Error, Health, TestOutcome, TestRequest, resolve_device};
use disk_diagnostics::self_test::{observe, prepare};
use disk_discovery::LinuxDiscovery;
use disk_health::Policy;
use disk_security::self_test::Backend;
use disk_smart::Smartctl;
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    io::{self, IsTerminal, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Subcommand)]
pub enum TestCommand {
    /// Start an available background device self-test.
    Start(Start),
    /// Read self-test support, progress, and device-retained history.
    Status { device: String },
    /// Request cancellation of a running device self-test.
    Cancel {
        device: String,
        /// Create a private JSON Lines operation record.
        #[arg(long)]
        record: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    Short,
    Extended,
    Conveyance,
    Selective,
    Offline,
}

#[derive(Args)]
pub struct Start {
    device: String,
    #[arg(long = "type", value_enum)]
    kind: Kind,
    /// Inclusive LBA range for a selective test.
    #[arg(long, value_parser = lba_range)]
    range: Option<(u64, u64)>,
    /// Wait this many seconds before dispatch. The CLI must remain running.
    #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u64).range(..=604800))]
    delay_seconds: u64,
    /// Poll for completion and exit with the resulting test status.
    #[arg(long)]
    wait: bool,
    #[arg(long, default_value_t = 86400, value_parser = clap::value_parser!(u64).range(1..=604800))]
    wait_timeout_seconds: u64,
    #[arg(long)]
    confirm_critical: bool,
    /// Create a private JSON Lines operation record.
    #[arg(long)]
    record: Option<PathBuf>,
}

fn lba_range(value: &str) -> Result<(u64, u64), &'static str> {
    let (first, last) = value.split_once('-').ok_or("use FIRST-LAST")?;
    let first = first.parse().map_err(|_| "invalid first LBA")?;
    let last = last.parse().map_err(|_| "invalid last LBA")?;
    if first > last {
        return Err("the first LBA must be at or below the last LBA");
    }
    Ok((first, last))
}

fn request(start: &Start) -> Result<TestRequest, Error> {
    match (start.kind, start.range) {
        (Kind::Short, None) => Ok(TestRequest::Short),
        (Kind::Extended, None) => Ok(TestRequest::Extended),
        (Kind::Conveyance, None) => Ok(TestRequest::Conveyance),
        (Kind::Offline, None) => Ok(TestRequest::Offline),
        (Kind::Selective, Some((first_lba, last_lba))) => Ok(TestRequest::Selective {
            first_lba,
            last_lba,
        }),
        (Kind::Selective, None) => Err(Error::InvalidData(
            "selective tests require --range FIRST-LAST".into(),
        )),
        _ => Err(Error::InvalidData(
            "--range is available only for selective tests".into(),
        )),
    }
}

fn wait_until(deadline: Instant) -> bool {
    while Instant::now() < deadline {
        if super::surface::cancelled() {
            return false;
        }
        thread::sleep(
            deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(200)),
        );
    }
    !super::surface::cancelled()
}

fn record(file: &mut Option<File>, event: &Value) -> Result<(), Error> {
    if let Some(file) = file {
        serde_json::to_writer(&mut *file, event)?;
        file.write_all(b"\n")?;
        file.sync_data()?;
    }
    Ok(())
}

pub fn run(command: &TestCommand) -> Result<(Value, u8), Error> {
    let path = match command {
        TestCommand::Start(start) => {
            request(start)?;
            if matches!(start.kind, Kind::Offline) && start.wait {
                return Err(Error::InvalidData(
                    "offline test polling may interrupt the test; omit --wait".into(),
                ));
            }
            start.record.as_ref()
        }
        TestCommand::Cancel { record, .. } => record.as_ref(),
        TestCommand::Status { .. } => None,
    };
    let mut journal = path
        .map(|path| {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
        })
        .transpose()?;
    let result = run_inner(command, &mut journal);
    match &result {
        Ok((event, _)) => record(&mut journal, event)?,
        Err(error) => record(
            &mut journal,
            &json!({"state":"error", "error":error.to_string()}),
        )?,
    }
    result
}

fn epoch_seconds() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|time| time.as_secs())
}

fn run_inner(command: &TestCommand, journal: &mut Option<File>) -> Result<(Value, u8), Error> {
    let (selector, start, request) = match command {
        TestCommand::Status { device } => {
            let disk = resolve_device(&LinuxDiscovery, device)?;
            let snapshot = Smartctl.collect(&disk)?;
            let code = match snapshot.collection {
                Collection::Complete => 0,
                Collection::Unavailable => 3,
                _ => 12,
            };
            return Ok((
                json!({
                    "device_id": disk.id, "collection": snapshot.collection, "messages": snapshot.messages,
                    "command_backend_available": Backend::from_probe(snapshot.protocol, snapshot.smartctl_device_type.as_deref()).is_some(),
                    "capabilities": snapshot.test_capabilities, "execution": snapshot.test_execution,
                    "completed_percent": snapshot.test_completed_percent, "history": snapshot.self_tests,
                }),
                code,
            ));
        }
        TestCommand::Start(start) => (&start.device, Some(start), request(start)?),
        TestCommand::Cancel { device, .. } => (device, None, TestRequest::Cancel),
    };
    let disk = resolve_device(&LinuxDiscovery, selector)?;
    super::surface::install_interrupt_handler()?;
    if let Some(start) = start.filter(|start| start.delay_seconds > 0) {
        record(
            journal,
            &json!({
                "device_id": disk.id, "request": request, "state": "scheduled",
                "due_timestamp_seconds": epoch_seconds().and_then(|now| now.checked_add(start.delay_seconds)),
            }),
        )?;
        eprintln!(
            "self-test scheduled in {}s for {}",
            start.delay_seconds,
            disk.path.display()
        );
        if !wait_until(Instant::now() + Duration::from_secs(start.delay_seconds)) {
            return Ok((
                json!({"device_id": disk.id, "state": "cancelled_before_dispatch"}),
                130,
            ));
        }
    }
    let confirmed = start.is_some_and(|start| start.confirm_critical);
    let prepared = prepare(&disk, &Smartctl, &Policy::default(), request, confirmed)?;
    let estimated_seconds = prepared.estimated_seconds;
    if request != TestRequest::Cancel
        && matches!(prepared.health, Health::Critical | Health::Failed)
    {
        eprintln!(
            "oxidedisk: self-test will put additional load on this critically unhealthy disk"
        );
    }
    let initial = observe(&prepared.snapshot, request);
    if super::surface::cancelled() {
        return Ok((
            json!({"device_id": disk.id, "state": "cancelled_before_dispatch"}),
            130,
        ));
    }
    record(
        journal,
        &json!({
            "device_id": disk.id, "request": request, "state": "dispatching",
            "timestamp_seconds": epoch_seconds(),
        }),
    )?;
    let output = prepared.execute()?;
    drop(prepared);
    let raw =
        String::from_utf8(output.stdout).map_err(|error| Error::InvalidData(error.to_string()))?;
    let confirmation = disk_smart::parse(raw, output.status)?;
    let accepted = output.status & 0x07 == 0;
    let mut result = json!({
        "schema_version": 1, "device_id": disk.id, "request": request,
        "state": if !accepted { "rejected" } else if request == TestRequest::Cancel { "abort_requested" } else { "start_requested" },
        "estimated_seconds": estimated_seconds, "smartctl_exit_mask": output.status,
        "timestamp_seconds": epoch_seconds(),
        "messages": confirmation.messages, "raw_json": confirmation.raw_json,
    });
    if !accepted {
        return Ok((result, 3));
    }
    let Some(start) = start.filter(|start| start.wait) else {
        return Ok((result, 0));
    };
    record(journal, &result)?;
    let deadline = Instant::now() + Duration::from_secs(start.wait_timeout_seconds);
    let mut observed_active = false;
    let mut last_progress = Instant::now();
    loop {
        if !wait_until((Instant::now() + Duration::from_secs(5)).min(deadline)) {
            result["state"] = "wait_cancelled".into();
            return Ok((result, 130));
        }
        if Instant::now() >= deadline {
            result["state"] = "wait_timeout".into();
            return Ok((result, 124));
        }
        let next = match Smartctl.collect(&disk) {
            Ok(next) => next,
            Err(error) => {
                result["state"] = "status_unavailable".into();
                result["error"] = error.to_string().into();
                return Ok((result, 3));
            }
        };
        let current = observe(&next, request);
        result["completed_percent"] = json!(next.test_completed_percent);
        if current.active == Some(true) {
            observed_active = true;
            if io::stderr().is_terminal() && last_progress.elapsed() >= Duration::from_secs(15) {
                if let Some(percent) = next.test_completed_percent {
                    eprintln!("self-test running · {percent}% complete");
                } else {
                    eprintln!("self-test running");
                }
                last_progress = Instant::now();
            }
        }
        if let Some(outcome) = completed(&initial, &current) {
            result["state"] = "finished".into();
            result["outcome"] = json!(outcome);
            result["first_error_lba"] = json!(current.first_error_lba);
            let code = if outcome.failed() {
                11
            } else if outcome == TestOutcome::Passed {
                0
            } else {
                12
            };
            return Ok((result, code));
        }
        if observed_active && current.active == Some(false) {
            result["state"] = "finished_unconfirmed".into();
            return Ok((result, 12));
        }
        if matches!(
            next.collection,
            Collection::Unavailable | Collection::Unsupported
        ) {
            result["state"] = "status_unavailable".into();
            return Ok((result, 12));
        }
    }
}

fn completed(
    initial: &disk_diagnostics::self_test::Observation,
    current: &disk_diagnostics::self_test::Observation,
) -> Option<TestOutcome> {
    let changed = current.history_count != initial.history_count
        || (
            current.outcome,
            current.first_error_lba,
            current.lifetime_hours,
        ) != (
            initial.outcome,
            initial.first_error_lba,
            initial.lifetime_hours,
        );
    if current.active == Some(false) && changed {
        current.outcome
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use disk_diagnostics::self_test::Observation;

    #[test]
    fn stale_or_running_tests_do_not_complete_the_wait() {
        let initial = Observation {
            active: Some(false),
            outcome: Some(TestOutcome::Passed),
            lifetime_hours: Some(12),
            first_error_lba: None,
            history_count: 1,
        };
        assert_eq!(completed(&initial, &initial), None);
        let mut newer = Observation {
            active: Some(true),
            outcome: Some(TestOutcome::Aborted),
            lifetime_hours: Some(13),
            first_error_lba: None,
            history_count: 1,
        };
        assert_eq!(completed(&initial, &newer), None);
        newer.active = Some(false);
        assert_eq!(completed(&initial, &newer), Some(TestOutcome::Aborted));
    }
}
