//! Prometheus text exposition from stored observations, with an opt-in loopback listener.
use disk_storage::{MetricDisk, Store};
use std::{
    fmt::Write as _,
    io::{self, Read, Write as _},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub fn render(database: &Path) -> Result<String, disk_storage::Error> {
    let store = Store::read_only(database)?;
    let disks = store.metrics()?;
    let status = store.status()?;
    Ok(format_metrics(
        &disks,
        status.as_ref().and_then(|status| status["time"].as_i64()),
    ))
}

struct Gauge<'a> {
    name: &'static str,
    help: &'static str,
    values: Vec<(i64, Option<&'a str>, i128)>,
}

impl Gauge<'_> {
    fn write(&self, text: &mut String) {
        let name = self.name;
        let _ = writeln!(
            text,
            "# HELP oxidedisk_{name} {}\n# TYPE oxidedisk_{name} gauge",
            self.help
        );
        for (row, state, value) in &self.values {
            if let Some(state) = state {
                let _ = writeln!(
                    text,
                    "oxidedisk_{name}{{disk=\"{row}\",state=\"{state}\"}} {value}"
                );
            } else {
                let _ = writeln!(text, "oxidedisk_{name}{{disk=\"{row}\"}} {value}");
            }
        }
    }
}

fn format_metrics(disks: &[MetricDisk], timestamp: Option<i64>) -> String {
    let mut text = String::new();
    if let Some(time) = timestamp {
        let _ = writeln!(
            text,
            "# HELP oxidedisk_last_poll_timestamp_seconds Last completed inventory cycle.\n# TYPE oxidedisk_last_poll_timestamp_seconds gauge\noxidedisk_last_poll_timestamp_seconds {time}"
        );
    }
    let mut gauges = [
        Gauge {
            name: "disk_health_status",
            help: "Health from the latest stored observation, encoded as a state set.",
            values: vec![],
        },
        Gauge {
            name: "disk_collection_success",
            help: "One for complete or partial collection, zero for collection failure.",
            values: vec![],
        },
        Gauge {
            name: "disk_last_collection_timestamp_seconds",
            help: "Latest attempted collection time, excluding power deferrals.",
            values: vec![],
        },
        Gauge {
            name: "disk_temperature_celsius",
            help: "Current drive temperature in degrees Celsius.",
            values: vec![],
        },
        Gauge {
            name: "disk_pending_sectors",
            help: "Drive-reported pending sectors.",
            values: vec![],
        },
        Gauge {
            name: "disk_reallocated_sectors",
            help: "Drive-reported reallocated sectors.",
            values: vec![],
        },
        Gauge {
            name: "disk_uncorrectable_sectors",
            help: "Drive-reported offline uncorrectable sectors.",
            values: vec![],
        },
        Gauge {
            name: "disk_power_on_hours",
            help: "Drive-reported powered-on hours.",
            values: vec![],
        },
        Gauge {
            name: "disk_endurance_used_percent",
            help: "Drive-reported percentage of estimated endurance used.",
            values: vec![],
        },
        Gauge {
            name: "disk_nvme_media_errors",
            help: "Drive-reported NVMe media and integrity errors, which may reset.",
            values: vec![],
        },
        Gauge {
            name: "disk_selftest_failed",
            help: "One when the newest conclusive firmware test failed.",
            values: vec![],
        },
    ];
    for disk in disks {
        let states = [
            "healthy",
            "warning",
            "degraded",
            "critical",
            "failed",
            "unsupported",
            "unknown",
        ];
        let health = disk
            .health
            .as_deref()
            .filter(|value| states.contains(value))
            .unwrap_or("unknown");
        for state in states {
            gauges[0]
                .values
                .push((disk.row, Some(state), i128::from(health == state)));
        }
        let success = match disk.collection.as_deref() {
            Some("complete" | "partial") => Some(1),
            Some("unavailable") => Some(0),
            _ => None,
        };
        if let Some(value) = success {
            gauges[1].values.push((disk.row, None, value));
        }
        if let Some(time) = disk.attempted {
            gauges[2].values.push((disk.row, None, time.into()));
        }
        if let Some(metrics) = &disk.values {
            let values = [
                metrics.temperature_celsius.map(i128::from),
                metrics.pending_sectors.map(i128::from),
                metrics.reallocated_sectors.map(i128::from),
                metrics.uncorrectable_sectors.map(i128::from),
                metrics.power_on_hours.map(i128::from),
                metrics.endurance_used.map(i128::from),
                metrics.nvme_media_errors.map(i128::from),
                metrics.latest_test_failed.map(i128::from),
            ];
            for (gauge, value) in gauges[3..].iter_mut().zip(values) {
                if let Some(value) = value {
                    gauge.values.push((disk.row, None, value));
                }
            }
        }
    }
    for gauge in gauges {
        gauge.write(&mut text);
    }
    text
}

