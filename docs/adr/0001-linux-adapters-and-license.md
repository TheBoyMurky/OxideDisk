# ADR 0001 — Linux adapters and licensing

Accepted for Phase 1.

Use smartmontools instead of implementing storage protocol ioctls. Direct ATA, SCSI and NVMe libraries would require equivalent bridge quirks and a drive database. Use lsblk and sysfs for discovery. A future hot-plug adapter will subscribe to udev and reconcile events against fresh snapshots. Add nvme-cli only if a required feature lacks a verified smartctl backend.

Use Clap, Serde and serde_json for typed CLI arguments and JSON. Their upstream projects are established and publish permissively licensed releases. libc supplies the small Linux binding needed for nonblocking child pipes. Keep dependencies locked, inspect license metadata, and run advisory and license checks before release. A local metadata check does not replace an advisory scan. See [Clap](https://github.com/clap-rs/clap), [Serde](https://github.com/serde-rs/serde), [serde_json](https://github.com/serde-rs/json), [libc](https://github.com/rust-lang/libc), and [RustSec](https://github.com/RustSec/advisory-db).

Recommend retaining the repository's GPLv3 license and use GPL-3.0-only metadata for this implementation. GPLv3 preserves recipient rights and requires corresponding source on distribution under its conditions. A permissive license such as MIT or Apache-2.0 would allow proprietary distribution of modified code, which may ease adoption. Changing the existing license would require rights-holder agreement. Keep the existing license text.
