use clap::Args;
use disk_core::{Error, Health, resolve_device};
use disk_diagnostics::scan::{self, LinuxReader, Options, Stop};
use disk_discovery::LinuxDiscovery;
use serde_json::Value;
use std::{
    io::{self, Write},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

static CANCELLED: AtomicBool = AtomicBool::new(false);

extern "C" fn cancel_scan(_: libc::c_int) {
    CANCELLED.store(true, Ordering::Relaxed);
}

pub(crate) fn install_interrupt_handler() -> Result<(), Error> {
    // SAFETY: a zeroed sigaction is initialized below before registration.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = cancel_scan as *const () as usize;
    // SAFETY: both calls receive initialized, writable sigaction storage. The
    // handler has C ABI and only performs a lock-free atomic store.
    unsafe { libc::sigemptyset(&mut action.sa_mask) };
    if unsafe { libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

#[derive(Args)]
pub struct ScanArgs {
    /// Exact inventory path or device identifier.
    device: String,
    /// Scan in read-only mode (always enabled).
    #[arg(long)]
    read_only: bool,
    #[arg(long, default_value_t = 0)]
    start_lba: u64,
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    sector_count: Option<u64>,
    /// Read size in bytes, a multiple of the device logical sector size.
    #[arg(long, default_value_t = 1_048_576, value_parser = clap::value_parser!(u32).range(1..=8_388_608))]
    block_size: u32,
    #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u64).range(1..))]
    slow_ms: u64,
    #[arg(long, default_value_t = 250, value_parser = clap::value_parser!(u64).range(1..))]
    severe_ms: u64,
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(1..=3600))]
    read_timeout_seconds: u64,
    #[arg(long, default_value_t = 86_400, value_parser = clap::value_parser!(u64).range(1..=604_800))]
    timeout_seconds: u64,
    /// Confirm the read load after a critical or failed health assessment.
    #[arg(long)]
    confirm_critical: bool,
}

pub fn run(args: &ScanArgs, show_progress: bool) -> Result<(Value, u8), Error> {
    use disk_core::{Assess, Diagnostics};
    let options = Options {
        start_lba: args.start_lba,
        sector_count: args.sector_count,
        block_size: args.block_size as usize,
        slow: Duration::from_millis(args.slow_ms),
        severe: Duration::from_millis(args.severe_ms),
        read_timeout: Duration::from_secs(args.read_timeout_seconds),
        total_timeout: Duration::from_secs(args.timeout_seconds),
    };
    if options.slow >= options.severe {
        return Err(Error::InvalidData(
            "--severe-ms must exceed --slow-ms".into(),
        ));
    }
    install_interrupt_handler()?;
    let device = resolve_device(&LinuxDiscovery, &args.device)?;
    let mut reader = LinuxReader::open(&device, options.block_size)?;
    match disk_smart::Smartctl.collect(&device) {
        Ok(snapshot)
            if snapshot.test_execution.running == Some(true)
                || snapshot.test_execution.offline_running == Some(true) =>
        {
            return Err(Error::Process(
                "a device self-test is already running".into(),
            ));
        }
        Ok(snapshot)
            if matches!(
                disk_health::Policy::default().assess(&snapshot).health,
                Health::Critical | Health::Failed
            ) =>
        {
            eprintln!(
                "oxidedisk: a surface scan puts sustained read load on this critically unhealthy disk"
            );
            if !args.confirm_critical {
                return Err(Error::Process(
                    "back up important data first and use --confirm-critical to proceed".into(),
                ));
            }
        }
        Ok(snapshot)
            if matches!(
                disk_health::Policy::default().assess(&snapshot).health,
                Health::Unknown | Health::Unsupported
            ) =>
        {
            eprintln!("oxidedisk: health could not be assessed before starting the read-only scan");
        }
        Err(error) => eprintln!("oxidedisk: health probe before scan failed: {error}"),
        _ => {}
    }
    let mut last_progress = Instant::now();
    let report = scan::scan(
        device.id,
        &mut reader,
        &options,
        || CANCELLED.load(Ordering::Relaxed),
        |progress| {
            if show_progress && last_progress.elapsed() >= Duration::from_secs(1) {
                let fraction = progress.attempted as f64 / progress.total as f64;
                let eta = progress.elapsed.as_secs_f64() * (1.0 - fraction) / fraction;
                eprintln!(
                    "scan {:.1}% ({}/{}) · about {:.0}s remaining",
                    fraction * 100.0,
                    progress.attempted,
                    progress.total,
                    eta
                );
                last_progress = Instant::now();
            }
        },
    )?;
    let code = match report.stop {
        Stop::Complete if report.failed_reads == 0 => 0,
        Stop::Complete => 11,
        Stop::Cancelled => 130,
        Stop::Timeout => 124,
        _ => 3,
    };
    Ok((serde_json::to_value(report)?, code))
}

pub fn render(out: &mut impl Write, value: &Value, color: bool) -> io::Result<()> {
    let mut summary = value.clone();
    if let Some(fields) = summary.as_object_mut() {
        fields.remove("map");
    }
    super::table(out, &summary, "")?;
    writeln!(out, "Logical block map (one cell covers a range of LBAs)")?;
    for (index, cell) in value["map"].as_array().into_iter().flatten().enumerate() {
        let (marker, tone) = match cell["state"].as_str() {
            Some("read") => (".", "32"),
            Some("slow") => ("s", "33"),
            Some("delayed") => ("D", "38;5;208"),
            Some("failure") => ("X", "31"),
            _ => ("-", "37"),
        };
        if color {
            write!(out, "\x1b[{tone}m{marker}\x1b[0m")?;
        } else {
            write!(out, "{marker}")?;
        }
        if index % 64 == 63 {
            writeln!(out)?;
        }
    }
    writeln!(out, "\n. read   s slow   D delayed   X failed   - untested")
}

pub(crate) fn cancelled() -> bool {
    CANCELLED.load(Ordering::Relaxed)
}
