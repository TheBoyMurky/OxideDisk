//! Linux block-device handles for diagnostic operations.
use crate::validate;
use disk_core::{Device, DeviceKind, Error};
use std::{
    fs::{File, OpenOptions},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
};

pub struct ReadOnlyBlock {
    file: File,
    pub logical_sector_bytes: u32,
    pub capacity_bytes: u64,
}

impl ReadOnlyBlock {
    pub fn open_direct(device: &Device) -> Result<Self, Error> {
        let file = open_verified(device, libc::O_DIRECT)?;
        crate::self_test::lock(&file)?;
        let fd = file.as_raw_fd();
        let mut sector = 0_u32;
        let mut capacity = 0_u64;
        // SAFETY: these two Linux queries copy a u32 and u64 respectively into
        // live writable values. The descriptor remains open for both calls.
        if unsafe { libc::ioctl(fd, libc::BLKSSZGET, &mut sector) } < 0
            || unsafe { libc::ioctl(fd, libc::_IOR::<usize>(0x12, 114), &mut capacity) } < 0
        {
            return Err(io::Error::last_os_error().into());
        }
        if sector == 0
            || !sector.is_power_of_two()
            || capacity == 0
            || !capacity.is_multiple_of(u64::from(sector))
            || device
                .logical_sector_bytes
                .is_some_and(|value| value != sector)
            || device.capacity_bytes.is_some_and(|value| value != capacity)
        {
            return Err(Error::InvalidData(
                "invalid or changed block geometry".into(),
            ));
        }
        Ok(Self {
            file,
            logical_sector_bytes: sector,
            capacity_bytes: capacity,
        })
    }

    pub fn attachment_available(&self, device: &Device) -> bool {
        validate(device).is_ok()
    }

    pub fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        use std::os::unix::fs::FileExt;
        self.file.read_at(buffer, offset)
    }
}

pub(crate) fn open_verified(device: &Device, flags: i32) -> Result<File, Error> {
    if !matches!(
        device.kind,
        DeviceKind::Physical | DeviceKind::UnknownDisk | DeviceKind::Virtual
    ) {
        return Err(Error::InvalidDevice(device.path.display().to_string()));
    }
    let identity = validate(device)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | flags)
        .open(&device.path)?;
    let metadata = file.metadata()?;
    if !metadata.file_type().is_block_device()
        || (metadata.dev(), metadata.ino()) != identity
        || validate(device)? != identity
    {
        return Err(Error::DeviceChanged);
    }
    let mut sequence = 0_u64;
    // SAFETY: BLKGETDISKSEQ copies a u64 into the supplied live writable pointer.
    if unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            libc::_IOR::<u64>(0x12, 128),
            &mut sequence,
        )
    } < 0
    {
        return Err(io::Error::last_os_error().into());
    }
    if device.disk_sequence != Some(sequence) {
        return Err(Error::DeviceChanged);
    }
    Ok(file)
}
