use clap::{Args, Subcommand, ValueEnum};
use disk_core::Error;
use disk_storage::{Store, default_path};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Args)]
pub struct HistoryArgs {
    /// Persistent monitoring ID or currently recorded device path.
    device: String,
    #[arg(long)]
    database: Option<PathBuf>,
    #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u32).range(1..=10000))]
    limit: u32,
    /// Include complete stored reports (up to 32 rows).
    #[arg(long)]
    reports: bool,
}

#[derive(Subcommand)]
pub enum Database {
    /// Show the last completed monitoring poll.
    Status(PathArgs),
    /// Map private monitoring identities to numeric metrics labels.
    Inventory(PathArgs),
    /// Export stored alert transitions.
    Alerts {
        #[command(flatten)]
        path: PathArgs,
        #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u32).range(1..=10000))]
        limit: u32,
    },
    /// Export authorized D-Bus operation audit history.
    Audit(PathArgs),
    /// Verify the database and its foreign keys.
    Check(PathArgs),
    /// Write a consistent SQLite backup to a new private file.
    Backup {
        #[command(flatten)]
        path: PathArgs,
        output: PathBuf,
    },
}

#[derive(Args)]
pub struct PathArgs {
    #[arg(long)]
    database: Option<PathBuf>,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Kind {
    Short,
    Extended,
}

#[derive(Subcommand)]
pub enum Schedule {
    /// Queue a one-shot self-test for a disk already seen by monitoring.
    Add {
        #[command(flatten)]
        path: PathArgs,
        device: String,
        #[arg(long = "type", value_enum)]
        kind: Kind,
        /// Delay from now in seconds.
        #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(i64).range(0..=604800))]
        delay: i64,
    },
    /// List queued and retained scheduled tests.
    List(PathArgs),
    /// Cancel a queued test before dispatch.
    Cancel {
        #[command(flatten)]
        path: PathArgs,
        job: i64,
    },
}

fn database(path: Option<&PathBuf>) -> Result<PathBuf, Error> {
    path.cloned()
        .map_or_else(|| default_path().map_err(storage), Ok)
}

fn storage(error: disk_storage::Error) -> Error {
    Error::Process(error.to_string())
}

pub fn history(args: &HistoryArgs) -> Result<(Value, u8), Error> {
    let store = Store::read_only(&database(args.database.as_ref())?).map_err(storage)?;
    Ok((
        Value::Array(
            store
                .history(&args.device, args.limit, args.reports)
                .map_err(storage)?,
        ),
        0,
    ))
}

pub fn maintenance(command: &Database) -> Result<(Value, u8), Error> {
    let path = match command {
        Database::Status(path)
        | Database::Audit(path)
        | Database::Inventory(path)
        | Database::Alerts { path, .. }
        | Database::Check(path)
        | Database::Backup { path, .. } => path,
    };
    let store = Store::read_only(&database(path.database.as_ref())?).map_err(storage)?;
    let value = match command {
        Database::Status(_) => {
            let status = store.status().map_err(storage)?;
            return Ok((
                status
                    .clone()
                    .unwrap_or_else(|| json!({"state":"no_completed_poll"})),
                if status.is_some() { 0 } else { 12 },
            ));
        }
        Database::Inventory(_) => Value::Array(store.monitoring_inventory().map_err(storage)?),
        Database::Audit(_) => Value::Array(store.audit_history(100).map_err(storage)?),
        Database::Alerts { limit, .. } => Value::Array(store.alerts(*limit).map_err(storage)?),
        Database::Check(_) => {
            store.integrity().map_err(storage)?;
            json!({"integrity":"ok"})
        }
        Database::Backup { output, .. } => {
            store.backup(output).map_err(storage)?;
            json!({"backup":output})
        }
    };
    Ok((value, 0))
}

pub fn schedule(command: &Schedule) -> Result<(Value, u8), Error> {
    let path = match command {
        Schedule::Add { path, .. } | Schedule::List(path) | Schedule::Cancel { path, .. } => {
            database(path.database.as_ref())?
        }
    };
    if matches!(command, Schedule::List(_)) {
        let store = Store::read_only(&path).map_err(storage)?;
        let jobs = store.jobs(false, 1000).map_err(storage)?;
        return Ok((
            json!(
                jobs.iter()
                    .map(
                        |job| json!({"id":job.id,"device_id":job.identity,"kind":job.kind,
            "due":job.due,"state":job.state,"updated":job.updated,"outcome":job.outcome})
                    )
                    .collect::<Vec<_>>()
            ),
            0,
        ));
    }
    let now = disk_daemon::timestamp().map_err(|error| Error::Process(error.to_string()))?;
    let store = Store::open_existing(&path).map_err(storage)?;
    let value = match command {
        Schedule::Add {
            device,
            kind,
            delay,
            ..
        } => {
            let kind = match kind {
                Kind::Short => "short",
                Kind::Extended => "extended",
            };
            let id = store
                .schedule(device, now, now.saturating_add(*delay), kind)
                .map_err(storage)?;
            json!({"job":id,"state":"queued","due":now.saturating_add(*delay)})
        }
        Schedule::Cancel { job, .. } => {
            if !store
                .transition(
                    *job,
                    "queued",
                    "cancelled",
                    now,
                    None,
                    Some("cancelled before dispatch"),
                )
                .map_err(storage)?
            {
                return Err(Error::Process(
                    "the scheduled test is no longer queued".into(),
                ));
            }
            json!({"job":job,"state":"cancelled"})
        }
        Schedule::List(_) => return Err(Error::Process("unexpected schedule command".into())),
    };
    Ok((value, 0))
}
