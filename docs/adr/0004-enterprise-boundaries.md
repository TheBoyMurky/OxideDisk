# ADR 0004 — Separate enterprise interfaces

Accepted for Phase 5.

Collect Prometheus metrics from committed SQLite observations. Expose text through a CLI command or an opt-in IPv4 loopback listener. Metrics use opaque IDs allocated within the local database. Allow an authorized local operator to map those IDs with the client inventory command. Use gauges for drive measurements that can reset. Delegate webhook routing and resolved notifications to Alertmanager.

Require a filesystem directory for fio. Pass a private anonymous regular-file descriptor to the subprocess and admit only the four fixed workloads. Seed read workloads before measuring them. Restrict the run to the configured file region and preserve the existing filesystem contents. Record test parameters with results to support comparisons.

Use a separate system-bus service for authorized SMART inspection and short, extended, or abort self-test commands. Check Polkit against the authenticated caller's unique bus name. Validate inventory and disk sequence again before dispatch. Keep temporary files, surface scans, and benchmarks out of this privileged process. Record admission and result in the private audit database. Use zbus 6 and Rust 1.89 or later to keep the D-Bus wire stack maintained. See [the zbus documentation](https://docs.rs/zbus/latest/zbus/) and [the RustSec migration advisory](https://rustsec.org/advisories/RUSTSEC-2026-0370).
