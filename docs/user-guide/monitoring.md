# Monitoring

Build with a system SQLite development package and `pkg-config`. OxideDisk needs SQLite 3.37 or later for the monitoring schema. On Mint, Ubuntu, and Debian, use `libsqlite3-dev`. Fedora provides `sqlite-devel`. Arch includes development files in `sqlite`. Keep the system SQLite package current for your distribution. On Mint 22.3 and Ubuntu 24.04, install `libsqlite3-0` version `3.45.1-1ubuntu2.12` or newer for the SQLite update referenced by the project dependency audit. [Ubuntu SQLite security update](https://ubuntu.com/security/notices/USN-9259-2)

```bash
cargo build --locked --release -p disk-daemon -p disk-cli
target/release/oxidedisk monitor --profile desktop --json-logs
target/release/oxidedisk database status --format json
target/release/oxidedisk list
target/release/oxidedisk history /dev/sdb --limit 20 --format csv
target/release/oxidedisk database alerts --format json
target/release/oxidedisk database check
```

Replace `/dev/sdb` with an inventory path or persistent identity. Path lookups resolve currently connected devices. Use a stable identity to retrieve history after disconnection or a device-name change. A disk with an ambiguous identity uses a boot- and attachment-scoped key.

Without `--database`, the collector uses `$XDG_STATE_HOME/oxidedisk/history.sqlite3` or `$HOME/.local/state/oxidedisk/history.sqlite3`. The database and its immediate parent must be private and owned by the caller. Use an absolute path for an alternate database. One collector can run per database. Readers and schedule writers use SQLite transactions. The desktop charts include local monitoring data after the next inspection when the desktop can read the same database.

## Polling policy

| Profile | Default interval |
| --- | ---: |
| Desktop | 300 s |
| Laptop | 900 s |
| NAS | 300 s |
| Server | 120 s |
| Low power | 1800 s |

Use `--config` with a JSON file based on [monitor.example.json](../../config/monitor.example.json). Command-line profile and interval override the file. Flags enable disk wake-up, desktop notifications, and scheduled test dispatch. The default power policy omits filesystem probing, uses smartctl's power check for native ATA/SATA, and defers rotational devices on other transports when their power state cannot be verified. Firmware and kernel transport behavior can still affect power state. A deferred sample is distinct from a collection failure. Use `--wake-disks` to opt into general SMART probing. [smartctl power policy](https://manpages.ubuntu.com/manpages/noble/man8/smartctl.8.html)

Udev events request an inventory refresh. Periodic discovery remains the fallback if the event stream ends. Probes run sequentially and have individual deadlines. `SIGINT` and `SIGTERM` stop admission of new operations. A subprocess already running can take until its deadline to finish.

Configuration accepts polling intervals of 5 to 86,400 seconds, retention of 1 to 3,650 days, 1 to 100,000 samples per drive, 16 to 65,536 MiB for SQLite, and a cooldown of up to seven days. Retention prunes by age, sample count, and the database page budget. SQLite's transient rollback journal and backup files use additional disk space. Raw tool output is excluded from monitoring reports by default. Set `preserve_raw` to retain it when needed for diagnosis.

## Alerts and scheduled tests

Journald receives raised and recovered events from the system service. The database stores each transition and suppresses duplicates using the configured cooldown. Deferred or missing measurements leave existing conditions unchanged. Growth alerts recover when the counter stops increasing. A recovered growth alert describes a stopped increase. Current sector counts and overall health remain independently visible. Desktop delivery is optional with `--desktop-notifications`, a regular user, `notify-send`, and a local session bus. At most eight desktop notices are sent per poll. All transitions remain in history.

```bash
target/release/oxidedisk schedule add /dev/sdb --type short --delay 600
target/release/oxidedisk schedule list --format json
target/release/oxidedisk schedule cancel 1
```

The disk must already exist in monitoring inventory and expose a persistent identity. Permit execution with `--allow-scheduled-tests` or the equivalent configuration field. The daemon dispatches due jobs on an eligible poll after revalidating the disk's identity, health, test capabilities, and power state. Unstarted jobs expire a day after their due time. A queued job can be cancelled by its row ID. For an active hardware test, use `oxidedisk test cancel`. The schedule tracks firmware history and records uncertain dispatches across a restart. It never retries a command whose dispatch result was lost. An unconfirmed completion expires as uncertain after 24 hours.

## Systemd

Install `oxidediskd` and `oxidedisk` into `/usr/bin` if using the supplied unit as written. Package maintainers may adjust the paths. To enable the provided unit explicitly:

```bash
sudo install -m 0644 packaging/systemd/oxidedisk.service /etc/systemd/system/oxidedisk.service
sudo systemctl daemon-reload
sudo systemctl enable --now oxidedisk.service
journalctl -u oxidedisk.service
sudo oxidedisk database status --database /var/lib/oxidedisk/history.sqlite3
```

The service uses a private state directory and requires host storage privileges for SMART commands. It has no socket listener. Review device permissions and systemd restrictions if a controller does not allow collection. Use `systemctl edit oxidedisk.service` to point it at an administrator-owned configuration file or enable scheduled testing. Use `systemctl disable --now oxidedisk.service` to stop automatic collection. The database is kept when the service is stopped.

## Backup

Use a new absolute path in a mode-0700 directory owned by the calling user. SQLite's online backup API provides a consistent copy while collection is running.

```bash
oxidedisk database backup "$XDG_STATE_HOME/oxidedisk/backup.sqlite3"
oxidedisk database check --database "$XDG_STATE_HOME/oxidedisk/backup.sqlite3"
```

If `XDG_STATE_HOME` is unset, substitute `$HOME/.local/state` in the examples. Reports and backup files may contain device identifiers.
