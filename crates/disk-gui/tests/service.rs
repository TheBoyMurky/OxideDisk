mod support;

use disk_core::{Diagnostics, Error, Health, Snapshot};
use disk_gui::{
    catalog::Catalog,
    model::{self, History, Metric},
    service,
};
use disk_health::Policy;
use support::{Inventory, SmartFixture, disk};

#[test]
fn selected_disk_uses_shared_health_engine_and_history() {
    let device = disk();
    let report = service::inspect(
        Inventory(device.clone()),
        SmartFixture,
        Policy::default(),
        &device,
    )
    .unwrap();
    assert_eq!(report.assessment.health, Health::Critical);
    let mut history = History::default();
    history.record(&report, 10);
    history.record(&report, 20);
    let points: Vec<_> = history
        .samples(&report)
        .map(|point| (point.unix_seconds, point.value(Metric::Pending)))
        .collect();
    assert_eq!(points, [(10, Some(369.0)), (20, Some(369.0))]);
    assert_eq!(history.previous_attributes(&report).get(&197), Some(&369));
    let attribute = report
        .diagnostics
        .attributes
        .iter()
        .find(|attribute| attribute.id == 197)
        .unwrap();
    assert!(model::matches_attribute(attribute, "pending"));
    assert!(model::matches_attribute(attribute, "197"));
    assert_eq!(model::severity(&report, 197), Some(Health::Critical));
}

#[test]
fn changed_attachment_is_rejected_before_diagnostics() {
    struct NoProbe;
    impl Diagnostics for NoProbe {
        fn collect(&self, _: &disk_core::Device) -> Result<Snapshot, Error> {
            panic!("a changed attachment must not reach SMART collection")
        }
    }
    let old = disk();
    let mut replacement = old.clone();
    replacement.disk_sequence = Some(6);
    assert!(matches!(
        service::inspect(Inventory(replacement), NoProbe, Policy::default(), &old),
        Err(Error::DeviceChanged)
    ));
}

#[test]
fn catalog_selects_brazilian_portuguese_and_preserves_unknown_text() {
    let language = Catalog::from_locale("pt_BR.UTF-8");
    assert_eq!(language.text("Self-tests"), "Autotestes");
    assert_eq!(
        language.text("Vendor diagnostic string"),
        "Vendor diagnostic string"
    );
    assert_eq!(
        Catalog::from_locale("en_US.UTF-8").text("Self-tests"),
        "Self-tests"
    );
}
