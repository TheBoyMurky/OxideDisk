# OxideDisk roadmap

| Phase | Status | Acceptance criteria |
| --- | --- | --- |
| 0. Architecture | Complete | Inspect repository and dependencies. Document component boundaries, GPLv3 decision, health criteria, and threat model before implementation. |
| 1. Core MVP | Complete | Build and run the standalone CLI. List and classify devices; resolve stable IDs when available. Parse ATA, NVMe and SCSI JSON; expose incomplete and unsupported acquisition; preserve raw reports. The 1 TB regression returns Critical with SMART PASSED. Run fixture tests without disk access. |
| 2. Diagnostics | CLI complete | Expose supported self-tests, scheduling and history, account for cancellation, preserve first-error LBAs, and implement a cancellable read-only surface scan aligned to logical sector size. |
| 3. Desktop | Complete | Implement GTK4 inspection and diagnostic views with accessible keyboard navigation, background work, and English and Brazilian Portuguese strings. |
| 4. Monitoring | Complete | Add SQLite migrations and retention, attachment tracking with udev, configurable polling, alerts and recovery, and systemd lifecycle. Verify persistence across path changes. |
| 5. Enterprise | Complete | Add authorized D-Bus operations, local opt-in Prometheus metrics, alert integrations, audit history, and fio benchmarks confined to owned temporary files. |
| 6. Release | Planned | Verify distro builds, hardware capabilities, security, and performance; publish packages, SBOMs, checksums and user documentation. |

## Local baseline

Linux Mint 22.3 has Rust, util-linux 2.39.3, smartmontools 7.4, udev, badblocks, and SQLite 3.45.1. GTK4 development metadata, nvme-cli, fio, cargo-audit, and cargo-deny were absent during inspection. These findings describe the development environment. The planned distribution matrix still needs verification.

Initial hardware risks include USB bridge identity collisions, drive-specific attribute formats, incomplete SCSI and NVMe schemas, and attachment changes during a probe. Monitoring may wake a disk; power policy and its protocol-specific limits belong to Phase 4. Recent-event and trend rules require timestamped history.

## Phase 1 verification

Formatting, Clippy with warnings denied, 10 automated tests, and the locked release build passed. cargo-audit reported no vulnerabilities, and cargo-deny passed its advisory, bans, licenses, and sources checks. The release binary passed inventory, CSV parsing, doctor, and invalid-selector smoke checks on Linux Mint. SMART diagnostic behavior was verified against fixtures, including all 256 exit masks and the SMART PASSED 1 TB HDD regression. The verification run performed no live SMART probes or disk writes.

Current limitations include adapter-specific USB behavior, drive identity ambiguity behind some controllers, and incomplete coverage of vendor-specific raw fields. The CLI compares attachment identity around a pathname-based probe. Persistence, background monitoring, the GUI, and distribution packages are subsequent milestones. Compatibility across the target distributions and live hardware combinations still needs verification.


## Phase 2 implementation

The CLI can start, observe, and cancel supported ATA/SAT and NVMe firmware tests. Delayed starts and completion waits run in the client. The device retains its own history, and callers can opt into a private JSON Lines operation record. Phase 4 adds durable schedule execution and monitoring notifications. SCSI/SAS remains history-only for self-tests pending capability and hardware validation.

Surface scans use read-only direct I/O and the logical sector size of the opened attachment. Reports preserve deadlines, cancellation, failed ranges, and latency and coverage per map cell. The desktop visualization remains part of Phase 3. Live diagnostic verification remains opt-in on designated hardware.

Phase 2 verification passed formatting, strict Clippy, 19 automated tests, the locked release build, cargo-audit and cargo-deny. The release CLI displayed the new command help and rejected reversed selective ranges, unsafe offline polling, and inverted scan latency thresholds before device access. Mock scans covered 4096-byte sectors, latency classes, failed request ranges, cancellation and timeout. The installed smartctl 7.4 accepted the selective command syntax in version mode. No live self-tests or surface scans were run.


## Phase 3 implementation

The optional GTK4 desktop shares discovery, SMART parsing, health evaluation, self-test admission and scan services with the CLI. It provides device details, a health dashboard, sortable and filterable SMART attributes, error logs, self-test controls, an LBA scan map, session history, inspection alerts, settings, and JSON export. The GUI refuses root execution. Desktop builds use the optional Cargo feature and have their own CI job.

Formatting, strict Clippy, 22 ordinary tests, and the GTK fixture test under Xvfb passed. The release workspace build included the GTK binary. The inventory smoke check on Mint also verified filesystem usage fields. RustSec and all cargo-deny checks passed. cargo-deny warned about multiple transitive versions of syn, windows-link, and windows-sys. No physical device diagnostics ran during this milestone.

The desktop keeps history and preferences for the current session. Phase 4 adds alert delivery, persistent monitoring history, and daemon integration. Benchmark controls and performance history depend on Phase 5.


## Phase 4 implementation

OxideDisk includes a sequential, standby-aware collector, udev reconciliation, persistent SQLite inventory and health samples, deduplicated alerts and recoveries, durable one-shot test scheduling, and a hardened systemd unit. Journald records alert transitions, and desktop delivery is opt-in. The CLI exports history and alerts, verifies databases, and creates consistent backups. The GTK history charts can read persisted measurements available to the current user.

Verification passed formatting, strict Clippy, the desktop-enabled release build, 28 ordinary tests, and one GTK virtual-display test. Fixture and CLI verification covered identity across device-path changes, standby deferrals, cooldown and recovery, private state files, interrupted scheduling, backup integrity, and CSV export. systemd-analyze verified the unit with its executable path set to the release binary. No service was installed or started and no physical-disk diagnostics were run.

The dependency audit and license checks passed with a scoped exception for the unused bundled SQLite copy and a version-specific Zlib license allowance. CI checks that the bundled SQLite features stay disabled. The verification host links Ubuntu's patched system SQLite package. Controller-specific privilege validation and deployment testing remain release gates.


## Phase 5 implementation

The collector can expose its stored health data on an opt-in IPv4 loopback endpoint. The CLI also emits Prometheus text for Node Exporter. Metrics labels use database-local numeric identifiers that are not reused after retirement. The local inventory command provides a mapping. Prometheus alert rules, an Alertmanager receiver example, and a Grafana dashboard live under `config/`.

The CLI and desktop run sequential or random fio workloads in a caller-selected filesystem. Each test uses an anonymous temporary regular file. The report includes IOPS, throughput, total latency, percentiles, and temperature when available. SQLite keeps benchmark history. Schema version 2 migrates monitoring history in place and adds private audit records for privileged operations.

A separate system-bus service authorizes inspection and supported self-test operations with Polkit. It binds authorization to the actual sender and revalidates the device attachment before dispatch. The maintained zbus 6 line raises the workspace minimum to Rust 1.89. Both the service and the metrics listener require explicit setup.

Verification passed strict Clippy, formatting, 34 workspace tests, isolated D-Bus, loopback metrics, and GTK tests, and the desktop-enabled release build. systemd-analyze verified both unit files using the built binaries. The prior four-workload fio smoke test used an anonymous RAM-backed file. The repository's end-to-end fio test remains opt-in and runs in CI with distro fio installed. Audit and dependency license checks passed with the documented system-SQLite exception.

No services were installed or started on the host. Physical-disk performance, running the privileged service on a real system bus, and distribution packaging remain Phase 6 verification work.
