//! Fixed smartctl self-test command grammar.
use crate::{Output, Tool, block::open_verified, run_command, validate};
use disk_core::{Device, Error, Protocol, TestRequest};
use std::{
    ffi::OsString,
    fs::File,
    io,
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::Command,
    time::Duration,
};

#[derive(Clone, Copy)]
pub enum Backend {
    Ata,
    Sat,
    Sat12,
    Sat16,
    Nvme,
}

impl Backend {
    pub fn from_probe(protocol: Protocol, device_type: Option<&str>) -> Option<Self> {
        match (protocol, device_type) {
            (Protocol::Ata, Some("ata")) => Some(Self::Ata),
            (Protocol::Ata, Some("sat")) => Some(Self::Sat),
            (Protocol::Ata, Some("sat,12")) => Some(Self::Sat12),
            (Protocol::Ata, Some("sat,16")) => Some(Self::Sat16),
            (Protocol::Nvme, Some("nvme")) => Some(Self::Nvme),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Ata => "ata",
            Self::Sat => "sat",
            Self::Sat12 => "sat,12",
            Self::Sat16 => "sat,16",
            Self::Nvme => "nvme",
        }
    }
}

pub struct Session<'a> {
    device: &'a Device,
    file: File,
}

impl<'a> Session<'a> {
    pub fn open(device: &'a Device) -> Result<Self, Error> {
        let file = open_verified(device, 0)?;
        lock(&file)?;
        Ok(Self { device, file })
    }

    pub fn execute(&self, backend: Backend, request: TestRequest) -> Result<Output, Error> {
        validate(self.device)?;
        let fd = self.file.as_raw_fd();
        let mut cmd = Command::new(Tool::Smartctl.executable()?);
        cmd.args(arguments(backend, request, fd)?);
        // SAFETY: only async-signal-safe fcntl is used in the pre-exec closure.
        // The child alone clears CLOEXEC on the verified descriptor.
        unsafe {
            cmd.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let output = run_command(Tool::Smartctl, cmd, Duration::from_secs(25));
        validate(self.device)?;
        output
    }
}

pub(crate) fn lock(file: &File) -> Result<(), Error> {
    // SAFETY: flock acts on the live descriptor and takes no data pointer.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::WouldBlock {
            return Err(Error::Process(
                "another OxideDisk diagnostic holds this device".into(),
            ));
        }
        return Err(error.into());
    }
    Ok(())
}

fn arguments(backend: Backend, request: TestRequest, fd: i32) -> Result<Vec<OsString>, Error> {
    let mut args: Vec<OsString> = ["--json=ov", "--device", backend.as_str()]
        .into_iter()
        .map(Into::into)
        .collect();
    let test = match request {
        TestRequest::Short => Some("short".into()),
        TestRequest::Extended => Some("long".into()),
        TestRequest::Conveyance if !matches!(backend, Backend::Nvme) => Some("conveyance".into()),
        TestRequest::Offline if !matches!(backend, Backend::Nvme) => Some("offline".into()),
        TestRequest::Selective {
            first_lba,
            last_lba,
        } if !matches!(backend, Backend::Nvme) && first_lba <= last_lba => {
            args.extend(["--test".into(), "afterselect,off".into()]);
            Some(format!("select,{first_lba}-{last_lba}"))
        }
        TestRequest::Cancel => {
            args.push("--abort".into());
            None
        }
        _ => {
            return Err(Error::InvalidData(
                "unsupported test command for this backend".into(),
            ));
        }
    };
    if let Some(test) = test {
        args.extend(["--test".into(), test.into()]);
    }
    args.extend(["--".into(), format!("/proc/self/fd/{fd}").into()]);
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selective_grammar_limits_scope_and_uses_the_inherited_descriptor() {
        let command = arguments(
            Backend::Sat,
            TestRequest::Selective {
                first_lba: 4,
                last_lba: 8,
            },
            19,
        )
        .unwrap();
        assert_eq!(
            command,
            [
                "--json=ov",
                "--device",
                "sat",
                "--test",
                "afterselect,off",
                "--test",
                "select,4-8",
                "--",
                "/proc/self/fd/19",
            ]
        );
        assert!(
            arguments(
                Backend::Nvme,
                TestRequest::Selective {
                    first_lba: 4,
                    last_lba: 8
                },
                19
            )
            .is_err()
        );
        assert!(Backend::from_probe(Protocol::Ata, Some("sat,auto; --format")).is_none());
    }
}
