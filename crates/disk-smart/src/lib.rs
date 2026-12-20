use disk_core::{
    Attribute, AttributeMeaning, Collection, Device, DeviceKind, Diagnostics, Error, Protocol,
    SelfTest, Snapshot, Support, TestCapabilities, TestOutcome,
};
use serde_json::Value;

pub struct Smartctl;

impl Diagnostics for Smartctl {
    fn collect(&self, device: &Device) -> Result<Snapshot, Error> {
        if !matches!(device.kind, DeviceKind::Physical | DeviceKind::UnknownDisk) {
            return Ok(Snapshot::empty(
                Collection::Unsupported,
                Support::Unsupported,
            ));
        }
        let result = disk_security::smart_snapshot(device)?;
        let raw =
            String::from_utf8(result.stdout).map_err(|e| Error::InvalidData(e.to_string()))?;
        parse(raw, result.status)
    }
}

fn number(value: &Value, field: &str) -> Option<u64> {
    value.get(field)?.as_u64()
}
fn small(value: &Value, field: &str) -> Option<u8> {
    number(value, field)?.try_into().ok()
}
fn array(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}
fn object(value: &Value) -> Option<Value> {
    value.is_object().then(|| value.clone())
}

/// Parse smartctl JSON format 1. Minor versions may add fields.
pub fn parse(raw: String, status: u8) -> Result<Snapshot, Error> {
    let data: Value = serde_json::from_str(&raw)?;
    if data
        .pointer("/json_format_version/0")
        .and_then(Value::as_u64)
        != Some(1)
        || small(&data["smartctl"], "exit_status") != Some(status)
    {
        return Err(Error::InvalidData(
            "missing or inconsistent smartctl JSON envelope".into(),
        ));
    }

    let protocol = match data.pointer("/device/protocol").and_then(Value::as_str) {
        Some("ATA" | "ATA+SCSI") => Protocol::Ata,
        Some("NVMe") => Protocol::Nvme,
        Some("SCSI") => Protocol::Scsi,
        _ => Protocol::Unknown,
    };
    let messages: Vec<_> = array(&data["smartctl"]["messages"])
        .filter_map(|message| message["string"].as_str().map(str::to_owned))
        .collect();
    let explicit_unsupported = data["smart_support"]["available"].as_bool() == Some(false)
        || messages.iter().any(|message| {
            let reason = message
                .split_once(": ")
                .map_or(message.as_str(), |(_, reason)| reason);
            reason.starts_with("Unknown USB bridge") || reason.starts_with("Unsupported USB bridge")
        });
    let status_passed = data["smart_status"]["passed"].as_bool();
    let nvme = &data["nvme_smart_health_information_log"];
    let ata = &data["ata_smart_attributes"]["table"];
    let scsi = &data["scsi_error_counter_log"];
    let overall_passed = if status & 0x03 == 0 {
        status_passed
    } else {
        None
    };
    let protocol_evidence = match protocol {
        Protocol::Ata => {
            array(ata).any(|row| small(row, "id").is_some() && row["name"].is_string())
        }
        Protocol::Nvme => ["critical_warning", "percentage_used", "media_errors"]
            .iter()
            .any(|field| number(nvme, field).is_some()),
        Protocol::Scsi => {
            scsi.as_object()
                .is_some_and(|counters| !counters.is_empty())
                || data["temperature"]["current"].is_i64()
                || data["scsi_grown_defect_list"].is_u64()
        }
        Protocol::Unknown => false,
    };
    let reported_failure = status & 3 == 0 && status & 8 != 0;
    let evidence = overall_passed.is_some() || protocol_evidence || reported_failure;
    let (collection, support) = if explicit_unsupported && !evidence {
        (Collection::Unsupported, Support::Unsupported)
    } else if status & 3 != 0 || !evidence {
        (Collection::Unavailable, Support::Unknown)
    } else if status & 4 != 0 || !protocol_evidence || overall_passed.is_none() {
        (Collection::Partial, Support::Partial)
    } else {
        (Collection::Complete, Support::Supported)
    };

    let mut snapshot = Snapshot::empty(collection, support);
    snapshot.exit_mask = Some(status);
    snapshot.protocol = protocol;
    snapshot.smartctl_device_type = data["device"]["type"].as_str().map(str::to_owned);
    snapshot.messages = messages;
    snapshot.raw_json = Some(raw);
    if matches!(
        collection,
        Collection::Unavailable | Collection::Unsupported
    ) {
        return Ok(snapshot);
    }

    snapshot.overall_passed = overall_passed;
    snapshot.model_family = data["model_family"].as_str().map(str::to_owned);
    snapshot.temperature_celsius = data["temperature"]["current"]
        .as_i64()
        .or_else(|| nvme["temperature"].as_i64());
    snapshot.power_on_hours = data["power_on_time"]["hours"]
        .as_u64()
        .or_else(|| number(nvme, "power_on_hours"));
    snapshot.power_cycles =
        number(&data, "power_cycle_count").or_else(|| number(nvme, "power_cycles"));
    snapshot.rotation_rpm = number(&data, "rotation_rate");
    snapshot.temperature_history = object(&data["ata_sct_temperature_history"]);
    let speed = &data["interface_speed"]["current"];
    snapshot.negotiated_speed_bits_per_second = number(speed, "units_per_second")
        .zip(number(speed, "bits_per_unit"))
        .and_then(|(units, bits)| units.checked_mul(bits));
    match protocol {
        Protocol::Ata => populate_ata(&data, &mut snapshot),
        Protocol::Nvme => populate_nvme(&data, nvme, &mut snapshot),
        Protocol::Scsi => populate_scsi(&data, &mut snapshot),
        Protocol::Unknown => {}
    }
    Ok(snapshot)
}

