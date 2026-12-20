use clap::{Subcommand, ValueEnum};
use disk_benchmark::{Options, Workload};
use disk_core::Error;
use disk_storage::{Store, default_path};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Clone, Copy, ValueEnum)]
pub enum Pattern {
    Read,
    Write,
    Randread,
    Randwrite,
}

#[derive(Subcommand)]
pub enum Command {
    /// Benchmark a private temporary file on the chosen filesystem.
    Run {
        directory: PathBuf,
        #[arg(long, value_enum, default_value_t = Pattern::Read)]
        workload: Pattern,
        #[arg(long, default_value_t = 128, value_parser = clap::value_parser!(u64).range(16..=4096))]
        size_mib: u64,
        #[arg(long, default_value_t = 4096)]
        block_size: u32,
        #[arg(long, default_value_t = 4)]
        queue_depth: u32,
        #[arg(long, default_value_t = 10)]
        seconds: u32,
        #[arg(long)]
        database: Option<PathBuf>,
        #[arg(long)]
        no_record: bool,
    },
    /// View recorded benchmark results. Use a persistent ID to filter a disk.
    History {
        device_id: Option<String>,
        #[arg(long)]
        database: Option<PathBuf>,
        #[arg(long, default_value_t = 30)]
        limit: u32,
    },
}

pub fn run(command: &Command) -> Result<(Value, u8), Error> {
    match command {
        Command::Run {
            directory,
            workload,
            size_mib,
            block_size,
            queue_depth,
            seconds,
            database,
            no_record,
        } => {
            let path = if *no_record {
                None
            } else {
                Some(
                    database
                        .clone()
                        .map(Ok)
                        .unwrap_or_else(default_path)
                        .map_err(|error| Error::Process(error.to_string()))?,
                )
            };
            let workload = match workload {
                Pattern::Read => Workload::Read,
                Pattern::Write => Workload::Write,
                Pattern::Randread => Workload::RandRead,
                Pattern::Randwrite => Workload::RandWrite,
            };
            let result = disk_benchmark::run(
                directory,
                Options {
                    workload,
                    bytes: size_mib * 1024 * 1024,
                    block_size: *block_size,
                    queue_depth: *queue_depth,
                    duration_seconds: *seconds,
                },
            )?;
            let saved = path
                .as_deref()
                .map(|path| disk_benchmark::record(path, &result))
                .transpose();
            let code = if saved.is_err() { 3 } else { 0 };
            let error = saved.err().map(|error| error.to_string());
            Ok((json!({"result":result,"record_error":error}), code))
        }
        Command::History {
            device_id,
            database,
            limit,
        } => {
            let path = database
                .clone()
                .map(Ok)
                .unwrap_or_else(default_path)
                .map_err(|error| Error::Process(error.to_string()))?;
            let store =
                Store::read_only(&path).map_err(|error| Error::Process(error.to_string()))?;
            Ok((
                Value::Array(
                    store
                        .benchmarks(device_id.as_deref(), *limit)
                        .map_err(|error| Error::Process(error.to_string()))?,
                ),
                0,
            ))
        }
    }
}
