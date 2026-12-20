use disk_core::{Device, DeviceKind, Discovery, Error, Support};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

pub struct LinuxDiscovery;
pub struct MonitoringDiscovery;

#[derive(Deserialize)]
struct Inventory {
    blockdevices: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Entry {
    kname: String,
    path: PathBuf,
    pkname: Option<String>,
    #[serde(rename = "maj:min")]
    major_minor: String,
    #[serde(rename = "type")]
    kind: String,
    vendor: Option<String>,
    model: Option<String>,
    serial: Option<String>,
    rev: Option<String>,
    wwn: Option<String>,
    size: Option<u64>,
    tran: Option<String>,
    log_sec: Option<u32>,
    phy_sec: Option<u32>,
    rota: Option<bool>,
    pttype: Option<String>,
    fstype: Option<String>,
    fsused: Option<u64>,
    fssize: Option<u64>,
    mountpoints: Option<Vec<Option<String>>>,
    ro: Option<bool>,
}

impl Discovery for LinuxDiscovery {
    fn discover(&self) -> Result<Vec<Device>, Error> {
        discover(disk_security::inventory)
    }
}

impl Discovery for MonitoringDiscovery {
    fn discover(&self) -> Result<Vec<Device>, Error> {
        discover(disk_security::monitoring_inventory)
    }
}

fn discover(inventory: fn() -> Result<disk_security::Output, Error>) -> Result<Vec<Device>, Error> {
    let sequences: HashMap<_, _> = fs::read_dir("/sys/class/block")?
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            let sequence = disk_security::disk_sequence(&name)?;
            Some((name, sequence))
        })
        .collect();
    let output = inventory()?;
    if output.status != 0 {
        return Err(Error::Process(format!(
            "lsblk exited with status {}",
            output.status
        )));
    }
    parse(&output.stdout, |name| {
        let location = fs::canonicalize(Path::new("/sys/class/block").join(name)).ok();
        let sequence =
            disk_security::disk_sequence(name).filter(|seq| sequences.get(name) == Some(seq));
        (location, sequence)
    })
}

