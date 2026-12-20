use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::{
    fs::OpenOptions,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Profile {
    #[default]
    Desktop,
    Laptop,
    Nas,
    Server,
    LowPower,
}

impl Profile {
    fn interval(self) -> u64 {
        match self {
            Self::Desktop | Self::Nas => 300,
            Self::Laptop => 900,
            Self::Server => 120,
            Self::LowPower => 1800,
        }
    }
}

#[derive(Default, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Overrides {
    pub profile: Profile,
    pub poll_seconds: Option<u64>,
    pub wake_disks: bool,
    pub retention_days: Option<u32>,
    pub samples_per_device: Option<u32>,
    pub database_mib: Option<u64>,
    pub alert_cooldown_seconds: Option<i64>,
    pub temperature_warning_celsius: Option<i64>,
    pub endurance_warning_percent: Option<u64>,
    pub desktop_notifications: bool,
    pub metrics_port: Option<u16>,
    pub preserve_raw: bool,
    pub allow_scheduled_tests: bool,
}

#[derive(Debug, Serialize)]
pub struct Config {
    pub profile: Profile,
    pub poll_seconds: u64,
    pub wake_disks: bool,
    pub retention_days: u32,
    pub samples_per_device: u32,
    pub database_mib: u64,
    pub alert_cooldown_seconds: i64,
    pub temperature_warning_celsius: i64,
    pub endurance_warning_percent: u64,
    pub desktop_notifications: bool,
    pub metrics_port: Option<u16>,
    pub preserve_raw: bool,
    pub allow_scheduled_tests: bool,
}

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Overrides, Box<dyn std::error::Error>> {
        let Some(path) = path else {
            return Ok(Overrides::default());
        };
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "monitor configuration must be a regular file",
            )
            .into());
        }
        let mut bytes = Vec::new();
        file.take(16_385).read_to_end(&mut bytes)?;
        if bytes.len() > 16_384 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "monitor configuration exceeds 16 KiB",
            )
            .into());
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub fn validate(input: Overrides) -> Result<Self, &'static str> {
        let config = Self {
            profile: input.profile,
            poll_seconds: input.poll_seconds.unwrap_or(input.profile.interval()),
            wake_disks: input.wake_disks,
            retention_days: input.retention_days.unwrap_or(30),
            samples_per_device: input.samples_per_device.unwrap_or(2880),
            database_mib: input.database_mib.unwrap_or(512),
            alert_cooldown_seconds: input.alert_cooldown_seconds.unwrap_or(3600),
            temperature_warning_celsius: input.temperature_warning_celsius.unwrap_or(55),
            endurance_warning_percent: input.endurance_warning_percent.unwrap_or(90),
            desktop_notifications: input.desktop_notifications,
            metrics_port: input.metrics_port,
            preserve_raw: input.preserve_raw,
            allow_scheduled_tests: input.allow_scheduled_tests,
        };
        if config.metrics_port == Some(0)
            || !(5..=86400).contains(&config.poll_seconds)
            || !(1..=3650).contains(&config.retention_days)
            || !(1..=100_000).contains(&config.samples_per_device)
            || !(16..=65536).contains(&config.database_mib)
            || !(0..=604800).contains(&config.alert_cooldown_seconds)
            || !(1..=150).contains(&config.temperature_warning_celsius)
            || !(1..=100).contains(&config.endurance_warning_percent)
        {
            return Err("monitor configuration contains an out-of-range value");
        }
        Ok(config)
    }
}