fn ata_meaning(
    id: u8,
    name: &str,
    seagate_hdd: bool,
) -> (Option<AttributeMeaning>, Option<&'static str>) {
    use AttributeMeaning::*;
    let (meaning, note) = match (id, name) {
        (5, "Reallocated_Sector_Ct") => (Reallocated, "Sectors remapped by the drive"),
        (10, "Spin_Retry_Count") => (SpinRetry, "Retries during spindle startup"),
        (193, "Load_Cycle_Count") => (LoadCycles, "Head load/unload cycles"),
        (188, "Command_Timeout") => (
            CommandTimeout,
            "Command timeout field, with vendor-specific raw layout",
        ),
        (197, "Current_Pending_Sector") => (Pending, "Unstable sectors pending reassessment"),
        (198, "Offline_Uncorrectable") => (
            Uncorrectable,
            "Sectors found uncorrectable during offline checks",
        ),
        (199, "UDMA_CRC_Error_Count") => (Crc, "Interface CRC errors"),
        (1, "Raw_Read_Error_Rate") | (7, "Seek_Error_Rate") if seagate_hdd => (
            VendorEncoded,
            "Seagate HDD vendor encoding. Keep the raw field and use normalized values and drive-reported thresholds.",
        ),
        _ => return (None, None),
    };
    (Some(meaning), Some(note))
}

