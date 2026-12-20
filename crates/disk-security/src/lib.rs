//! Fixed subprocess grammar and validation of Linux block device attachments.
use disk_core::{Device, Error};
pub mod benchmark;
pub mod block;
pub mod hotplug;
pub mod self_test;
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read},
    os::{
        fd::AsFd,
        unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub enum Tool {
    Lsblk,
    Smartctl,
    Udevadm,
    NotifySend,
    Fio,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Self::Lsblk => "lsblk",
            Self::Smartctl => "smartctl",
            Self::Udevadm => "udevadm",
            Self::NotifySend => "notify-send",
            Self::Fio => "fio",
        }
    }
    pub fn executable(self) -> Result<PathBuf, Error> {
        let directories = match self {
            Self::Lsblk | Self::Udevadm | Self::NotifySend | Self::Fio => {
                ["/usr/bin", "/bin", "/usr/sbin", "/sbin"]
            }
            Self::Smartctl => ["/usr/sbin", "/sbin", "/usr/bin", "/bin"],
        };
        directories
            .into_iter()
            .map(|dir| Path::new(dir).join(self.name()))
            .find(|path| {
                fs::metadata(path)
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            })
            .ok_or(Error::MissingTool(self.name()))
    }
}

pub struct Output {
    pub status: u8,
    pub stdout: Vec<u8>,
}

pub fn inventory() -> Result<Output, Error> {
    block_inventory(true)
}

pub fn monitoring_inventory() -> Result<Output, Error> {
    block_inventory(false)
}

fn block_inventory(filesystems: bool) -> Result<Output, Error> {
    const COLUMNS: &str = "NAME,KNAME,PATH,PKNAME,MAJ:MIN,TYPE,VENDOR,MODEL,SERIAL,REV,WWN,SIZE,TRAN,LOG-SEC,PHY-SEC,ROTA,PTTYPE,FSTYPE,FSUSED,FSSIZE,MOUNTPOINTS,RO";
    const MONITORING_COLUMNS: &str = "NAME,KNAME,PATH,PKNAME,MAJ:MIN,TYPE,VENDOR,MODEL,SERIAL,REV,WWN,SIZE,TRAN,LOG-SEC,PHY-SEC,ROTA,RO";
    let columns = if filesystems {
        COLUMNS
    } else {
        MONITORING_COLUMNS
    };
    run(
        Tool::Lsblk,
        ["--json", "--bytes", "--all", "--list", "--output", columns],
        Duration::from_secs(5),
    )
}

pub fn smart_snapshot(device: &Device) -> Result<Output, Error> {
    smart_snapshot_with(device, &[])
}

// Fixed Linux ATA/SAT transports avoid the backend's wake-prone device autodetection.
pub fn standby_safe_snapshot(device: &Device) -> Result<Output, Error> {
    if !matches!(device.transport.as_deref(), Some("ata" | "sata")) {
        return Err(Error::InvalidDevice(device.path.display().to_string()));
    }
    let driver = if device.kernel_name.starts_with("hd") {
        "--device=ata"
    } else {
        "--device=sat"
    };
    smart_snapshot_with(device, &[driver, "--nocheck=standby,200,201"])
}

fn smart_snapshot_with(device: &Device, options: &[&str]) -> Result<Output, Error> {
    let before = validate(device)?;
    let arguments = [OsStr::new("--json=v"), OsStr::new("--xall")]
        .into_iter()
        .chain(options.iter().map(OsStr::new))
        .chain([OsStr::new("--"), device.path.as_os_str()]);
    let result = run(Tool::Smartctl, arguments, Duration::from_secs(25));
    let after = validate(device)?;
    if before != after {
        return Err(Error::DeviceChanged);
    }
    result
}

pub fn kernel_name_valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with(['.', '-'])
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

