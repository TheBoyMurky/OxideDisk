# OxideDisk architecture

OxideDisk provides the `oxidedisk` command-line inspector and the optional `oxidedisk-gtk` desktop application.

```mermaid
flowchart LR
    CLI[disk-cli] --> Service[disk-core inspection service]
    Service --> Inventory[Discovery port]
    Service --> Provider[Diagnostics port]
    Service --> Rules[disk-health rules]
    Inventory --- Linux[disk-discovery]
    Provider --- SMART[disk-smart]
    Linux --> LS[lsblk and sysfs]
    SMART --> SC[smartctl JSON]
    Linux --> Runner[disk-security process runner]
    SMART --> Runner
```

The core owns domain models and the inspection orchestration. The health crate depends on core types; the CLI injects its rule engine into the service. Discovery and diagnostics implement the core ports. The same service can use fixtures without Linux block devices. The CLI runs synchronously with one subprocess at a time. A future daemon can call the same ports with bounded asynchronous workers and independent per-device operation admission.

Discovery uses explicit lsblk JSON columns for block topology and filesystem metadata. It classifies logical and virtual devices separately. WWN and model/serial are identity candidates. Colliding candidates are downgraded to kernel-path identifiers for the current inventory. Kernel-path identifiers are ephemeral, and USB bridges can misreport identity. A storage adapter must reconcile aliases and exclude uncertain matches before linking persistent records. Linux disk sequence numbers identify an attachment instance and do not serve as persistent IDs.

smartctl owns protocol probing and drive database quirks. Preserve the original JSON string in a report and normalize only documented fields. Use a read-only, fixed command grammar. Run it as the invoking user and return explicit capability and collection states for missing access, unsupported protocols, and partial data.

Phase 2 adds operation and report ports. Phase 4 adds storage and scheduling ports when schema and retention behavior have concrete callers. Phase 3 and later use the future IPC layer for authorized operations. The GUI runs unprivileged. Daemon and GUI dependencies are deferred to their milestones.

```mermaid
flowchart LR
    subgraph Client[Unprivileged session]
        GUI[GTK client]
        CLI[CLI]
    end
    CLI --> Local[Local read-only inspection]
    GUI -. future system bus .-> Service
    CLI -. future system bus .-> Service
    subgraph Host[Privileged service boundary - future]
        Service[Narrow typed methods]
        Service --> Policy[Polkit check of D-Bus caller]
        Policy --> Worker[Device identity validation and bounded worker]
        Worker --> Tools[Fixed diagnostic commands]
    end
```

References [lsblk manual](https://man.archlinux.org/man/lsblk.8.en), [smartctl manual](https://github.com/smartmontools/smartmontools/blob/main/src/smartctl.8.in).

## Phase 2 diagnostics

`disk-diagnostics` owns self-test admission and scan reporting. The scan uses a port for positional reads. The Linux implementation opens one read-only direct I/O descriptor and validates its block geometry and attachment sequence. A bounded worker handles one read at a time. The caller retains cancellation and deadline control and only consumes status and latency. Sector contents stay private to the worker.

Self-test commands use a fixed grammar in `disk-security`. Read a fresh SMART snapshot under the device's advisory lock to derive protocol, supported tests and current execution state. Revalidate the device and supply smartctl with the inherited block descriptor path. The daemon's future IPC boundary has no dependency on terminal output. Delayed starts and wait mode currently run in the CLI. Firmware retains its own history. Optional JSON Lines receipts make command transitions inspectable after the CLI exits.

```mermaid
flowchart LR
    CLI[disk-cli] --> DIAG[disk-diagnostics]
    DIAG --> POL[Self-test admission]
    CLI --> SMART[disk-smart structured probe]
    POL --> RUN[disk-security fixed test dispatch]
    DIAG --> SCAN[ReadBackend port]
    SCAN --> FD[Verified read-only descriptor]
    DIAG --> REPORT[Logical LBA map and operation results]
```

## Phase 3 desktop

`disk-gui` adds the GTK4 inspector behind the `desktop` Cargo feature. Headless builds retain the CLI and GUI service tests without linking GTK. The GUI service checks sidebar attachment identity against a fresh inventory and injects the same diagnostic providers and health assessor as the CLI. Both frontends use the same self-test preparation, capability checks, and fixed-command dispatch. The GUI uses the same read-only scan backend with an atomic progress and cancellation channel.

The window admits one foreground job at a time. Worker replies update widgets on the GLib main context. Selection is disabled while a job is active so its result remains tied to the selected device. Session history is bounded and never associates a kernel-only identifier with a different attachment. The GTK process rejects root credentials and uses the caller's permissions. D-Bus and Polkit integration is a later service milestone.

References [gtk-rs library and thread model](https://gtk-rs.org/gtk4-rs/stable/latest/docs/gtk4/).
