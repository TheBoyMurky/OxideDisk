use disk_core::{
    Attribute, AttributeMeaning, Collection, Device, DeviceKind, Discovery, Error, Protocol,
    Snapshot, Support,
};
use disk_daemon::{
    Collector, Journal, Probe,
    config::{Config, Overrides},
};
use disk_storage::{CollectorLock, Store};
use std::{
    cell::RefCell,
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

struct StateDir(PathBuf);

impl StateDir {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "oxidedisk-monitor-test-{}-{unique}",
            std::process::id()
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}
impl Drop for StateDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

struct Inventory(RefCell<Vec<Device>>);
impl Discovery for Inventory {
    fn discover(&self) -> Result<Vec<Device>, Error> {
        Ok(self.0.borrow().clone())
    }
}

struct Fixture(RefCell<Option<Snapshot>>);
impl Probe for Fixture {
    fn poll(&self, _: &Device) -> Result<Option<Snapshot>, Error> {
        Ok(self.0.borrow_mut().take())
    }
}

fn device() -> Device {
    Device {
        id: "wwn:synthetic".into(),
        persistent_id: true,
        path: "/dev/sdz".into(),
        kernel_name: "sdz".into(),
        major_minor: "65:144".into(),
        disk_sequence: Some(7),
        kind: DeviceKind::Physical,
        parent: None,
        manufacturer: None,
        model: Some("Fixture HDD".into()),
        serial: Some("SYNTHETIC".into()),
        firmware: None,
        wwn: Some("0x123".into()),
        capacity_bytes: Some(1_000_000_000_000),
        transport: Some("sata".into()),
        logical_sector_bytes: Some(4096),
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

fn snapshot(pending: u64, reallocated: u64) -> Snapshot {
    let mut sample = Snapshot::empty(Collection::Complete, Support::Supported);
    sample.overall_passed = Some(true);
    sample.protocol = Protocol::Ata;
    sample.attributes = [
        (197, AttributeMeaning::Pending, pending),
        (5, AttributeMeaning::Reallocated, reallocated),
    ]
    .into_iter()
    .map(|(id, meaning, count)| Attribute {
        id,
        name: "fixture".into(),
        normalized: None,
        worst: None,
        threshold: None,
        raw_value: Some(count),
        raw_display: None,
        meaning: Some(meaning),
        interpretation: None,
    })
    .collect();
    sample.raw_json = Some("{\"fixture\":true}".into());
    sample
}

fn poll(
    collector: &Collector<'_, Inventory, Fixture>,
    store: &mut Store,
    time: i64,
    value: Option<Snapshot>,
) -> Vec<(String, &'static str)> {
    *collector.probe.0.borrow_mut() = value;
    let mut events = vec![];
    collector
        .collect(
            store,
            time,
            || false,
            |alert| events.push((alert.rule, alert.state)),
            |_, _, _, _| {},
        )
        .unwrap();
    events
}

#[test]
fn path_changes_preserve_history_and_skip_preserves_alert_state() {
    let root = StateDir::new();
    let path = root.0.join("history.sqlite3");
    let mut database = Store::open(&path, 16 << 20).unwrap();
    let configuration = Config::validate(Overrides {
        alert_cooldown_seconds: Some(30),
        ..Overrides::default()
    })
    .unwrap();
    let collector = Collector {
        discovery: Inventory(RefCell::new(vec![device()])),
        probe: Fixture(RefCell::default()),
        config: &configuration,
        boot: "boot",
    };
    assert!(poll(&collector, &mut database, 10, Some(snapshot(0, 2))).is_empty());
    let events = poll(&collector, &mut database, 11, Some(snapshot(4, 3)));
    assert_eq!(
        events,
        [
            ("pending_sectors".into(), "raised"),
            ("reallocated_growth".into(), "raised")
        ]
    );
    assert!(poll(&collector, &mut database, 12, None).is_empty());
    let mut moved = device();
    moved.path = "/dev/sdy".into();
    moved.disk_sequence = Some(8);
    *collector.discovery.0.borrow_mut() = vec![moved.clone()];
    let events = poll(&collector, &mut database, 13, Some(snapshot(0, 3)));
    assert_eq!(
        events,
        [
            ("pending_sectors".into(), "recovered"),
            ("reallocated_growth".into(), "recovered")
        ]
    );
    let history = database.history("/dev/sdy", 16, true).unwrap();
    assert_eq!(history.len(), 4);
    assert_eq!(history[1]["collection"], "deferred");
    assert!(history[0]["report"]["diagnostics"]["raw_json"].is_null());
    assert!(database.history("/dev/sdz", 16, false).is_err());

    assert!(poll(&collector, &mut database, 14, Some(snapshot(1, 3))).is_empty());
    assert_eq!(
        poll(&collector, &mut database, 42, Some(snapshot(1, 3))),
        [("pending_sectors".into(), "raised")]
    );
    collector.discovery.0.borrow_mut().clear();
    assert_eq!(
        poll(&collector, &mut database, 43, None),
        [("device_disconnected".into(), "raised")]
    );
    *collector.discovery.0.borrow_mut() = vec![moved];
    assert_eq!(
        poll(&collector, &mut database, 44, None),
        [("device_disconnected".into(), "recovered")]
    );
    assert_eq!(database.status().unwrap().unwrap()["skipped"], 1);
    database.retention(12, 2).unwrap();
    assert_eq!(
        database.history("wwn:synthetic", 16, false).unwrap().len(),
        2
    );
    let destination = root.0.join("backup.sqlite3");
    Store::read_only(&path)
        .unwrap()
        .backup(&destination)
        .unwrap();
    let copied = Store::read_only(&destination).unwrap();
    copied.integrity().unwrap();
    assert_eq!(
        copied.history("wwn:synthetic", 16, false).unwrap(),
        database.history("wwn:synthetic", 16, false).unwrap()
    );
    assert!(database.backup(&destination).is_err());
}

#[test]
fn running_collector_is_exclusive_and_interrupted_dispatch_is_not_retried() {
    let root = StateDir::new();
    let path = root.0.join("history.sqlite3");
    let lock = CollectorLock::acquire(&path).unwrap();
    assert!(CollectorLock::acquire(&path).is_err());
    let mut store = Store::open(&path, 16 << 20).unwrap();
    store
        .reconcile(&[("wwn:synthetic", &device())], 1, 0)
        .unwrap();
    let job = store.schedule("wwn:synthetic", 1, 4, "short").unwrap();
    assert!(store.schedule("wwn:synthetic", 1, 5, "short").is_err());
    assert!(
        store
            .transition(job, "queued", "dispatching", 4, Some("{}"), None)
            .unwrap()
    );
    assert!(
        !store
            .transition(job, "queued", "cancelled", 4, None, None)
            .unwrap()
    );
    drop(store);
    drop(lock);
    let _lock = CollectorLock::acquire(&path).unwrap();
    let reopened = Store::open(&path, 16 << 20).unwrap();
    assert_eq!(reopened.recover_dispatches(10).unwrap(), 1);
    assert!(reopened.jobs(true, 10).unwrap().is_empty());
    assert_eq!(reopened.jobs(false, 10).unwrap()[0].state, "uncertain");
}

#[test]
fn rejects_an_untrusted_directory_and_symlink_database() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = StateDir::new();
    let open = root.0.join("open");
    fs::DirBuilder::new().mode(0o755).create(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Store::open(&open.join("history.sqlite3"), 16 << 20).is_err());
    let path = root.0.join("history.sqlite3");
    Store::open(&path, 16 << 20).unwrap();
    let link = root.0.join("link.sqlite3");
    symlink(&path, &link).unwrap();
    assert!(Store::read_only(&link).is_err());
    assert!(Store::open(&link, 16 << 20).is_err());
}