pub fn disk_sequence(name: &str) -> Option<u64> {
    if !kernel_name_valid(name) {
        return None;
    }
    fs::read_to_string(Path::new("/sys/class/block").join(name).join("diskseq"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn validate(device: &Device) -> Result<(u64, u64), Error> {
    if !kernel_name_valid(&device.kernel_name)
        || device.path != Path::new("/dev").join(&device.kernel_name)
    {
        return Err(Error::InvalidDevice(device.path.display().to_string()));
    }
    let Some(discovered) = device.disk_sequence else {
        return Err(Error::DeviceChanged);
    };
    let meta = fs::symlink_metadata(&device.path).map_err(|_| Error::DeviceChanged)?;
    let sys = Path::new("/sys/class/block").join(&device.kernel_name);
    let id = format!("{}:{}", libc::major(meta.rdev()), libc::minor(meta.rdev()));
    if !meta.file_type().is_block_device()
        || id != device.major_minor
        || disk_sequence(&device.kernel_name) != Some(discovered)
        || !fs::read_to_string(sys.join("dev")).is_ok_and(|value| value.trim() == id)
        || sys.join("partition").exists()
    {
        return Err(Error::DeviceChanged);
    }
    Ok((meta.dev(), meta.ino()))
}

fn nonblocking(pipe: &impl AsFd) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let fd = pipe.as_fd().as_raw_fd();
    // SAFETY: the borrowed descriptor remains open. Both commands operate on
    // descriptor flags using integer arguments and do not access Rust memory.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    // SAFETY: same live descriptor and a valid F_SETFL flags argument.
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn drain(pipe: &mut impl Read, output: &mut Vec<u8>, limit: usize) -> Result<bool, Error> {
    let mut buffer = [0; 8192];
    for _ in 0..16 {
        match pipe.read(&mut buffer) {
            Ok(0) => return Ok(true),
            Ok(read) if output.len() + read <= limit => output.extend_from_slice(&buffer[..read]),
            Ok(_) => return Err(Error::Process("subprocess output limit exceeded".into())),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(false)
}

fn run(
    tool: Tool,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    timeout: Duration,
) -> Result<Output, Error> {
    let mut cmd = Command::new(tool.executable()?);
    cmd.args(args);
    run_command(tool, cmd, timeout)
}

fn run_command(tool: Tool, cmd: Command, timeout: Duration) -> Result<Output, Error> {
    run_with_session(tool, cmd, timeout, None)
}

pub fn desktop_alert(rule: &str, recovered: bool, critical: bool) -> Result<(), Error> {
    // SAFETY: geteuid queries the process credentials and takes no arguments.
    let uid = unsafe { libc::geteuid() };
    if uid == 0
        || !rule
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
    {
        return Err(Error::Process("desktop notification unavailable".into()));
    }
    let address = format!("unix:path=/run/user/{uid}/bus");
    if std::env::var("DBUS_SESSION_BUS_ADDRESS").as_deref() != Ok(address.as_str()) {
        return Err(Error::Process(
            "desktop notifications require a local user session bus".into(),
        ));
    }
    let mut command = Command::new(Tool::NotifySend.executable()?);
    let title = if recovered {
        "Storage alert cleared"
    } else {
        "Storage alert"
    };
    let urgency = if critical && !recovered {
        "critical"
    } else {
        "normal"
    };
    command.args([
        "--app-name=OxideDisk",
        "--icon=drive-harddisk",
        "--urgency",
        urgency,
        "--",
        title,
        &rule.replace('_', " "),
    ]);
    let output = run_with_session(
        Tool::NotifySend,
        command,
        Duration::from_secs(2),
        Some(&address),
    )?;
    if output.status != 0 {
        return Err(Error::Process("desktop notification failed".into()));
    }
    Ok(())
}

fn run_with_session(
    tool: Tool,
    mut cmd: Command,
    timeout: Duration,
    session_bus: Option<&str>,
) -> Result<Output, Error> {
    cmd.env_clear().env("LC_ALL", "C");
    if let Some(address) = session_bus {
        cmd.env("DBUS_SESSION_BUS_ADDRESS", address);
    }
    let mut child = cmd
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let result = (|| {
        let Some(mut stdout) = child.stdout.take() else {
            return Err(Error::Process("missing stdout pipe".into()));
        };
        let Some(mut stderr) = child.stderr.take() else {
            return Err(Error::Process("missing stderr pipe".into()));
        };
        nonblocking(&stdout)?;
        nonblocking(&stderr)?;
        let deadline = Instant::now() + timeout;
        let mut out = Vec::new();
        let mut err = Vec::new();
        loop {
            let stdout_done = drain(&mut stdout, &mut out, 4 * 1024 * 1024)?;
            let stderr_done = drain(&mut stderr, &mut err, 64 * 1024)?;
            if let Some(status) = child.try_wait()?.filter(|_| stdout_done && stderr_done) {
                let status = status
                    .code()
                    .and_then(|value| u8::try_from(value).ok())
                    .ok_or_else(|| {
                        Error::Process(format!("{} terminated by signal", tool.name()))
                    })?;
                if out.is_empty() && status != 0 {
                    return Err(Error::Process(format!(
                        "{} exited with status {status}: {:?}",
                        tool.name(),
                        String::from_utf8_lossy(&err)
                    )));
                }
                return Ok(Output {
                    status,
                    stdout: out,
                });
            }
            if Instant::now() >= deadline {
                return Err(Error::Process(format!("{} timed out", tool.name())));
            }
            thread::sleep(Duration::from_millis(5));
        }
    })();
    if result.is_err() && child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
        if child.try_wait().ok().flatten().is_none() {
            // Reap without holding the caller past the deadline if kernel I/O stalls.
            let _ = thread::Builder::new()
                .name("child-reaper".into())
                .spawn(move || child.wait());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_names_exclude_paths_options_and_controls() {
        for name in [
            "",
            "../sda",
            "/dev/sda",
            "disk/by-id",
            "-s",
            ".hidden",
            "sda\n",
            "sda;cmd",
        ] {
            assert!(!kernel_name_valid(name), "{name:?}");
        }
        assert!(kernel_name_valid("nvme0n1"));
        assert!(kernel_name_valid("dm-0"));
    }

    #[test]
    fn output_cap_is_enforced_before_copying_overflow() {
        let input = vec![0; 8193];
        let mut output = Vec::new();
        assert!(matches!(
            drain(&mut input.as_slice(), &mut output, 8192),
            Err(Error::Process(_))
        ));
        assert_eq!(output.len(), 8192);
    }
}
