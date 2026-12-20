# CLI reference

| Command | Result |
| --- | --- |
| `list [--all]` | Lists whole disks. With `--all`, includes partitions, loops, RAID and device-mapper volumes. SMART capability remains unknown until a probe. |
| `inspect DEVICE` | Displays inventory, collection status, and health. |
| `health DEVICE` | Displays assessment, evidence and recommended actions. |
| `smart DEVICE` | Displays normalized diagnostic data and available test capabilities. |
| `errors DEVICE` | Displays collected error and self-test logs. |
| `report DEVICE` | Emits the versioned report, including the original smartctl JSON as a string. |
| `test start/status/cancel DEVICE` | Manages supported device self-tests. See the [diagnostics guide](diagnostics.md). |
| `scan DEVICE` | Verifies logical blocks with read-only I/O and emits a scan report. |
| `monitor` | Runs the foreground monitoring collector. |
| `history DEVICE` | Exports persisted health and SMART metrics. |
| `database status/inventory/alerts/audit/check/backup` | Queries and maintains monitoring state. |
| `schedule add/list/cancel` | Manages the durable one-shot self-test queue. |
| `metrics` | Exports Prometheus text from the monitoring database. |
| `benchmark run/history` | Benchmarks a temporary file and queries saved results. |
| `doctor` | Checks system executable paths and sysfs access without SMART collection. |

Use an exact path or identifier from `list`. Support depends on the controller, device, kernel access, and installed smartmontools version. USB bridges may lack passthrough. A device that appears as physical inside a VM may be an emulated device. If the kernel does not expose a disk sequence or the attachment changes during inspection, the CLI rejects the probe. An unavailable collection can indicate permissions, a disconnected device, or a tool error.

Use `--format table`, `--format json`, or `--format csv`. JSON preserves all fields. List CSV has one row per device. Other CSV output has one row per top-level field with a JSON value in the second column. CSV adds a leading apostrophe to text cells that begin with spreadsheet formula prefixes. Report `schema_version` tracks the application schema separately from the smartctl JSON schema.

Device commands accept `--temperature-warning` in degrees Celsius (default 55), `--endurance-warning` as NVMe percentage used (default 90), and `--recommend-professional-recovery` for critical or failed assessments. Values are read per invocation.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success. For `health`, the classification is Healthy. |
| 2 | CLI usage error. |
| 3 | Device selector, environment, data, or process error. For inspection commands other than `health`, also indicates unavailable collection. |
| 10 | `health` classified the device as Warning or Degraded. |
| 11 | `health` classified the device as Critical or Failed. |
| 12 | `health` classified the device as Unknown or Unsupported. Other diagnostic commands use this code for partial or unsupported collection. |

## Native Cargo install

Run `cargo install --locked --path crates/disk-cli` from a checkout. To update, check out the desired release and repeat the install command. Remove a Cargo installation with `cargo uninstall disk-cli`. The standalone CLI creates no database or service configuration. Self-test operation records are optional.

The [monitoring guide](monitoring.md) documents persistence, scheduling, and service configuration.
