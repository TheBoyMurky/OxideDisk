# GTK4 desktop application

Run the desktop application from a regular Linux session. The application rejects effective UID 0. Device permissions determine which SMART and diagnostic operations your account can use.

Install GTK4 4.6 or newer with the development files. On Mint, Ubuntu, and Debian, `libgtk-4-dev` pulls in the Graphene development package. Fedora provides `gtk4-devel` and Arch provides `gtk4`. [GTK installation guide](https://www.gtk.org/docs/installations/linux/)

On Mint, Ubuntu, and Debian, install the build dependencies and check that both libraries are visible to Cargo's build scripts.

```bash
sudo apt install pkg-config libgtk-4-dev libsqlite3-dev
pkg-config --modversion gtk4 graphene-gobject-1.0
```

If either package is missing from the `pkg-config` output, check the development package installation. For a custom installation, set `PKG_CONFIG_PATH` to include the directories containing `gtk4.pc` and `graphene-gobject-1.0.pc`.

```bash
cargo build --locked --release -p disk-gui --features desktop
target/release/oxidedisk-gtk
```

Select a disk in the sidebar, then click **Inspect** or press F5. Selection displays inventory without starting SMART collection. An explicit inspection collects health, error logs, and test history for the selected disk. Inspection and diagnostic jobs run outside GTK's main thread.

| View | Available functions |
| --- | --- |
| Dashboard | Health, confidence, temperature, capacity, filesystem usage when attributable, and recommendations |
| Device information | Attachment and sector details, direct partitions, mount points, and per-filesystem usage where reported |
| SMART attributes | Search by name or ID, sort, filter by severity, compare with the previous sample, and select a row for its interpretation |
| Error logs | Structured ATA, NVMe, or SCSI error tables when available |
| Self-tests | Capability-gated controls, progress, and firmware history. Click Inspect to refresh an existing test. The desktop polls observed tests it starts or cancels until completion or until start cannot be confirmed. |
| Surface analysis | Read-only scans with a selected LBA range and block size, progress, cancellation, and a logical block map |
| History | Charts for temperature, sectors, power-on hours, and NVMe endurance, using samples from the desktop session and a readable local monitoring database |
| Alerts | Findings and diagnostic messages from the selected device's latest inspection |
| Benchmark | Choose a filesystem directory, run a temporary-file workload, and compare saved results |
| Reports | Export a versioned inspection or surface scan report as JSON |
| Settings | Session theme, temperature threshold, and endurance threshold |

Theme choices are System, Light, and Dark. The desktop uses the session locale for user-interface labels. Set `OXIDEDISK_LANG=pt_BR` for Brazilian Portuguese or `OXIDEDISK_LANG=en` for English. Device output, protocol names, and low-level diagnostic messages can appear in their source language.

Only the latest surface report for the selected device is retained in the window. Export it before changing devices if you want to keep it. The charts hold up to 120 samples per device for up to 32 devices during the session. Filesystem usage for multiple partitions is displayed individually to avoid counting layered volumes more than once. Set `OXIDEDISK_HISTORY_DB` to read an alternate database your account owns. The system service keeps its database private. See the [enterprise guide](enterprise.md) for benchmark requirements and optional Polkit-authorized diagnostics.

The scan and test controls share the standalone diagnostic backends and limits. See [Device diagnostics](diagnostics.md) for test capabilities, deadline behavior, and hardware limitations.
