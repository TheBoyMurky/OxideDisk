# Changelog

## Unreleased

- Add a Linux CLI for block-device inventory, SMART inspection, and reports.
- Add ATA, NVMe, and SCSI fixture coverage and deterministic health rules.
- Record device capabilities, collection state, and the original smartctl JSON in reports.
- Add workspace checks for formatting, linting, tests, release builds, advisory data, and dependency licenses.
- Add capability-gated device self-test commands, progress, foreground scheduling, and optional operation receipts.
- Add cancellable read-only surface scanning with sector-aligned direct reads and exportable latency maps.
- Add an optional GTK4 desktop inspector with session history, filters, diagnostic controls, and JSON report export.
- Add a systemd-ready monitoring daemon with SQLite history, alert transitions, and durable one-shot test scheduling.
- Add monitoring profiles, standby-aware probes, local desktop notifications, and history, backup, and integrity commands.
- Add opt-in loopback Prometheus metrics, a Node Exporter text command, Grafana panels, and Alertmanager configuration examples.
- Add file-based fio benchmarks and history in the CLI and desktop.
- Add a Polkit-authorized system-bus diagnostics service and private operation audit history.
- Raise the minimum Rust version to 1.89 for the maintained zbus 6 dependency.
