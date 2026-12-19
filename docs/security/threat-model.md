# Threat model

Assets include disk contents, device identity, diagnostics, and host privileges. The CLI inherits the credentials of the calling user. Phase 2 installs no privileged service, setuid executable, network listener, or Polkit rules.

| Threat | Current controls | Later release gate |
| --- | --- | --- |
| Privilege escalation through tools or configuration | Fixed executable candidates and argument grammar, cleared child environment, no user-configured tools | Verify trusted service filesystem and package ownership |
| Malicious selectors and command injection | Match an exact inventory path or ID, accept only a direct kernel node, validate block type and major/minor against sysfs, never use a shell | Use typed IPC and reject unknown method parameters |
| Unauthorized D-Bus calls | No D-Bus endpoint | Authorize the authenticated sender with Polkit per operation and test allow/deny paths |
| Path substitution and hot-plug | Compare discovered major/minor, sysfs disk sequence and node identity before and after collection, discard inconsistent results | Require an attachment-pinned backend before any mutation |
| Corrupt diagnostic output and denial of service | Bound stdout and stderr, enforce per-command deadlines, validate the JSON envelope, limit concurrent children to one per CLI process | Add service-wide budgets, caller rate limiting, and process containment |
| Dependency supply-chain attacks | Small locked dependency graph and upstream/license review | Gate releases on fresh RustSec and cargo-deny results and generate an SBOM |
| Accidental destruction | Read-only scan descriptor and allowlisted non-captive device self-tests. Critical health requires confirmation. User-data write and benchmark commands are absent | Any future write operation needs a separate threat review and validated mount, RAID, swap, LVM and system-disk exclusions |

Read-only standalone smartctl opens a pathname itself. Before/after checks detect common attachment changes but cannot make that open atomic. A kernel task blocked in uninterruptible I/O can outlive a userspace deadline. Diagnostic JSON can contain serial numbers, WWNs, paths and other local identifiers. Treat reports as sensitive, and review them before sharing.

The surface scanner verifies the opened file descriptor with `BLKGETDISKSEQ` and uses that descriptor for positional reads. It rejects partitions and checks the kernel-reported logical geometry. Read deadlines bound the CLI wait. An uninterruptible kernel I/O operation can continue until the driver returns. Per-device advisory locks coordinate this CLI's scans and self-test dispatch.

Self-test dispatch uses a validated block descriptor, fixed smartctl transport and test arguments, and an inherited descriptor path. smartctl reopens that path. Attachment checks around the command reduce substitution and disconnect risk. Reopen lacks the identity guarantee of issuing the command directly to the original descriptor. Advisory locks coordinate OxideDisk processes that use the same node. Other tools and NVMe namespaces can share controller state. The firmware test command can add load and change diagnostic state. It is distinct from a user-data write command. Operation records are created only when the caller provides a path, with mode 0600 and no overwrite.