fn populate_ata(data: &Value, snapshot: &mut Snapshot) {
    let seagate_hdd = data["model_family"]
        .as_str()
        .is_some_and(|name| name.starts_with("Seagate "))
        && snapshot.rotation_rpm.is_some_and(|rpm| rpm > 0);
    snapshot.attributes = array(&data["ata_smart_attributes"]["table"])
        .filter_map(|entry| {
            let id = small(entry, "id")?;
            let name = entry["name"].as_str()?.to_owned();
            let (meaning, interpretation) = ata_meaning(id, &name, seagate_hdd);
            Some(Attribute {
                id,
                name,
                meaning,
                interpretation,
                normalized: small(entry, "value"),
                worst: small(entry, "worst"),
                threshold: small(entry, "thresh"),
                raw_value: number(&entry["raw"], "value"),
                raw_display: entry["raw"]["string"].as_str().map(str::to_owned),
            })
        })
        .collect();
    let logs = &data["ata_smart_error_log"];
    snapshot.logs.error_count = [
        number(&logs["extended"], "count"),
        number(&logs["summary"], "count"),
    ]
    .into_iter()
    .flatten()
    .max();
    snapshot.logs.ata_extended = object(&logs["extended"]);
    snapshot.logs.ata_summary = object(&logs["summary"]);
    let tests = &data["ata_smart_self_test_log"];
    let table = tests
        .pointer("/extended/table")
        .filter(|value| value.is_array())
        .unwrap_or(&tests["standard"]["table"]);
    snapshot.self_tests = array(table)
        .filter(|entry| entry.is_object())
        .map(|entry| SelfTest {
            outcome: match small(&entry["status"], "value").map(|status| status >> 4) {
                Some(0) => TestOutcome::Passed,
                Some(1) => TestOutcome::Aborted,
                Some(2) => TestOutcome::Interrupted,
                Some(5) => TestOutcome::ElectricalFailure,
                Some(6) => TestOutcome::MechanicalFailure,
                Some(7) => TestOutcome::ReadFailure,
                Some(3 | 4 | 8) => TestOutcome::OtherFailure,
                Some(15) => TestOutcome::InProgress,
                _ => TestOutcome::Unknown,
            },
            first_error_lba: number(entry, "lba"),
            power_on_hours: number(entry, "lifetime_hours"),
        })
        .collect();
    let caps = &data["ata_smart_data"]["capabilities"];
    let tests_supported = caps["self_tests_supported"].as_bool();
    snapshot.test_capabilities = TestCapabilities {
        short: tests_supported,
        extended: tests_supported,
        conveyance: caps["conveyance_self_test_supported"].as_bool(),
        selective: caps["selective_self_test_supported"].as_bool(),
        offline: caps["exec_offline_immediate_supported"].as_bool(),
    };
    let test = &data["ata_smart_data"]["self_test"];
    let offline = &data["ata_smart_data"]["offline_data_collection"];
    let status = &test["status"];
    snapshot.test_execution.running = small(status, "value").and_then(|value| match value >> 4 {
        15 => Some(true),
        0..=8 => Some(false),
        _ => None,
    });
    let offline_status = small(&offline["status"], "value");
    snapshot.test_execution.offline_running = offline_status.and_then(|value| match value {
        3 | 4 | 132 => Some(true),
        0 | 2 | 5 | 6 | 128 | 130 | 133 | 134 => Some(false),
        _ => None,
    });
    snapshot.test_execution.offline_outcome = offline_status.and_then(|value| match value {
        3 | 4 | 132 => Some(TestOutcome::InProgress),
        2 | 130 => Some(TestOutcome::Passed),
        5 | 133 => Some(TestOutcome::Aborted),
        6 | 134 => Some(TestOutcome::OtherFailure),
        _ => None,
    });
    snapshot.test_execution.offline_abort_supported =
        caps["offline_is_aborted_upon_new_cmd"].as_bool();
    let polling = &test["polling_minutes"];
    snapshot.test_execution.short_minutes = number(polling, "short").filter(|value| *value > 0);
    snapshot.test_execution.extended_minutes =
        number(polling, "extended").filter(|value| *value > 0);
    snapshot.test_execution.conveyance_minutes =
        number(polling, "conveyance").filter(|value| *value > 0);
    snapshot.test_execution.offline_seconds =
        number(offline, "completion_seconds").filter(|value| *value > 0);
    if small(status, "value").is_some_and(|value| value >> 4 == 15) {
        snapshot.test_completed_percent =
            small(status, "remaining_percent").and_then(|remaining| 100_u8.checked_sub(remaining));
    }
}

fn data_units(value: &Value, field: &str) -> Option<u128> {
    let amount: u128 = match value.get(format!("{field}_s")).and_then(Value::as_str) {
        Some(decimal) => decimal.parse().ok()?,
        None => value.get(field)?.to_string().parse().ok()?,
    };
    amount.checked_mul(512_000)
}