pub struct Server {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    pub port: u16,
}

impl Server {
    pub fn start(database: PathBuf, port: u16) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let worker = thread::Builder::new()
            .name("prometheus-loopback".into())
            .spawn(move || {
                while !flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = serve(stream, &database);
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(100))
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
            })?;
        Ok(Self {
            stop,
            worker: Some(worker),
            port,
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn serve(mut stream: TcpStream, database: &Path) -> io::Result<()> {
    let mut request = [0_u8; 4096];
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut read = 0;
    let mut complete = false;
    while read < request.len() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        stream.set_read_timeout(Some(remaining))?;
        let got = stream.read(&mut request[read..])?;
        if got == 0 {
            return Ok(());
        }
        read += got;
        if request[..read].windows(4).any(|word| word == b"\r\n\r\n") {
            complete = true;
            break;
        }
    }
    let line = request[..read]
        .split(|byte| *byte == b'\n')
        .next()
        .unwrap_or_default();
    let (status, content) = match (complete, line) {
        (false, _) => (
            "431 Request Header Fields Too Large",
            "request headers too large\n".into(),
        ),
        (true, b"GET /metrics HTTP/1.1\r" | b"GET /metrics HTTP/1.0\r") => match render(database) {
            Ok(body) => ("200 OK", body),
            Err(_) => (
                "503 Service Unavailable",
                "unable to read local observations\n".into(),
            ),
        },
        _ => ("404 Not Found", "not found\n".into()),
    };
    let header = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: text/plain; version=0.0.4; charset=utf-8\r\nContent-Length: {}\r\n\r\n",
        content.len()
    );
    let deadline = Instant::now() + Duration::from_secs(1);
    for mut remaining in [header.as_bytes(), content.as_bytes()] {
        while !remaining.is_empty() {
            let timeout = deadline.saturating_duration_since(Instant::now());
            if timeout.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            stream.set_write_timeout(Some(timeout))?;
            match stream.write(remaining) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(written) => remaining = &remaining[written..],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires loopback TCP sockets"]
    fn loopback_endpoint_serves_committed_metrics_and_rejects_unrelated_routes() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = directory.path().join("history.sqlite3");
        let mut store = Store::open(&path, 16 * 1024 * 1024).unwrap();
        let cycle = store.cycle().unwrap();
        cycle.status(87, 0, 0, 0).unwrap();
        cycle.commit().unwrap();

        let server = Server::start(path, 0).unwrap();
        let request = |path| {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, server.port)).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            write!(stream, "GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
            let mut result = String::new();
            stream.read_to_string(&mut result).unwrap();
            result
        };
        let page = request("/metrics");
        assert!(page.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(page.contains("Content-Type: text/plain; version=0.0.4"));
        let (_, body) = page.split_once("\r\n\r\n").unwrap();
        assert!(
            body.lines()
                .any(|line| line == "oxidedisk_last_poll_timestamp_seconds 87")
        );
        assert!(request("/history").starts_with("HTTP/1.1 404 Not Found"));
    }

    #[test]
    fn exporter_uses_gauges_and_only_numeric_database_ids() {
        let disk = MetricDisk {
            row: 7,
            collection: Some("deferred".into()),
            health: Some("unknown\ninvalid".into()),
            attempted: Some(42),
            values: None,
        };
        let text = format_metrics(&[disk], Some(63));
        assert!(text.contains("disk=\"7\",state=\"unknown\"} 1"));
        assert!(text.contains("oxide") && !text.contains("invalid"));
        assert!(text.contains("oxidedisk_disk_last_collection_timestamp_seconds{disk=\"7\"} 42"));
        assert!(!text.contains("oxidedisk_disk_collection_success{"));
        assert!(!text.contains("oxidedisk_disk_temperature_celsius{"));
        assert!(text.contains("# TYPE oxidedisk_disk_reallocated_sectors gauge"));
    }
}
