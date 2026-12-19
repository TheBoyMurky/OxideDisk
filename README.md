# OxideDisk

OxideDisk is a Linux storage health inspection and monitoring project. The project includes a standalone Rust CLI and an optional GTK4 desktop inspector. Both expose inventory, explainable SMART health, supported device self-tests, read-only surface scans, and reports. See [ROADMAP.md](ROADMAP.md) for milestone status.

## Build and run

Use a stable Rust toolchain with Cargo. Install util-linux (`lsblk`) and smartmontools (`smartctl`) with your distribution's package manager.

```bash
cargo build --locked --release -p disk-cli
target/release/oxidedisk doctor
target/release/oxidedisk list
target/release/oxidedisk list --all --format json
```

Select a device path or ID from `list`. The diagnostic examples assume that `/dev/sdb` is the selected device.

```bash
target/release/oxidedisk inspect /dev/sdb
target/release/oxidedisk health /dev/sdb --format json
target/release/oxidedisk smart /dev/sdb
target/release/oxidedisk errors /dev/sdb
target/release/oxidedisk report /dev/sdb --format json
```

The CLI inherits the caller's credentials. Storage permissions may allow inventory and prevent SMART collection. Use `doctor` to check dependency paths and sysfs. Reading SMART data may wake a sleeping disk. Diagnostic reports can contain serial numbers and device identifiers.

Install the GTK4 development package before building the desktop with `cargo build --locked --release -p disk-gui --features desktop`. The [desktop guide](docs/user-guide/desktop.md) includes package names and a `pkg-config` check.

See the [diagnostics guide](docs/user-guide/diagnostics.md), [CLI reference](docs/user-guide/cli.md), [health rules](docs/user-guide/health.md), [architecture](docs/architecture/overview.md), [threat model](docs/security/threat-model.md) and [contribution guide](CONTRIBUTING.md).

Licensed under [GNU GPL v3](LICENSE). See the [dependency and license decision](docs/adr/0001-linux-adapters-and-license.md).
