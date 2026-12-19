use disk_core::{
    Action, Assess, Collection, Device, DeviceKind, Diagnostics, Discovery, Error, Health,
    Inspection, Snapshot, Support, TestOutcome,
};
use disk_health::Policy;
use std::{fs, path::Path};

fn fixture(name: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(format!("{name}.json")),
    )
    .unwrap()
}

fn snapshot(name: &str, status: u8) -> Snapshot {
    let raw = fixture(name);
    let result = disk_smart::parse(raw.clone(), status).unwrap();
    assert_eq!(result.raw_json.as_deref(), Some(raw.as_str()));
    result
}

#[test]
fn fixture_matrix() {
    for (name, status, collection, health) in [
        (
            "hdd-critical-passed",
            192,
            Collection::Complete,
            Health::Critical,
        ),
        ("hdd-healthy", 0, Collection::Complete, Health::Healthy),
        ("hdd-reallocated", 0, Collection::Complete, Health::Degraded),
        ("hdd-pending", 0, Collection::Complete, Health::Critical),
        ("hdd-crc", 0, Collection::Complete, Health::Warning),
        ("hdd-recurrent", 128, Collection::Complete, Health::Critical),
        ("hdd-aborted", 0, Collection::Complete, Health::Healthy),
        ("hdd-partial", 4, Collection::Partial, Health::Unknown),
        ("nvme-healthy", 0, Collection::Complete, Health::Healthy),
        ("nvme-endurance", 0, Collection::Complete, Health::Degraded),
        ("nvme-warning", 8, Collection::Complete, Health::Critical),
        ("scsi-errors", 0, Collection::Complete, Health::Degraded),
        (
            "usb-unsupported",
            1,
            Collection::Unsupported,
            Health::Unsupported,
        ),
        ("disconnected", 2, Collection::Unavailable, Health::Unknown),
    ] {
        let snapshot = snapshot(name, status);
        assert_eq!(snapshot.collection, collection, "{name}");
        assert_eq!(Policy::default().assess(&snapshot).health, health, "{name}");
    }
}

#[test]
fn passing_smart_can_be_critical() {
    let snapshot = snapshot("hdd-critical-passed", 192);
    let assessment = Policy::default().assess(&snapshot);
    assert_eq!(snapshot.overall_passed, Some(true));
    assert_eq!(snapshot.logs.error_count, Some(3531));
    assert_eq!(snapshot.self_tests[0].first_error_lba, Some(90001));
    assert_eq!(snapshot.self_tests[0].outcome, TestOutcome::ReadFailure);
    assert!(
        assessment
            .findings
            .iter()
            .any(|finding| finding.attribute_id == Some(197) && finding.value == Some(369))
    );
    assert!(
        assessment
            .findings
            .iter()
            .any(|finding| finding.rule == "self_test_failed" && finding.value == Some(2))
    );
    assert!(assessment.recommendations.contains(&Action::Replace));
}

#[test]
fn protocol_specific_progress_and_units() {
    let ata = snapshot("hdd-aborted", 0);
    let nvme = snapshot("nvme-warning", 8);
    assert_eq!(ata.test_completed_percent, Some(40));
    assert_eq!(ata.self_tests[0].outcome, TestOutcome::Aborted);
    assert_eq!(ata.self_tests[1].outcome, TestOutcome::Interrupted);
    assert_eq!(nvme.test_completed_percent, Some(60));
    assert_eq!(nvme.self_tests[0].outcome, TestOutcome::Interrupted);
    assert_eq!(
        snapshot("nvme-healthy", 0).bytes_read,
        Some(18_446_744_073_709_551_617_u128 * 512_000)
    );
    assert_eq!(
        snapshot("scsi-errors", 0).self_tests[0].first_error_lba,
        Some(456)
    );
    assert_eq!(snapshot("hdd-healthy", 0).attributes[1].meaning, None);
}

#[test]
fn invalid_json_or_envelope_never_produces_health() {
    assert!(disk_smart::parse(fixture("corrupt"), 0).is_err());
    assert!(disk_smart::parse(fixture("hdd-critical-passed"), 0).is_err());
    assert!(disk_smart::parse("{}".into(), 0).is_err());
}

#[test]
fn command_and_open_bits_prevent_health_assessment_for_every_mask() {
    for status in u8::MIN..=u8::MAX {
        let mut json: serde_json::Value =
            serde_json::from_str(&fixture("hdd-critical-passed")).unwrap();
        json["smartctl"]["exit_status"] = status.into();
        let snapshot = disk_smart::parse(json.to_string(), status).unwrap();
        let health = Policy::default().assess(&snapshot).health;
        if status & 3 != 0 {
            assert_eq!(snapshot.collection, Collection::Unavailable);
            assert_eq!(health, Health::Unknown);
        } else {
            assert!(matches!(health, Health::Critical | Health::Failed));
        }
    }
}

struct MockDiscovery(Vec<Device>);
impl Discovery for MockDiscovery {
    fn discover(&self) -> Result<Vec<Device>, Error> {
        Ok(self.0.clone())
    }
}

struct MockDiagnostics;
impl Diagnostics for MockDiagnostics {
    fn collect(&self, _: &Device) -> Result<Snapshot, Error> {
        Ok(snapshot("hdd-critical-passed", 192))
    }
}

