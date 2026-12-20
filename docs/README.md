# OxideDisk documentation

## Recent changes

### Monitoring and history

OxideDisk now polls devices in the background and records inventory, SMART samples, health assessments, and alert transitions in SQLite. The collector reconciles udev events with periodic inventory and follows identifiable disks across `/dev` path changes. Polling is standby-aware by default. Short and extended self-tests can be queued for a future eligible poll. Dispatch requires explicit enablement.

Use `oxidedisk monitor` to run the collector, `oxidedisk history DEVICE` to read health history, or `oxidedisk database backup OUTPUT` to make a consistent backup. The desktop can show persisted history when it can read the monitoring database. See the [monitoring guide](user-guide/monitoring.md).

### Metrics, benchmarks, and authorized diagnostics

- **Metrics.** Enable a Prometheus listener on IPv4 loopback with `oxidedisk monitor --metrics-port 9149`, or use `oxidedisk metrics` for a Node Exporter textfile collection job. The repository includes Grafana and Alertmanager examples. Exports use numeric disk labels. `oxidedisk database inventory` maps those labels to local identities.
- **Benchmarks.** The CLI and GTK app run sequential and random fio reads and writes using an anonymous temporary file on the selected filesystem. Results include throughput, IOPS, latency, and a history for comparisons. A read benchmark initializes its temporary file before timing reads.
- **Authorized diagnostics.** An optional system-bus service uses Polkit for SMART inspection and short, extended, or abort self-test commands. It revalidates the disk attachment and records authorized admissions and results in a private audit database.

See the [enterprise guide](user-guide/enterprise.md) for prerequisites, commands, and deployment options.

### Upgrade notes

- Build with Rust 1.89 or later. Install the distribution's SQLite development package and `pkg-config`. The GTK desktop also requires GTK4 development files.
- The updated collector migrates a Phase 4 monitoring database to schema v2 when it starts. Back up an existing database before updating.
- The metrics listener and privileged system-bus service require explicit setup. The repository supplies systemd units and example configuration files.
- Verification used automated fixtures, an isolated D-Bus session with mock Polkit, a loopback metrics test, and an anonymous RAM-backed fio test file. Live controller validation, physical-disk benchmarking, and distribution packaging are tracked in the [roadmap](../ROADMAP.md).

## Guides

- [CLI reference](user-guide/cli.md)
- [GTK desktop](user-guide/desktop.md)
- [Device diagnostics](user-guide/diagnostics.md)
- [Health classification rules](user-guide/health.md)
- [Monitoring](user-guide/monitoring.md)
- [Enterprise features](user-guide/enterprise.md)
- [Architecture](architecture/overview.md)
- [Threat model](security/threat-model.md)
- [Local monitoring decision](adr/0003-local-monitoring.md)
- [Enterprise interfaces decision](adr/0004-enterprise-boundaries.md)
