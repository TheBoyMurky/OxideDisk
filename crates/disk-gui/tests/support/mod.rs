use disk_core::{Device, DeviceKind, Diagnostics, Discovery, Error, Snapshot, Support};

pub fn disk() -> Device {
    Device {
        id: "wwn:gui-fixture".into(),
        persistent_id: true,
        path: "/dev/sdz".into(),
        kernel_name: "sdz".into(),
        major_minor: "65:144".into(),
        disk_sequence: Some(5),
        kind: DeviceKind::Physical,
        parent: None,
        manufacturer: Some("Example".into()),
        model: Some("Fixture HDD".into()),
        serial: None,
        firmware: None,
        wwn: None,
        capacity_bytes: Some(1_000_000_000_000),
        transport: Some("sata".into()),
        logical_sector_bytes: Some(512),
        physical_sector_bytes: Some(4096),
        rotational: Some(true),
        partition_table: Some("gpt".into()),
        filesystem: None,
        filesystem_used_bytes: None,
        filesystem_size_bytes: None,
        mount_points: vec![],
        read_only: Some(false),
        smart: Support::Unknown,
    }
}

pub struct Inventory(pub Device);
impl Discovery for Inventory {
    fn discover(&self) -> Result<Vec<Device>, Error> {
        Ok(vec![self.0.clone()])
    }
}

pub struct SmartFixture;
impl Diagnostics for SmartFixture {
    fn collect(&self, _: &Device) -> Result<Snapshot, Error> {
        disk_smart::parse(
            include_str!("../../../../tests/fixtures/hdd-critical-passed.json").to_owned(),
            192,
        )
    }
}
