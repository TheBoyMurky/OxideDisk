use disk_core::{
    Action, Assess, Assessment, AttributeMeaning, Collection, Confidence, Finding, Health,
    Protocol, Snapshot, TestOutcome,
};

#[derive(Debug)]
pub struct Policy {
    pub temperature_warning_celsius: i64,
    pub endurance_warning_percent: u64,
    pub recommend_professional_recovery: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            temperature_warning_celsius: 55,
            endurance_warning_percent: 90,
            recommend_professional_recovery: false,
        }
    }
}

fn rank(health: Health) -> u8 {
    match health {
        Health::Failed => 5,
        Health::Critical => 4,
        Health::Degraded => 3,
        Health::Warning => 2,
        Health::Healthy => 1,
        Health::Unknown | Health::Unsupported => 0,
    }
}

fn add_recommendation(actions: &mut Vec<Action>, action: Action) {
    if !actions.contains(&action) {
        actions.push(action);
    }
}

impl Assess for Policy {
    fn assess(&self, snapshot: &Snapshot) -> Assessment {
        use Action::*;
        use Health::*;
        let mut findings = Vec::new();
        let mask = snapshot.exit_mask.unwrap_or(0);
        let collectable = matches!(
            snapshot.collection,
            Collection::Complete | Collection::Partial
        );
        if collectable {
            let mut add = |rule, severity, description, value, attribute_id| {
                findings.push(Finding {
                    rule,
                    severity,
                    description,
                    value,
                    attribute_id,
                });
            };
            let nvme_warning = snapshot.critical_warning.filter(|value| *value != 0);
            if let Some(warnings) = nvme_warning {
                add(
                    "nvme_warning",
                    Critical,
                    "NVMe reports critical controller warnings",
                    Some(warnings),
                    None,
                );
            } else if snapshot.overall_passed == Some(false) || mask & 8 != 0 {
                add(
                    "overall_failed",
                    Failed,
                    "The drive reported a failing overall SMART assessment",
                    None,
                    None,
                );
            }
            if snapshot.protocol == Protocol::Ata {
                for attribute in &snapshot.attributes {
                    let value = attribute.raw_value.filter(|value| *value != 0);
                    let (rule, severity, description) = match (attribute.meaning, value) {
                        (Some(AttributeMeaning::Pending), Some(_)) => {
                            ("pending", Critical, "Unstable sectors detected")
                        }
                        (Some(AttributeMeaning::Uncorrectable), Some(_)) => (
                            "uncorrectable",
                            Critical,
                            "Offline uncorrectable sectors detected",
                        ),
                        (Some(AttributeMeaning::Reallocated), Some(_)) => {
                            ("reallocated", Degraded, "The drive has remapped sectors")
                        }
                        (Some(AttributeMeaning::Crc), Some(_)) => {
                            ("crc", Warning, "The drive recorded interface CRC errors")
                        }
                        (Some(AttributeMeaning::SpinRetry), Some(_)) => (
                            "spin_retry",
                            Warning,
                            "The drive recorded spindle start retries",
                        ),
                        _ => continue,
                    };
                    add(rule, severity, description, value, Some(attribute.id));
                }
                if mask & 16 != 0 {
                    add(
                        "prefail_threshold",
                        Critical,
                        "A prefailure attribute is at or below its threshold",
                        None,
                        None,
                    );
                }
                if mask & 32 != 0 {
                    add(
                        "historical_threshold",
                        Warning,
                        "The drive recorded a historical threshold breach",
                        None,
                        None,
                    );
                }
            }
            let failures = snapshot
                .self_tests
                .iter()
                .map(|test| test.outcome)
                .filter(|outcome| {
                    !matches!(
                        outcome,
                        TestOutcome::Aborted | TestOutcome::Interrupted | TestOutcome::InProgress
                    )
                })
                .take_while(|outcome| outcome.failed())
                .count() as u64;
            if failures > 0 {
                let (severity, description) = if failures >= 2 {
                    (
                        Critical,
                        "Consecutive completed self-tests recorded failures",
                    )
                } else {
                    (
                        Degraded,
                        "The latest completed self-test recorded a failure",
                    )
                };
                add(
                    "self_test_failed",
                    severity,
                    description,
                    Some(failures),
                    None,
                );
            } else if (snapshot.protocol == Protocol::Ata && mask & 128 != 0)
                || snapshot.self_tests.iter().any(|test| test.outcome.failed())
            {
                add(
                    "historical_self_test",
                    Warning,
                    "The device recorded self-test failures in its history",
                    None,
                    None,
                );
            }
            if snapshot.logs.error_count.is_some_and(|count| count > 0)
                || (snapshot.protocol == Protocol::Ata && mask & 64 != 0)
            {
                add(
                    "error_log",
                    Warning,
                    "The device reports historical error log entries",
                    snapshot.logs.error_count,
                    None,
                );
            }
            if let Some(errors) = snapshot.media_errors.filter(|count| *count > 0) {
                add(
                    "media_errors",
                    Degraded,
                    "NVMe media and data integrity errors were recorded",
                    Some(errors),
                    None,
                );
            }
            if let Some(counters) = &snapshot.logs.scsi_counters {
                let count = ["read", "write", "verify"]
                    .iter()
                    .filter_map(|operation| {
                        counters[*operation]["total_uncorrected_errors"].as_u64()
                    })
                    .fold(0_u64, u64::saturating_add);
                if count > 0 {
                    add(
                        "scsi_uncorrected",
                        Degraded,
                        "SCSI uncorrected errors were recorded",
                        Some(count),
                        None,
                    );
                }
            }
            if let Some(temperature) = snapshot
                .temperature_celsius
                .filter(|temp| *temp >= self.temperature_warning_celsius)
            {
                add(
                    "temperature",
                    Warning,
                    "Current temperature reached the configured limit",
                    u64::try_from(temperature).ok(),
                    None,
                );
            }
            if let Some(used) = snapshot
                .percentage_used
                .filter(|used| *used >= self.endurance_warning_percent || *used >= 100)
            {
                add(
                    "endurance",
                    if used >= 100 { Degraded } else { Warning },
                    "NVMe estimated endurance usage reached the configured limit",
                    Some(used),
                    None,
                );
            }
        }

        findings.sort_by_key(|finding| std::cmp::Reverse(rank(finding.severity)));
        let (health, classification_rule) = match findings.first() {
            Some(finding) => (finding.severity, finding.rule),
            None if snapshot.collection == Collection::Unsupported => (Unsupported, "unsupported"),
            None if snapshot.collection == Collection::Complete
                && snapshot.overall_passed == Some(true) =>
            {
                (Healthy, "positive_overall_and_no_adverse_findings")
            }
            None => (Unknown, "insufficient_evidence"),
        };
        let confidence = match (health, snapshot.collection) {
            (Unknown | Unsupported, _) => Confidence::Low,
            (Failed | Critical, Collection::Complete) => Confidence::High,
            _ => Confidence::Medium,
        };
        let mut recommendations = match health {
            Failed | Critical => vec![Backup, Replace],
            Degraded => vec![Backup, AdditionalDiagnostics],
            Warning | Healthy => vec![Monitor],
            Unknown => vec![AdditionalDiagnostics],
            Unsupported => vec![],
        };
        if matches!(health, Failed | Critical) && self.recommend_professional_recovery {
            add_recommendation(&mut recommendations, ProfessionalRecovery);
        }
        for finding in &findings {
            match finding.rule {
                "crc" => add_recommendation(&mut recommendations, InspectCable),
                "temperature" => add_recommendation(&mut recommendations, InspectCooling),
                _ => {}
            }
        }
        Assessment {
            health,
            severity: (rank(health) > 0).then_some(health),
            confidence,
            classification_rule,
            findings,
            recommendations,
        }
    }
}
