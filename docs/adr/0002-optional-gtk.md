# ADR 0002 — Optional native desktop

Accepted for Phase 3.

Use gtk-rs GTK4 bindings in a feature-gated binary. The default workspace build stays useful on servers and CI environments without GTK system libraries. GTK4 4.6 is the API baseline. The 0.10 gtk-rs line fit the initial workspace Rust 1.85 baseline in the locked graph and publishes MIT-licensed bindings. GTK and its native dependencies are installed through distribution packages.

Use native GTK navigation, controls, accessibility properties, and theme colors. Apply the OxideDisk layout and visual identity with scoped CSS. Prepare the English and Brazilian Portuguese catalog in the GUI crate. Keep source protocol output intact when it is displayed or exported.

Perform blocking diagnostic calls on one desktop worker job at a time, return typed responses to the GLib loop, and keep the CLI without a desktop dependency. This limits concurrent work and keeps GUI state separate from device state. Persistent settings and background operations are deferred to the daemon architecture.

References [gtk-rs 0.10](https://docs.rs/crate/gtk4/0.10.3) and [GTK Linux packages](https://www.gtk.org/docs/installations/linux/).
