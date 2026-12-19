# Phase 1 health rules

Evaluate the most severe current finding. Unknown and Unsupported describe collection coverage and do not override an observed adverse finding. Healthy means the available diagnostic data had no matching adverse conditions and included protocol-specific telemetry and an explicit positive overall status. A healthy disk can fail unexpectedly.

| Rule | Evidence | Classification |
| --- | --- | --- |
| overall_failed | SMART failure or smartctl bit 3, without a decoded NVMe critical-warning bitfield | Failed |
| pending | Positive ATA 197 with the recognized name | Critical |
| uncorrectable | Positive ATA 198 with the recognized name | Critical |
| nvme_warning | Nonzero NVMe critical-warning bitfield | Critical |
| self_test_failed | Newest completed self-test failed | Degraded; Critical for recurrent failures |
| prefail_threshold | smartctl bit 4 | Critical |
| reallocated | Positive ATA 5 with the recognized name | Degraded |
| crc | Positive ATA 199 with the recognized name | Warning |
| spin_retry | Positive ATA 10 with the recognized name | Warning |
| error_log | Nonzero lifetime error log count or ATA smartctl bit 6 | Warning |
| media_errors | Positive NVMe media or data integrity error count | Degraded |
| scsi_uncorrected | Positive SCSI uncorrected error count | Degraded |
| historical_threshold | smartctl bit 5 | Warning |
| historical_self_test | smartctl bit 7 without a decoded failure | Warning |
| temperature | Current temperature at or above configured threshold | Warning |
| endurance | NVMe percentage used at or above configured threshold | Warning; Degraded at 100% or more |

ATA rules match protocol, ID, and known attribute name. Unrecognized raw counters remain visible without inferred units. Seagate HDD read and seek error attributes use vendor encodings that are not interpreted as counts. Aborted and interrupted tests are tracked separately from failures. Logs without timestamps are historical evidence. Use CLI policy options to set temperature and endurance thresholds and opt into a professional-recovery recommendation. Device-specific endurance interpretation currently covers the NVMe percentage-used field.

Schema references [ATA](https://github.com/smartmontools/smartmontools/blob/main/src/ataprint.cpp), [NVMe](https://github.com/smartmontools/smartmontools/blob/main/src/nvmeprint.cpp), [SCSI](https://github.com/smartmontools/smartmontools/blob/main/src/scsiprint.cpp).