fn mock_disk() -> Device {
    Device {
        id: "wwn:fixture".into(),
        persistent_id: true,
        path: "/dev/sdz".into(),
        kernel_name: "sdz".into(),
        major_minor: "65:144".into(),
        disk_sequence: Some(1),
        kind: DeviceKind::Physical,
        parent: None,
        manufacturer: None,
        model: None,
        serial: None,
        firmware: None,
        wwn: Some("fixture".into()),
        capacity_bytes: Some(1_000_000_000_000),
        transport: Some("sata".into()),
        logical_sector_bytes: Some(512),
        physical_sector_bytes: Some(4096),
        rotational: Some(true),
        partition_table: None,
        filesystem: None,
        filesystem_used_bytes: None,
        filesystem_size_bytes: None,
        mount_points: vec![],
        read_only: Some(false),
        smart: Support::Unknown,
    }
}

#[test]
fn service_resolves_exact_selectors_and_rejects_ambiguity() {
    let mut service = Inspection {
        discovery: MockDiscovery(vec![mock_disk()]),
        diagnostics: MockDiagnostics,
        assessor: Policy::default(),
    };
    let report = service.inspect("wwn:fixture").unwrap();
    assert_eq!(report.device.capacity_bytes, Some(1_000_000_000_000));
    assert_eq!(report.assessment.health, Health::Critical);
    assert!(matches!(
        service.inspect("--set=on"),
        Err(Error::InvalidDevice(_))
    ));
    assert!(matches!(
        service.inspect("/dev/../etc/passwd"),
        Err(Error::InvalidDevice(_))
    ));
    service.discovery.0.push(mock_disk());
    assert!(matches!(
        service.inspect("/dev/sdz"),
        Err(Error::InvalidDevice(_))
    ));
    service.discovery.0.clear();
    assert!(matches!(
        service.inspect("/dev/sdz"),
        Err(Error::InvalidDevice(_))
    ));
}

#[test]
fn overall_pass_without_protocol_evidence_is_unknown() {
    let raw = r#"{"json_format_version":[1,0],"smartctl":{"exit_status":0},
        "device":{"protocol":"ATA"},"smart_status":{"passed":true}}"#;
    let snapshot = disk_smart::parse(raw.into(), 0).unwrap();
    assert_eq!(snapshot.collection, Collection::Partial);
    assert_eq!(Policy::default().assess(&snapshot).health, Health::Unknown);
}

#[test]
fn test_admission_checks_health_activity_and_lba_bounds() {
    use disk_core::TestRequest;
    use disk_diagnostics::self_test::admit;
    let disk = mock_disk();
    let mut snapshot = snapshot("hdd-healthy", 0);
    snapshot.test_capabilities.short = Some(true);
    snapshot.test_capabilities.selective = Some(true);
    snapshot.test_execution.short_minutes = Some(2);
    assert!(admit(&disk, &snapshot, Health::Healthy, TestRequest::Short, false).is_err());
    snapshot.test_execution.running = Some(false);
    snapshot.test_execution.offline_running = Some(false);
    assert_eq!(
        admit(&disk, &snapshot, Health::Healthy, TestRequest::Short, false).unwrap(),
        Some(120)
    );
    assert!(
        admit(
            &disk,
            &snapshot,
            Health::Critical,
            TestRequest::Short,
            false
        )
        .is_err()
    );
    assert!(admit(&disk, &snapshot, Health::Critical, TestRequest::Short, true).is_ok());
    let past_end = TestRequest::Selective {
        first_lba: 4,
        last_lba: 1_000_000_000_000,
    };
    assert!(admit(&disk, &snapshot, Health::Healthy, past_end, false).is_err());
    snapshot.test_execution.running = Some(true);
    assert!(admit(&disk, &snapshot, Health::Healthy, TestRequest::Short, false).is_err());
    assert!(
        admit(
            &disk,
            &snapshot,
            Health::Critical,
            TestRequest::Cancel,
            false
        )
        .is_ok()
    );
}

#[test]
fn test_status_distinguishes_unknown_idle_and_running() {
    let ata = snapshot("hdd-aborted", 0);
    assert_eq!(ata.test_execution.running, Some(true));
    assert_eq!(ata.test_execution.offline_running, None);
    let nvme = snapshot("nvme-warning", 8);
    assert_eq!(nvme.test_execution.running, Some(true));
    assert_eq!(nvme.test_capabilities.short, Some(true));
    assert_eq!(nvme.test_capabilities.selective, Some(false));
}

#[test]
fn offline_duration_and_suspension_are_decoded_without_false_failure() {
    let mut json: serde_json::Value = serde_json::from_str(&fixture("hdd-healthy")).unwrap();
    json["ata_smart_data"] = serde_json::json!({
        "capabilities": {"self_tests_supported":true, "exec_offline_immediate_supported":true},
        "self_test":{"status":{"value":0}, "polling_minutes":{"short":2}},
        "offline_data_collection":{"status":{"value":4}, "completion_seconds":100}
    });
    let snapshot = disk_smart::parse(json.to_string(), 0).unwrap();
    assert_eq!(snapshot.test_execution.running, Some(false));
    assert_eq!(snapshot.test_execution.offline_running, Some(true));
    assert_eq!(snapshot.test_execution.offline_seconds, Some(100));
    assert_eq!(
        snapshot.test_execution.offline_outcome,
        Some(TestOutcome::InProgress)
    );
    assert_eq!(Policy::default().assess(&snapshot).health, Health::Healthy);
}
