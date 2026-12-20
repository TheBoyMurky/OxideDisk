//! Fixed fio arguments targeting a private anonymous regular file descriptor.
use crate::{Output, Tool, run_command};
use disk_core::Error;

use std::{
    fs::File,
    io,
    os::{
        fd::AsRawFd,
        unix::{fs::MetadataExt, process::CommandExt},
    },
    process::Command,
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Workload {
    Read,
    Write,
    RandRead,
    RandWrite,
}

impl Workload {
    pub fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::RandRead => "randread",
            Self::RandWrite => "randwrite",
        }
    }
    pub fn reading(self) -> bool {
        matches!(self, Self::Read | Self::RandRead)
    }
}

pub struct Job {
    pub workload: Workload,
    pub bytes: u64,
    pub block_size: u32,
    pub depth: u32,
    pub duration_seconds: Option<u32>,
}

impl Job {
    pub fn validate(&self) -> Result<(), Error> {
        if !(16 * 1024 * 1024..=4 * 1024 * 1024 * 1024).contains(&self.bytes)
            || !(512..=1024 * 1024).contains(&self.block_size)
            || !self.block_size.is_power_of_two()
            || !self.bytes.is_multiple_of(u64::from(self.block_size))
            || !(1..=64).contains(&self.depth)
            || self
                .duration_seconds
                .is_some_and(|seconds| !(1..=60).contains(&seconds))
        {
            return Err(Error::InvalidData(
                "invalid benchmark size, block size, queue depth, or duration".into(),
            ));
        }
        Ok(())
    }
}

fn arguments(fd: i32, job: &Job) -> Vec<String> {
    let mut arguments = [
        "--name=oxidedisk".into(),
        "--output-format=json".into(),
        "--eta=never".into(),
        "--ioengine=libaio".into(),
        "--direct=1".into(),
        "--overwrite=1".into(),
        "--thread=1".into(),
        "--numjobs=1".into(),
        "--allow_file_create=0".into(),
        "--lat_percentiles=1".into(),
        "--percentile_list=50:95:99".into(),
        format!("--filename=/proc/self/fd/{fd}"),
        format!("--rw={}", job.workload.name()),
        format!("--size={}", job.bytes),
        format!("--bs={}", job.block_size),
        format!("--iodepth={}", job.depth),
    ]
    .to_vec();
    if let Some(seconds) = job.duration_seconds {
        arguments.extend(["--time_based=1".into(), format!("--runtime={seconds}")]);
    }
    if job.workload.reading() {
        arguments.insert(0, "--readonly".into());
    } else {
        arguments.push("--end_fsync=1".into());
    }
    arguments
}

pub fn run(file: &File, job: &Job) -> Result<Output, Error> {
    job.validate()?;
    let metadata = file.metadata()?;
    // SAFETY: geteuid queries credentials and takes no pointers.
    if !metadata.is_file() || metadata.nlink() != 0 || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err(Error::Process(
            "fio requires a private anonymous regular file".into(),
        ));
    }
    if metadata.len() != job.bytes {
        return Err(Error::InvalidData(
            "benchmark file length differs from requested I/O region".into(),
        ));
    }
    let fd = file.as_raw_fd();
    let mut command = Command::new(Tool::Fio.executable()?);
    command.args(arguments(fd, job));
    // SAFETY: the live descriptor remains owned by the caller. pre_exec only uses
    // async-signal-safe fcntl to make that descriptor available to the child.
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let seconds = job
        .duration_seconds
        .map_or(180, |duration| u64::from(duration) + 30);
    run_command(Tool::Fio, command, Duration::from_secs(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_jobs_allow_only_the_inherited_path_and_use_readonly_mode() {
        let job = Job {
            workload: Workload::RandRead,
            bytes: 16 << 20,
            block_size: 4096,
            depth: 4,
            duration_seconds: Some(3),
        };
        job.validate().unwrap();
        let args = arguments(7, &job);
        assert!(args.contains(&"--readonly".into()));
        assert!(args.contains(&"--filename=/proc/self/fd/7".into()));
        assert!(args.contains(&"--allow_file_create=0".into()));
        assert!(!args.contains(&"--end_fsync=1".into()));
    }
}
