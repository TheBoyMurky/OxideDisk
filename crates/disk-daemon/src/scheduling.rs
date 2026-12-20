use crate::{Config, Error, LinuxProbe, Probe, fingerprint, policy};
use disk_core::{Device, Diagnostics, Snapshot, TestRequest};
use disk_diagnostics::self_test::prepare;
use disk_storage::{Job, Store, drive_signature};

const EXPIRY: i64 = 86_400;

struct ScheduleProbe(LinuxProbe);

impl Diagnostics for ScheduleProbe {
    fn collect(&self, device: &Device) -> Result<Snapshot, disk_core::Error> {
        self.0
            .poll(device)?
            .ok_or_else(|| disk_core::Error::Process("device deferred by standby policy".into()))
    }
}

pub fn advance(
    store: &Store,
    job: &Job,
    device: &Device,
    snapshot: Option<&Snapshot>,
    now: i64,
    config: &Config,
    stopped: impl Fn() -> bool,
) -> Result<(), Error> {
    let current = drive_signature(&serde_json::to_value(device)?);
    if !current.is_ok_and(|signature| signature == job.drive_signature) {
        store.transition(
            job.id,
            &job.state,
            "rejected",
            now,
            None,
            Some("disk signature changed"),
        )?;
        return Ok(());
    }
    let Some(snapshot) = snapshot else {
        return Ok(());
    };
    if job.state == "running" {
        let current = fingerprint(snapshot).to_string();
        let result = snapshot
            .self_tests
            .iter()
            .find(|entry| entry.outcome != disk_core::TestOutcome::InProgress)
            .filter(|_| {
                snapshot.test_execution.running == Some(false)
                    && job.baseline.as_deref() != Some(&current)
            });
        if let Some(result) = result {
            let outcome = serde_json::to_value(result.outcome)?;
            store.transition(job.id, "running", "complete", now, None, outcome.as_str())?;
            tracing::info!(job = job.id, "scheduled self-test completed");
        }
        return Ok(());
    }
    if !config.allow_scheduled_tests
        || job.state != "queued"
        || job.due > now
        || snapshot.test_execution.running == Some(true)
        || snapshot.test_execution.offline_running == Some(true)
    {
        return Ok(());
    }
    let request = if job.kind == "short" {
        TestRequest::Short
    } else {
        TestRequest::Extended
    };
    let prepared = match prepare(
        device,
        &ScheduleProbe(LinuxProbe {
            wake_disks: config.wake_disks,
        }),
        &policy(config),
        request,
        false,
    ) {
        Ok(prepared) => prepared,
        Err(_) => return Ok(()), // A device can be busy, asleep, or awaiting administrator attention.
    };
    if stopped() {
        return Ok(());
    }
    let baseline = fingerprint(&prepared.snapshot).to_string();
    if !store.transition(job.id, "queued", "dispatching", now, Some(&baseline), None)? {
        return Ok(());
    }
    let (state, outcome) = match prepared.execute() {
        Ok(output) => match String::from_utf8(output.stdout)
            .ok()
            .and_then(|raw| disk_smart::parse(raw, output.status).ok())
        {
            Some(_) if output.status & 0x07 == 0 => ("running", None),
            Some(_) => ("rejected", Some("smartctl rejected dispatch")),
            None => ("uncertain", Some("invalid dispatch confirmation")),
        },
        Err(_) => ("uncertain", Some("unable to verify dispatch")),
    };
    store.transition(job.id, "dispatching", state, now, None, outcome)?;
    tracing::info!(job = job.id, state, "scheduled self-test dispatch");
    Ok(())
}

pub fn expire(store: &Store, job: &Job, now: i64) -> Result<bool, Error> {
    if job.state == "queued" && now.saturating_sub(job.due) > EXPIRY {
        return Ok(store.transition(
            job.id,
            "queued",
            "rejected",
            now,
            None,
            Some("schedule expired"),
        )?);
    }
    if job.state == "running" && now.saturating_sub(job.updated) > EXPIRY {
        return Ok(store.transition(
            job.id,
            "running",
            "uncertain",
            now,
            None,
            Some("completion was not observed"),
        )?);
    }
    Ok(false)
}
