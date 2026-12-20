use crate::{
    Collector, Error, LinuxProbe,
    config::{Config, Profile},
    scheduling, timestamp,
};
use clap::Args;
use disk_discovery::MonitoringDiscovery;
use disk_security::hotplug::Hotplug;
use disk_storage::{CollectorLock, Store, default_path};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use tracing_subscriber::{EnvFilter, util::SubscriberInitExt};

#[derive(Args)]
pub struct MonitorArgs {
    /// Absolute path in a private state directory.
    #[arg(long)]
    pub database: Option<PathBuf>,
    /// Read monitoring options from this JSON file.
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long, value_enum)]
    profile: Option<Profile>,
    #[arg(long, value_parser = clap::value_parser!(u64).range(5..=86400))]
    interval: Option<u64>,
    /// Collect once and return to the caller.
    #[arg(long)]
    once: bool,
    /// Permit reading sleeping disks and devices with unknown standby support.
    #[arg(long)]
    wake_disks: bool,
    /// Enable dispatch of self-tests previously queued in this database.
    #[arg(long)]
    allow_scheduled_tests: bool,
    /// Deliver alerts to the current local desktop session.
    #[arg(long)]
    desktop_notifications: bool,
    /// Enable Prometheus scraping on 127.0.0.1 at this port.
    #[arg(long)]
    metrics_port: Option<u16>,
    #[arg(long)]
    json_logs: bool,
}

pub fn run(args: &MonitorArgs) -> Result<(), Error> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let logs = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false);
    if args.json_logs {
        logs.json().finish().try_init()?;
    } else {
        logs.finish().try_init()?;
    }
    let mut raw = Config::load(args.config.as_deref())?;
    if let Some(profile) = args.profile {
        raw.profile = profile;
    }
    if let Some(seconds) = args.interval {
        raw.poll_seconds = Some(seconds);
    }
    raw.wake_disks |= args.wake_disks;
    raw.desktop_notifications |= args.desktop_notifications;
    raw.metrics_port = args.metrics_port.or(raw.metrics_port);
    raw.allow_scheduled_tests |= args.allow_scheduled_tests;
    let config = Config::validate(raw)?;
    let database = match &args.database {
        Some(path) => path.clone(),
        None => default_path()?,
    };
    let _guard = CollectorLock::acquire(&database)?;
    let mut store = Store::open(&database, config.database_mib * 1024 * 1024)?;
    store.record_config(timestamp()?, &config)?;
    let _metrics = config
        .metrics_port
        .map(|port| disk_telemetry::Server::start(database.clone(), port))
        .transpose()?;
    if let Some(server) = &_metrics {
        tracing::info!(port = server.port, "loopback metrics collector ready");
    }
    let interrupted = store.recover_dispatches(timestamp()?)?;
    if interrupted != 0 {
        tracing::warn!(
            interrupted,
            "previous self-test dispatch could not be confirmed"
        );
    }
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGINT, stop.clone())?;
    signal_hook::flag::register(signal_hook::consts::SIGTERM, stop.clone())?;
    let collector = Collector {
        discovery: MonitoringDiscovery,
        probe: LinuxProbe {
            wake_disks: config.wake_disks,
        },
        config: &config,
        boot: boot.trim(),
    };
    let mut hotplug = if args.once {
        None
    } else {
        match Hotplug::start() {
            Ok(watcher) => Some(watcher),
            Err(_) => {
                tracing::warn!("udev notifications unavailable; using periodic rediscovery");
                None
            }
        }
    };
    let mut maintenance = None::<Instant>;
    let mut operation = 0_u64;
    while !stop.load(Ordering::Relaxed) {
        operation = operation.wrapping_add(1);
        let span = tracing::info_span!("poll", operation);
        let _entered = span.enter();
        let now = timestamp()?;
        if maintenance.is_none_or(|last| last.elapsed() >= Duration::from_secs(3600)) {
            store.retention(
                now.saturating_sub(i64::from(config.retention_days) * 86400),
                config.samples_per_device,
            )?;
            maintenance = Some(Instant::now());
        }
        let mut jobs = HashMap::new();
        for job in store.jobs(true, 10_000)? {
            if !scheduling::expire(&store, &job, now)? {
                jobs.insert(job.identity.clone(), job);
            }
        }
        let mut schedule_error = None;
        let mut notifications = 0;
        let cycle = collector.collect(
            &mut store,
            now,
            || stop.load(Ordering::Relaxed),
            |event| {
                if config.desktop_notifications && notifications < 8 {
                    notifications += 1;
                    if disk_security::desktop_alert(
                        &event.rule,
                        event.state == "recovered",
                        event.severity == "critical",
                    )
                    .is_err()
                    {
                        tracing::warn!("desktop alert delivery failed");
                    }
                }
                if event.severity == "critical" && event.state == "raised" {
                    tracing::error!(
                        disk = event.device_row,
                        rule = event.rule,
                        state = event.state,
                        "disk alert"
                    );
                } else {
                    tracing::warn!(
                        disk = event.device_row,
                        rule = event.rule,
                        state = event.state,
                        "disk alert"
                    );
                }
            },
            |store, key, device, snapshot| {
                if schedule_error.is_none()
                    && let Some(job) = jobs.get(key)
                {
                    schedule_error =
                        scheduling::advance(store, job, device, snapshot, now, &config, || {
                            stop.load(Ordering::Relaxed)
                        })
                        .err();
                }
            },
        );
        if let Some(error) = schedule_error {
            return Err(error);
        }
        match cycle {
            Ok(counts) => tracing::info!(
                devices = counts.devices,
                failures = counts.failures,
                skipped = counts.skipped,
                "poll finished"
            ),
            Err(error) if args.once => return Err(error),
            Err(error) => {
                tracing::error!(
                    class = if error.is::<disk_storage::Error>() {
                        "storage"
                    } else {
                        "inventory"
                    },
                    "poll failed; will retry"
                );
                if error.is::<disk_storage::Error>() {
                    // Remove old samples beyond both time and count caps before retrying a full database.
                    store.retention(
                        now.saturating_sub(i64::from(config.retention_days) * 86400),
                        config.samples_per_device,
                    )?;
                }
            }
        }
        drop(_entered);
        if args.once {
            break;
        }
        let deadline = Instant::now() + Duration::from_secs(config.poll_seconds);
        let mut changed_at = None;
        while Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
            if let Some(watcher) = &mut hotplug {
                match watcher.changed() {
                    Ok(true) => {
                        changed_at.get_or_insert(Instant::now());
                    }
                    Ok(false) => {}
                    Err(_) => {
                        hotplug = None;
                        tracing::warn!("udev monitor stopped; using periodic rediscovery");
                    }
                }
            }
            if changed_at.is_some_and(|event| event.elapsed() >= Duration::from_secs(2)) {
                break;
            }
            thread::sleep(Duration::from_millis(250));
        }
    }
    Ok(())
}