fn populate_nvme(data: &Value, nvme: &Value, snapshot: &mut Snapshot) {
    snapshot.available_spare_percent = number(nvme, "available_spare");
    snapshot.percentage_used = number(nvme, "percentage_used");
    snapshot.critical_warning = number(nvme, "critical_warning");
    snapshot.media_errors = number(nvme, "media_errors");
    snapshot.bytes_read = data_units(nvme, "data_units_read");
    snapshot.bytes_written = data_units(nvme, "data_units_written");
    snapshot.logs.error_count = number(nvme, "num_err_log_entries");
    snapshot.logs.nvme_error_log = object(&data["nvme_error_information_log"]);
    let tests = &data["nvme_self_test_log"];
    snapshot.self_tests = array(&tests["table"])
        .filter(|entry| entry.is_object())
        .map(|entry| SelfTest {
            outcome: match small(&entry["self_test_result"], "value") {
                Some(0) => TestOutcome::Passed,
                Some(2) => TestOutcome::Interrupted,
                Some(1 | 3 | 4 | 8 | 9) => TestOutcome::Aborted,
                Some(5..=7) => TestOutcome::OtherFailure,
                _ => TestOutcome::Unknown,
            },
            first_error_lba: number(entry, "lba"),
            power_on_hours: number(entry, "power_on_hours"),
        })
        .collect();
    let support = data["nvme_optional_admin_commands"]["self_test"]
        .as_bool()
        .or_else(|| tests.is_object().then_some(true));
    snapshot.test_capabilities.short = support;
    snapshot.test_capabilities.extended = support;
    snapshot.test_capabilities.selective = Some(false);
    snapshot.test_capabilities.conveyance = Some(false);
    snapshot.test_capabilities.offline = Some(false);
    snapshot.test_execution.running =
        small(&tests["current_self_test_operation"], "value").map(|value| value != 0);
    if snapshot.test_execution.running == Some(true) {
        snapshot.test_completed_percent =
            small(tests, "current_self_test_completion_percent").filter(|value| *value <= 100);
    }
}

fn populate_scsi(data: &Value, snapshot: &mut Snapshot) {
    snapshot.logs.scsi_counters = object(&data["scsi_error_counter_log"]);
    snapshot.self_tests = (0..20)
        .filter_map(|index| {
            let entry = data.get(format!("scsi_self_test_{index}"))?;
            Some(SelfTest {
                outcome: match small(&entry["result"], "value") {
                    Some(0) => TestOutcome::Passed,
                    Some(1) => TestOutcome::Aborted,
                    Some(2) => TestOutcome::Interrupted,
                    Some(3..=7) => TestOutcome::OtherFailure,
                    Some(15) => TestOutcome::InProgress,
                    _ => TestOutcome::Unknown,
                },
                first_error_lba: number(&entry["lba_first_failure"], "value"),
                power_on_hours: number(&entry["power_on_time"], "hours"),
            })
        })
        .collect();
}

/// Separate expected low-power deferrals from diagnostic failures.
pub fn collect_without_waking(device: &Device) -> Result<Option<Snapshot>, Error> {
    if device.rotational == Some(false) {
        return Smartctl.collect(device).map(Some);
    }
    if !matches!(device.transport.as_deref(), Some("ata" | "sata"))
        || device.kind != DeviceKind::Physical
    {
        return Ok(None);
    }
    let output = disk_security::standby_safe_snapshot(device)?;
    let raw =
        String::from_utf8(output.stdout).map_err(|error| Error::InvalidData(error.to_string()))?;
    let snapshot = parse(raw, output.status)?;
    if power_deferred(output.status, &snapshot.messages) {
        Ok(None)
    } else {
        Ok(Some(snapshot))
    }
}

fn power_deferred(status: u8, messages: &[String]) -> bool {
    messages.iter().any(|message| match status {
        200 => message.starts_with("Device is in ") && message.contains("mode, exit(200)"),
        201 => message.starts_with("CHECK POWER MODE ") && message.ends_with("exit(201)"),
        _ => false,
    })
}

#[cfg(test)]
mod power_tests {
    use super::*;

    #[test]
    fn standby_status_requires_the_matching_smartctl_message() {
        assert!(power_deferred(
            200,
            &["Device is in STANDBY mode, exit(200)".into()]
        ));
        assert!(power_deferred(
            201,
            &["CHECK POWER MODE not implemented, exit(201)".into()]
        ));
        assert!(!power_deferred(200, &[]));
        assert!(!power_deferred(
            2,
            &["Device is in STANDBY mode, exit(200)".into()]
        ));
    }
}
