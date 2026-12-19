# Device diagnostics

Select a whole disk from `oxidedisk list`. The examples use `/dev/sdb`. Replace it with the path or identifier for your disk. The CLI inherits your account's device permissions.

## Self-tests

```bash
oxidedisk test status /dev/sdb
oxidedisk test start /dev/sdb --type short --wait
oxidedisk test start /dev/sdb --type extended --delay-seconds 600 --record test.jsonl
oxidedisk test start /dev/sdb --type selective --range 4096-8191
oxidedisk test cancel /dev/sdb
```

| Backend | Supported operations |
| --- | --- |
| ATA and supported SAT bridges | Short, extended, conveyance, selective and immediate offline when advertised by the drive. Cancellation requires a confirmed abortable test. |
| Native NVMe | Short, extended and cancellation when the controller reports suitable capabilities and test state. |
| SCSI/SAS | Firmware test history when smartmontools reports it. Command dispatch remains pending capability and hardware validation. |
| Other bridges and virtual devices | Consult `test status`. An absent or unknown capability prevents test dispatch. |

The CLI refuses to start a test when it cannot verify an idle device. A critical or failed assessment requires `--confirm-critical`. Back up important data before a prolonged test on an unhealthy drive. Use an inclusive LBA range for selective tests. OxideDisk disables the optional scan outside that range.

`test status` reads capabilities, device-reported durations, completion percentage, and retained firmware history. For ATA, OxideDisk subtracts the reported remaining percentage from 100. For NVMe, it uses the reported completed percentage. A start or abort receipt records command acceptance, and a later status read can confirm the result. The wait command prints a completion outcome only when it observes fresh history. Ctrl+C cancels a delayed start or stops the local wait. Use `test cancel` to request an abort of the device test.

Delayed starts require a running CLI. `--record` creates a new mode-0600 JSON Lines file with scheduled, dispatch, and result events when applicable. A stale dispatch event can indicate an interrupted command with an uncertain result. Check current status before retrying. Operation records do not resume schedules. Firmware history retention depends on the device. Polling can interrupt ATA immediate offline diagnostics. Leave sufficient time for the drive's offline completion estimate before querying it. The CLI disables `--wait` for offline requests.

## Read-only surface scan

```bash
oxidedisk scan /dev/sdb --read-only --start-lba 0 --sector-count 262144
oxidedisk scan /dev/sdb --block-size 1048576 --format json > scan.json
```

Scanning uses sequential direct reads. The disk must expose its logical sector size and attachment sequence. Choose a block size up to 8 MiB that is divisible by the logical sector size. The default block size is 1 MiB. With no range arguments, the scan covers the whole disk. Direct I/O requires kernel and device support. The CLI checks SMART health before scanning, requires `--confirm-critical` for a Critical or Failed assessment, and reports when the health probe is unavailable.

| Color | Marker | Meaning |
| --- | --- | --- |
| Green | `.` | Read successfully |
| Yellow | `s` | Read took at least `--slow-ms`, 50 ms by default |
| Orange | `D` | Read took at least `--severe-ms`, 250 ms by default |
| Red | `X` | A read failed within the range |
| Gray | `-` | The range is untested |

The map represents logical block addresses. Each cell summarizes the worst completed read in its LBA range. A partially scanned cell reports its attempted and readable sector counts in JSON and CSV. Reported first and last failure addresses bound failed read requests. A large request can cover both readable and unreadable sectors. Select a one-sector block size to report failures at single-sector resolution.

Ctrl+C requests cancellation and returns a partial map. Use `--read-timeout-seconds` and `--timeout-seconds` to set deadlines. The CLI stops new reads immediately after observing a deadline or cancellation. An in-flight kernel read can remain pending until the kernel or device returns. A timeout or disconnect does not count as a confirmed media failure.

## Diagnostic exit codes

| Code | Meaning |
| --- | --- |
| 0 | Completed scan without failed reads, successful waited self-test, or start/abort command accepted. |
| 3 | Device, command, I/O, or environment error. |
| 11 | Scan completed with failed reads or the waited self-test reported a failure. |
| 12 | Partial or unsupported status, or an aborted, interrupted, or unconfirmed waited outcome. |
| 124 | Scan or wait timed out. |
| 130 | Scan, delayed start, or local wait cancelled. |

References [Linux block ioctl definitions](https://github.com/torvalds/linux/blob/master/include/uapi/linux/fs.h) and [smartctl command reference](https://github.com/smartmontools/smartmontools/blob/main/src/smartctl.8.in).