fn clean(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn meaningful_identifier(value: &str) -> bool {
    let value = value.strip_prefix("0x").unwrap_or(value);
    !value.is_empty()
        && value.bytes().any(|byte| byte != b'0')
        && !matches!(
            value.to_ascii_lowercase().as_str(),
            "unknown" | "none" | "n/a"
        )
        && !value.chars().any(char::is_control)
}

fn stable_id(wwn: Option<&str>, model: Option<&str>, serial: Option<&str>) -> Option<String> {
    if let Some(wwn) = wwn.filter(|value| meaningful_identifier(value)) {
        return Some(format!("wwn:{}", wwn.to_ascii_lowercase()));
    }
    let model = model.filter(|value| meaningful_identifier(value))?;
    let serial = serial.filter(|value| meaningful_identifier(value))?;
    Some(format!("serial:{}:{model}:{serial}", model.len()))
}

fn device_kind(entry: &Entry, sysfs: Option<&Path>) -> DeviceKind {
    match entry.kind.as_str() {
        "disk" => match sysfs {
            Some(path)
                if path.starts_with("/sys/devices/virtual")
                    || path
                        .components()
                        .any(|part| part.as_os_str().to_string_lossy().starts_with("virtio"))
                    || entry.kname.starts_with("xvd") =>
            {
                DeviceKind::Virtual
            }
            Some(_)
                if entry.tran.as_deref().is_some_and(|transport| {
                    matches!(
                        transport,
                        "ata"
                            | "sata"
                            | "sas"
                            | "usb"
                            | "nvme"
                            | "scsi"
                            | "spi"
                            | "fc"
                            | "ieee1394"
                    )
                }) || entry.kname.starts_with("nvme") =>
            {
                DeviceKind::Physical
            }
            _ => DeviceKind::UnknownDisk,
        },
        "part" => DeviceKind::Partition,
        "loop" => DeviceKind::Loop,
        value if value.starts_with("raid") || value == "md" => DeviceKind::Raid,
        "lvm" | "crypt" | "mpath" | "dm" => DeviceKind::LogicalVolume,
        _ => DeviceKind::Other,
    }
}

fn parse(
    bytes: &[u8],
    topology: impl Fn(&str) -> (Option<PathBuf>, Option<u64>),
) -> Result<Vec<Device>, Error> {
    let inventory: Inventory = serde_json::from_slice(bytes)?;
    let mut devices = Vec::with_capacity(inventory.blockdevices.len());
    let mut counts = HashMap::new();
    for entry in inventory.blockdevices {
        if !disk_security::kernel_name_valid(&entry.kname) {
            return Err(Error::InvalidData("invalid lsblk kernel name".into()));
        }
        let (sysfs, disk_sequence) = topology(&entry.kname);
        let kind = device_kind(&entry, sysfs.as_deref());
        let model = clean(entry.model);
        let serial = clean(entry.serial);
        let wwn = clean(entry.wwn);
        let id = matches!(kind, DeviceKind::Physical | DeviceKind::UnknownDisk)
            .then(|| stable_id(wwn.as_deref(), model.as_deref(), serial.as_deref()))
            .flatten();
        if let Some(id) = &id {
            *counts.entry(id.clone()).or_insert(0) += 1;
        }
        devices.push(Device {
            persistent_id: id.is_some(),
            id: id.unwrap_or_else(|| format!("kernel:{}", entry.kname)),
            path: entry.path,
            kernel_name: entry.kname,
            major_minor: entry.major_minor,
            disk_sequence,
            kind,
            parent: entry.pkname,
            manufacturer: clean(entry.vendor).filter(|vendor| vendor != "ATA"),
            model,
            serial,
            firmware: clean(entry.rev),
            wwn,
            capacity_bytes: entry.size,
            transport: clean(entry.tran),
            logical_sector_bytes: entry.log_sec,
            physical_sector_bytes: entry.phy_sec,
            rotational: entry.rota,
            partition_table: entry.pttype,
            filesystem: entry.fstype,
            filesystem_used_bytes: entry.fsused,
            filesystem_size_bytes: entry.fssize,
            mount_points: entry
                .mountpoints
                .unwrap_or_default()
                .into_iter()
                .flatten()
                .collect(),
            read_only: entry.ro,
            smart: if matches!(kind, DeviceKind::Physical | DeviceKind::UnknownDisk) {
                Support::Unknown
            } else {
                Support::Unsupported
            },
        });
    }
    for device in &mut devices {
        if counts.get(&device.id).is_some_and(|count| *count > 1) {
            device.id = format!("kernel:{}", device.kernel_name);
            device.persistent_id = false;
        }
    }
    devices.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(devices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_wwn_and_partition_topology() {
        let input = br#"{"blockdevices":[
          {"kname":"sda","path":"/dev/sda","type":"disk","tran":"sata","maj:min":"8:0","wwn":"0x123","log-sec":4096},
          {"kname":"sda1","path":"/dev/sda1","type":"part","pkname":"sda","maj:min":"8:1","wwn":"0x123","mountpoints":[null,"/mnt/a"]},
          {"kname":"sdb","path":"/dev/sdb","type":"disk","tran":"usb","maj:min":"8:16","wwn":"0x123"},
          {"kname":"sdc","path":"/dev/sdc","type":"disk","tran":"sas","maj:min":"8:32","wwn":"0X456"},
          {"kname":"vda","path":"/dev/vda","type":"disk","maj:min":"252:0"}
        ]}"#;
        let devices = parse(input, |name| {
            let location = if name == "vda" {
                "/sys/devices/pci0/virtio0/block/vda"
            } else {
                "/sys/devices/pci0/block"
            };
            (Some(location.into()), Some(8))
        })
        .unwrap();
        assert_eq!(devices[0].kind, DeviceKind::Physical);
        assert_eq!(devices[0].logical_sector_bytes, Some(4096));
        assert_eq!(devices[0].id, "kernel:sda");
        assert_eq!(devices[1].kind, DeviceKind::Partition);
        assert_eq!(devices[1].mount_points, ["/mnt/a"]);
        assert_eq!(devices[2].id, "kernel:sdb");
        assert_eq!(devices[3].id, "wwn:0x456");
        assert_eq!(devices[4].kind, DeviceKind::Virtual);
    }
}
