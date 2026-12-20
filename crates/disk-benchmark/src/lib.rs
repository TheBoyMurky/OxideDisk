//! Benchmark service for an owned temporary file on a selected filesystem.
use disk_core::{Device, DeviceKind, Discovery, Error};
use disk_discovery::MonitoringDiscovery;
use disk_security::{
    Tool,
    benchmark::{self, Job},
};
use serde::Serialize;
use serde_json::Value;
use std::{
    fs::File,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::Path,
    time::Instant,
};

pub use disk_security::benchmark::Workload;

#[derive(Clone, Copy)]
pub struct Options {
    pub workload: Workload,
    pub bytes: u64,
    pub block_size: u32,
    pub queue_depth: u32,
    pub duration_seconds: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub schema_version: u8,
    pub device_id: Option<String>,
    pub workload: &'static str,
    pub file_size_bytes: u64,
    pub block_size: u32,
    pub queue_depth: u32,
    pub benchmark_ms: u64,
    pub elapsed_ms: u64,
    pub transferred_bytes: u64,
    pub throughput_mb_s: f64,
    pub iops: f64,
    pub mean_latency_ns: f64,
    pub p50_latency_ns: Option<u64>,
    pub p95_latency_ns: Option<u64>,
    pub p99_latency_ns: Option<u64>,
    pub temperature_before_celsius: Option<i64>,
    pub temperature_after_celsius: Option<i64>,
}

pub fn run(directory: &Path, options: Options) -> Result<Report, Error> {
    let job = Job {
        workload: options.workload,
        bytes: options.bytes,
        block_size: options.block_size,
        depth: options.queue_depth,
        duration_seconds: Some(options.duration_seconds),
    };
    job.validate()?;
    Tool::Fio.executable()?;
    if !directory.is_absolute() || !directory.metadata()?.is_dir() {
        return Err(Error::InvalidData(
            "choose an absolute path to a writable directory".into(),
        ));
    }
    let timer = Instant::now();
    let file = tempfile::tempfile_in(directory)?;
    check_space(&file, options.bytes)?;
    file.set_len(options.bytes)?;
    let device = disk_for_file(&file);
    let before = device.as_ref().and_then(temperature);
    if options.workload.reading() {
        // A sparse or fallocated extent could satisfy reads with zero pages without disk I/O.
        let preparation = Job {
            workload: Workload::Write,
            bytes: options.bytes,
            block_size: options.block_size,
            depth: options.queue_depth,
            duration_seconds: None,
        };
        let filled = benchmark::run(&file, &preparation)?;
        let report = parse(&filled.stdout, filled.status, Workload::Write)?;
        if report.transferred_bytes != options.bytes {
            return Err(Error::Process(
                "fio did not initialize the entire read test file".into(),
            ));
        }
    }
    let io = benchmark::run(&file, &job)?;
    let mut result = parse(&io.stdout, io.status, options.workload)?;
    result.device_id = device
        .as_ref()
        .filter(|device| device.persistent_id)
        .map(|device| device.id.clone());
    result.file_size_bytes = options.bytes;
    result.block_size = options.block_size;
    result.queue_depth = options.queue_depth;
    result.temperature_before_celsius = before;
    result.temperature_after_celsius = device.as_ref().and_then(temperature);
    result.elapsed_ms = timer.elapsed().as_millis().try_into().unwrap_or(u64::MAX);
    Ok(result)
}

