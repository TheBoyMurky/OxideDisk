# Contributing to OxideDisk

Build with stable Rust. Run the workspace checks before submitting a change.

```bash
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo audit
cargo deny check
```

Use synthetic or sanitized smartctl JSON for regression tests. Remove real serials, WWNs, host paths, and identifying firmware data where appropriate. Test cases must run without physical disks. Keep storage actions outside the general test suite.

Update [ROADMAP.md](ROADMAP.md) and the architecture documentation when a milestone or component boundary changes. Document the smartmontools schema version and the source of a vendor attribute rule.

For desktop work, install the GTK4 development package and use a display or Xvfb.

```bash
cargo clippy --locked -p disk-gui --all-targets --features desktop -- -D warnings
cargo test --locked -p disk-gui --features desktop
xvfb-run -a cargo test --locked -p disk-gui --features desktop --bin oxidedisk-gtk -- --ignored
```
