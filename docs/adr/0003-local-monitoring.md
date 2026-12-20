# ADR 0003 — Local monitoring and persistent identity

Accepted for Phase 4.

Use rusqlite with the system SQLite library so distribution security updates apply to the deployed engine. The selected 0.37 line builds with the workspace toolchain and the SQLite versions in the Linux baseline. The MIT-licensed adapter uses bound SQL and SQLite's online backup API. The schema requires SQLite 3.37 for strict tables. Use an application ID, transactional migration, private files, and a page budget. See [rusqlite](https://docs.rs/crate/rusqlite/0.37.0) and [SQLite strict tables](https://www.sqlite.org/stricttables.html).

Keep the collector synchronous and admit one probe at a time. A singleton lock prevents two collectors from sharing one database. A bounded udev subprocess supplies rescan hints. Periodic Linux inventory is the authority on attachment state. Stable device identity survives a path change. A fallback identity includes the boot ID, device numbers, and attachment sequence.

A scheduled test moves from queued to dispatching in SQLite before its firmware command is sent. Firmware commands and local transactions cannot commit together. Preserve an ambiguous result as uncertain after interruption. Use a fresh device signature and the shared self-test admission checks on dispatch. Resume observation of accepted jobs from firmware history.

The project uses the system SQLite profile only. CI rejects bundled SQLite features and records a scoped exception for the advisory against the unused bundled copy in libsqlite3-sys. Install current distro SQLite security updates. The Mint 22.3 verification host uses Ubuntu's fixed 3.45.1-1ubuntu2.12 package. See [RustSec's affected-build scope](https://rustsec.org/advisories/RUSTSEC-2026-0459.html) and the [Ubuntu security update](https://ubuntu.com/security/notices/USN-9259-2).