fn check_space(file: &File, size: u64) -> Result<(), Error> {
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: fstatvfs writes a statvfs into live aligned storage on success.
    if unsafe { libc::fstatvfs(file.as_raw_fd(), stats.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: a successful fstatvfs initialized the result.
    let stats = unsafe { stats.assume_init() };
    let available = u128::from(stats.f_bavail) * u128::from(stats.f_frsize);
    if available < u128::from(size) + 16 * 1024 * 1024 {
        return Err(Error::Process(
            "selected filesystem has insufficient free space".into(),
        ));
    }
    Ok(())
}

fn disk_for_file(file: &File) -> Option<Device> {
    let number = file.metadata().ok()?.dev();
    let id = format!("{}:{}", libc::major(number), libc::minor(number));
    let devices = MonitoringDiscovery.discover().ok()?;
    let volume = devices
        .iter()
        .find(|candidate| candidate.major_minor == id)?;
    let disk = if volume.kind == DeviceKind::Partition {
        devices
            .iter()
            .find(|candidate| volume.parent.as_deref() == Some(&candidate.kernel_name))?
    } else {
        volume
    };
    matches!(disk.kind, DeviceKind::Physical | DeviceKind::UnknownDisk).then(|| disk.clone())
}

fn temperature(device: &Device) -> Option<i64> {
    disk_smart::collect_without_waking(device)
        .ok()
        .flatten()?
        .temperature_celsius
}

pub fn parse(data: &[u8], exit: u8, workload: Workload) -> Result<Report, Error> {
    if exit != 0 {
        return Err(Error::Process(format!("fio exited with status {exit}")));
    }
    let report: Value = serde_json::from_slice(data)?;
    let job = report["jobs"]
        .as_array()
        .filter(|jobs| jobs.len() == 1)
        .and_then(|jobs| jobs.first())
        .ok_or_else(|| Error::InvalidData("expected one fio job".into()))?;
    if job["error"].as_u64() != Some(0) {
        return Err(Error::Process(
            "fio reported an unsuccessful benchmark job".into(),
        ));
    }
    let io = if workload.reading() {
        &job["read"]
    } else {
        &job["write"]
    };
    let bad =
        || Error::InvalidData("fio statistics missing or outside their expected range".into());
    let numeric = |field: &Value| {
        field
            .as_f64()
            .filter(|value| value.is_finite() && *value >= 0.0)
            .ok_or_else(bad)
    };
    let transferred_bytes = io["io_bytes"]
        .as_u64()
        .filter(|size| *size != 0)
        .ok_or_else(bad)?;
    let lat = &io["lat_ns"];
    let quantile = |number| lat["percentile"][number].as_u64();
    Ok(Report {
        schema_version: 1,
        device_id: None,
        workload: workload.name(),
        file_size_bytes: 0,
        block_size: 0,
        queue_depth: 0,
        elapsed_ms: 0,
        benchmark_ms: io["runtime"].as_u64().ok_or_else(bad)?,
        transferred_bytes,
        throughput_mb_s: numeric(&io["bw_bytes"])? / 1_000_000.0,
        iops: numeric(&io["iops"])?,
        mean_latency_ns: numeric(&lat["mean"])?,
        p50_latency_ns: quantile("50.000000"),
        p95_latency_ns: quantile("95.000000"),
        p99_latency_ns: quantile("99.000000"),
        temperature_before_celsius: None,
        temperature_after_celsius: None,
    })
}

pub fn record(path: &Path, report: &Report) -> Result<(), disk_storage::Error> {
    let store = if path.exists() {
        disk_storage::Store::open_existing(path)?
    } else {
        disk_storage::Store::open(path, 512 * 1024 * 1024)?
    };
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_secs()).ok())
        .ok_or(disk_storage::Error::Policy("system time is out of range"))?;
    store.save_benchmark(time, report.device_id.as_deref(), report.workload, report)
}

#[cfg(test)]
mod tests {
    use super::*;
    const FIO: &[u8] = br#"{"jobs":[{"error":0,"read":{"io_bytes":16777216,"runtime":1000,
        "bw_bytes":16777216,"iops":4096.5,"lat_ns":{"mean":900,"percentile":{"50.000000":800,"95.000000":1000,"99.000000":1900}}}}]}"#;

    #[test]
    fn report_preserves_bandwidth_units_and_total_latency() {
        let report = parse(FIO, 0, Workload::Read).unwrap();
        assert_eq!(report.throughput_mb_s, 16.777216);
        assert_eq!(report.p99_latency_ns, Some(1900));
        assert_eq!(report.iops, 4096.5);
        assert!(parse(FIO, 0, Workload::Write).is_err());
        assert!(parse(FIO, 1, Workload::Read).is_err());
    }
}

#[cfg(test)]
mod fio_smoke {
    use super::*;

    #[test]
    #[ignore = "requires distro fio and writable tmpfs at /dev/shm"]
    fn distro_fio_benchmarks_private_memory_files() {
        for workload in [
            Workload::Read,
            Workload::Write,
            Workload::RandRead,
            Workload::RandWrite,
        ] {
            let report = run(
                Path::new("/dev/shm"),
                Options {
                    workload,
                    bytes: 16 * 1024 * 1024,
                    block_size: 4096,
                    queue_depth: 4,
                    duration_seconds: 1,
                },
            )
            .unwrap();
            assert!(report.transferred_bytes > 0);
            assert!(report.p99_latency_ns.is_some());
        }
    }
}
