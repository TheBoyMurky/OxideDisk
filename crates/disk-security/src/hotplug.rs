//! Treat udev output as a rescan hint. Discovery remains the inventory authority.
use crate::{Tool, nonblocking};
use disk_core::Error;
use std::{
    io::{self, Read},
    process::{Child, ChildStdout, Command, Stdio},
};

pub struct Hotplug {
    child: Child,
    stdout: ChildStdout,
}

impl Hotplug {
    pub fn start() -> Result<Self, Error> {
        let mut child = Command::new(Tool::Udevadm.executable()?)
            .args(["monitor", "--udev", "--subsystem-match=block"])
            .env_clear()
            .env("LC_ALL", "C")
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let pipe = child
            .stdout
            .take()
            .ok_or_else(|| Error::Process("missing udev monitor pipe".into()))
            .and_then(|pipe| {
                nonblocking(&pipe)?;
                Ok(pipe)
            });
        match pipe {
            Ok(stdout) => Ok(Self { child, stdout }),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    pub fn changed(&mut self) -> Result<bool, Error> {
        let mut buffer = [0; 4096];
        let mut changed = false;
        for _ in 0..4 {
            match self.stdout.read(&mut buffer) {
                Ok(0) => return Err(Error::Process("udev monitor exited".into())),
                Ok(_) => changed = true,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(changed)
    }
}

impl Drop for Hotplug {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
