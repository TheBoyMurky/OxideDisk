//! SQLite monitoring history. Each mutation uses bound values and a dedicated connection.
use disk_core::{
    Device,
    monitoring::{AlertEvent, Condition, Metrics},
};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};

const APPLICATION: i64 = 0x4f584449;
const VERSION: i64 = 2;
const MAX_ROWS: u32 = 10_000;
const MIN_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Sql(rusqlite::Error),
    Json(serde_json::Error),
    Policy(&'static str),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Sql(error) => error.fmt(f),
            Self::Json(error) => error.fmt(f),
            Self::Policy(reason) => f.write_str(reason),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sql(error)
    }
}
impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

pub fn default_path() -> Result<PathBuf, Error> {
    if let Some(directory) = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Ok(directory.join("oxidedisk/history.sqlite3"));
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|path| path.join(".local/state/oxidedisk/history.sqlite3"))
        .ok_or(Error::Policy(
            "set XDG_STATE_HOME or supply an absolute database path",
        ))
}

fn private_parent(path: &Path, create: bool) -> Result<&Path, Error> {
    let parent = path
        .parent()
        .filter(|path| path.is_absolute())
        .ok_or(Error::Policy("database and backup paths must be absolute"))?;
    if create && !parent.exists() {
        if let Some(ancestors) = parent.parent() {
            fs::create_dir_all(ancestors)?;
        }
        match fs::DirBuilder::new().mode(0o700).create(parent) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    let metadata = fs::symlink_metadata(parent)?;
    // SAFETY: geteuid queries the process credentials and takes no arguments.
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err(Error::Policy(
            "use a private database directory owned by the current user (mode 0700)",
        ));
    }
    Ok(parent)
}

fn private_file(path: &Path, create: bool, exclusive: bool) -> Result<File, Error> {
    private_parent(path, create)?;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    if exclusive {
        options.create_new(true);
    } else {
        options.create(create);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    // SAFETY: geteuid queries the process credentials and takes no arguments.
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
    {
        return Err(Error::Policy(
            "database and backup files must be private regular files owned by the current user",
        ));
    }
    Ok(file)
}

/// Hold one collector lock per database. History readers and schedule writers use SQLite locks.
pub struct CollectorLock(#[allow(dead_code)] File);

impl CollectorLock {
    pub fn acquire(database: &Path) -> Result<Self, Error> {
        let mut path = database.as_os_str().to_os_string();
        path.push(".collector.lock");
        let lock = private_file(Path::new(&path), true, false)?;
        // SAFETY: flock acts on the live descriptor without accessing memory.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
            let error = io::Error::last_os_error();
            return if error.kind() == io::ErrorKind::WouldBlock {
                Err(Error::Policy(
                    "another collector already owns this database",
                ))
            } else {
                Err(error.into())
            };
        }
        Ok(Self(lock))
    }
}

pub struct Store {
    connection: Connection,
}

impl Store {
    pub fn open(path: &Path, max_bytes: u64) -> Result<Self, Error> {
        private_file(path, true, false)?;
        Self::configure(
            Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )?,
            max_bytes,
        )
    }

    pub fn open_existing(path: &Path) -> Result<Self, Error> {
        private_file(path, false, false)?;
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        Self::pragmas(&connection)?;
        if schema(&connection)? != (APPLICATION, VERSION) {
            return Err(Error::Policy(
                "unrecognized or unsupported OxideDisk history schema",
            ));
        }
        let config: Option<String> = connection
            .query_row(
                "SELECT config_json FROM config_change ORDER BY row_id DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let limit = config
            .as_deref()
            .map(serde_json::from_str::<Value>)
            .transpose()?
            .and_then(|config| config["database_mib"].as_i64());
        if let Some(limit) = limit.filter(|limit| (16..=65536).contains(limit)) {
            let page_size: i64 =
                connection.pragma_query_value(None, "page_size", |row| row.get(0))?;
            connection.pragma_update(None, "max_page_count", limit * 1024 * 1024 / page_size)?;
        }
        Ok(Self { connection })
    }

    pub fn read_only(path: &Path) -> Result<Self, Error> {
        private_file(path, false, false)?;
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        Self::pragmas(&connection)?;
        if schema(&connection)? != (APPLICATION, VERSION) {
            return Err(Error::Policy(
                "unrecognized or unsupported OxideDisk history schema",
            ));
        }
        Ok(Self { connection })
    }

    fn pragmas(connection: &Connection) -> Result<(), Error> {
        if rusqlite::version_number() < 3_037_000 {
            return Err(Error::Policy("monitoring requires SQLite 3.37 or later"));
        }
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")?;
        Ok(())
    }

    fn configure(mut connection: Connection, max_bytes: u64) -> Result<Self, Error> {
        if !(MIN_BYTES..=64 * 1024 * 1024 * 1024).contains(&max_bytes) {
            return Err(Error::Policy(
                "database limit must be between 16 MiB and 64 GiB",
            ));
        }
        Self::pragmas(&connection)?;
        if schema(&connection)? == (0, 0)
            && connection.query_row("SELECT count(*) FROM sqlite_schema", [], |row| {
                row.get::<_, i64>(0)
            })? == 0
        {
            connection.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        }
        let migration = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (application, version) = schema(&migration)?;
        match (application, version) {
            (0, 0) => {
                let objects: i64 =
                    migration
                        .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))?;
                if objects != 0 {
                    return Err(Error::Policy(
                        "refusing to initialize a nonempty foreign database",
                    ));
                }
                migration.execute_batch(include_str!("../migrations/001.sql"))?;
                migration.pragma_update(None, "application_id", APPLICATION)?;
            }
            (APPLICATION, 1..=VERSION) => {}
            _ => {
                return Err(Error::Policy(
                    "unrecognized or unsupported OxideDisk history schema",
                ));
            }
        }
        if version < 2 {
            migration.execute_batch(include_str!("../migrations/002.sql"))?;
            migration.pragma_update(None, "user_version", VERSION)?;
        }
        migration.commit()?;
        let page_size: u64 = connection.pragma_query_value(None, "page_size", |row| row.get(0))?;
        let page_count: u64 =
            connection.pragma_query_value(None, "page_count", |row| row.get(0))?;
        let maximum = max_bytes / page_size;
        if page_count <= maximum {
            connection.pragma_update(None, "max_page_count", maximum)?;
        } else {
            connection.pragma_update(None, "max_page_count", page_count)?;
        }
        Ok(Self { connection })
    }

    pub fn cycle(&mut self) -> Result<Cycle<'_>, Error> {
        Ok(Cycle(self.connection.transaction_with_behavior(
            TransactionBehavior::Immediate,
        )?))
    }

    pub fn retention(&mut self, cutoff: i64, samples_per_disk: u32) -> Result<(), Error> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for table in [
            "sample",
            "alert_event",
            "config_change",
            "benchmark",
            "operation_audit",
        ] {
            transaction.execute(&format!("DELETE FROM {table} WHERE time < ?1"), [cutoff])?;
        }
        transaction.execute("DELETE FROM sample WHERE row_id IN (SELECT row_id FROM
            (SELECT row_id, row_number() OVER (PARTITION BY device ORDER BY time DESC, row_id DESC) AS position FROM sample)
            WHERE position > ?1)", [samples_per_disk.max(1)])?;
        transaction.execute(
            "DELETE FROM scheduled_test WHERE updated < ?1 AND state IN
            ('complete','cancelled','rejected','uncertain')",
            [cutoff],
        )?;
        transaction.execute("DELETE FROM device WHERE present=0 AND seen < ?1
            AND row_id NOT IN (SELECT device FROM scheduled_test WHERE state IN ('queued','dispatching','running'))", [cutoff])?;
        transaction.commit()?;
        self.prune_under_budget()?;
        self.connection
            .execute_batch("PRAGMA incremental_vacuum(512);")?;
        Ok(())
    }

    fn prune_under_budget(&self) -> Result<(), Error> {
        let limit: u64 = self
            .connection
            .pragma_query_value(None, "max_page_count", |row| row.get(0))?;
        let effective_pages = || -> Result<u64, Error> {
            let pages: u64 = self
                .connection
                .pragma_query_value(None, "page_count", |row| row.get(0))?;
            let free: u64 = self
                .connection
                .pragma_query_value(None, "freelist_count", |row| row.get(0))?;
            Ok(pages.saturating_sub(free))
        };
        for _ in 0..128 {
            if effective_pages()? <= limit * 85 / 100 {
                break;
            }
            let removed = self.connection.execute(
                "DELETE FROM sample WHERE row_id IN (
                    SELECT row_id FROM sample ORDER BY time, row_id LIMIT 128)",
                [],
            )?;
            if removed == 0 {
                break;
            }
        }
        Ok(())
    }

    pub fn history_optional(
        &self,
        identity: &str,
        limit: u32,
        include_raw: bool,
    ) -> Result<Option<Vec<Value>>, Error> {
        let exists: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM device WHERE identity=?1)",
            [identity],
            |row| row.get(0),
        )?;
        if exists {
            self.history(identity, limit, include_raw).map(Some)
        } else {
            Ok(None)
        }
    }

    pub fn history(
        &self,
        selector: &str,
        limit: u32,
        include_raw: bool,
    ) -> Result<Vec<Value>, Error> {
        let device = resolve(&self.connection, selector)?;
        let mut statement = self.connection.prepare(
            "SELECT time, collection, health, metrics_json, CASE WHEN ?2 THEN report_json END
             FROM sample WHERE device=?1 ORDER BY time DESC, row_id DESC LIMIT ?3",
        )?;
        let mut rows = statement.query(params![
            device,
            include_raw,
            limit.clamp(1, if include_raw { 32 } else { MAX_ROWS })
        ])?;
        let mut result = vec![];
        while let Some(row) = rows.next()? {
            let metrics: Option<String> = row.get(3)?;
            let report: Option<String> = row.get(4)?;
            result.push(
                json!({"time": row.get::<_, i64>(0)?, "collection": row.get::<_, String>(1)?,
                "health": row.get::<_, String>(2)?,
                "metrics": metrics.as_deref().map(serde_json::from_str::<Value>).transpose()?,
                "report": report.as_deref().map(serde_json::from_str::<Value>).transpose()?}),
            );
        }
        Ok(result)
    }

    pub fn status(&self) -> Result<Option<Value>, Error> {
        Ok(self
            .connection
            .query_row(
                "SELECT time, devices, failures, skipped FROM cycle_state",
                [],
                |row| {
                    Ok(
                        json!({"time": row.get::<_, i64>(0)?, "devices": row.get::<_, u32>(1)?,
                "failures": row.get::<_, u32>(2)?, "skipped": row.get::<_, u32>(3)?}),
                    )
                },
            )
            .optional()?)
    }

    pub fn alerts(&self, limit: u32) -> Result<Vec<Value>, Error> {
        let mut query = self.connection.prepare("SELECT e.time, d.identity, e.rule, e.severity, e.state
            FROM alert_event e JOIN device d ON d.row_id=e.device ORDER BY e.time DESC, e.row_id DESC LIMIT ?1")?;
        Ok(query.query_map([limit.clamp(1, MAX_ROWS)], |row| Ok(json!({
            "time": row.get::<_, i64>(0)?, "device_id": row.get::<_, String>(1)?,
            "rule": row.get::<_, String>(2)?, "severity": row.get::<_, String>(3)?, "state": row.get::<_, String>(4)?
        })))?.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn integrity(&self) -> Result<(), Error> {
        let integrity: String = self
            .connection
            .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
        let foreign_keys: Option<i64> = self
            .connection
            .query_row("PRAGMA foreign_key_check", [], |row| row.get(1))
            .optional()?;
        if integrity != "ok" || foreign_keys.is_some() {
            return Err(Error::Policy("SQLite consistency check failed"));
        }
        Ok(())
    }

    pub fn backup(&self, path: &Path) -> Result<(), Error> {
        private_file(path, true, true)?;
        let mut destination = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        let result = (|| {
            let backup = rusqlite::backup::Backup::new(&self.connection, &mut destination)?;
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            loop {
                match backup.step(128) {
                    Ok(rusqlite::backup::StepResult::Done) => break Ok(()),
                    Ok(_) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Ok(_) => break Err(Error::Policy("SQLite backup timed out")),
                    Err(error) => break Err(error.into()),
                }
            }
        })();
        drop(destination);
        if result.is_err() {
            fs::remove_file(path)?;
        }
        result
    }
}

fn schema(connection: &Connection) -> Result<(i64, i64), Error> {
    Ok((
        connection.pragma_query_value(None, "application_id", |row| row.get(0))?,
        connection.pragma_query_value(None, "user_version", |row| row.get(0))?,
    ))
}

fn resolve(connection: &Connection, selector: &str) -> Result<i64, Error> {
    let exact = connection
        .query_row(
            "SELECT row_id FROM device WHERE identity=?1",
            [selector],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(device) = exact {
        return Ok(device);
    }
    let mut statement =
        connection.prepare("SELECT row_id FROM device WHERE path=?1 AND present=1 LIMIT 2")?;
    let mut rows = statement.query([selector])?;
    let first = rows.next()?.map(|row| row.get(0)).transpose()?;
    match (first, rows.next()?) {
        (Some(id), None) => Ok(id),
        _ => Err(Error::Policy(
            "device is unknown or ambiguous; use its monitoring identity",
        )),
    }
}

pub struct Cycle<'a>(Transaction<'a>);

pub struct Sample<'a> {
    pub collection: &'a str,
    pub health: &'a str,
    pub metrics: Option<&'a Metrics>,
    pub report: Option<&'a Value>,
}

impl Cycle<'_> {
    pub fn inventory(&self, key: &str, device: &Device, now: i64) -> Result<i64, Error> {
        let document = serde_json::to_string(device)?;
        self.0.execute("INSERT INTO device(identity,path,inventory_json,present,seen) VALUES(?1,?2,?3,1,?4)
            ON CONFLICT(identity) DO UPDATE SET path=excluded.path,inventory_json=excluded.inventory_json,present=1,seen=excluded.seen",
            params![key, device.path.to_string_lossy(), document, now])?;
        resolve(&self.0, key)
    }

    pub fn present(&self) -> Result<Vec<i64>, Error> {
        let mut query = self
            .0
            .prepare("SELECT row_id FROM device WHERE present=1")?;
        Ok(query
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn disconnected(&self, row: i64) -> Result<(), Error> {
        self.0
            .execute("UPDATE device SET present=0 WHERE row_id=?1", [row])?;
        Ok(())
    }

    pub fn previous(&self, device: i64) -> Result<Option<Metrics>, Error> {
        let body: Option<String> = self
            .0
            .query_row(
                "SELECT metrics_json FROM sample WHERE device=?1 AND metrics_json IS NOT NULL
            ORDER BY time DESC, row_id DESC LIMIT 1",
                [device],
                |row| row.get(0),
            )
            .optional()?;
        Ok(body.as_deref().map(serde_json::from_str).transpose()?)
    }

    pub fn sample(&self, device: i64, time: i64, sample: Sample<'_>) -> Result<(), Error> {
        self.0.execute("INSERT INTO sample(device,time,collection,health,metrics_json,report_json) VALUES (?1,?2,?3,?4,?5,?6)",
            params![device,time,sample.collection,sample.health,sample.metrics.map(serde_json::to_string).transpose()?,
                sample.report.map(serde_json::to_string).transpose()?])?;
        Ok(())
    }

    pub fn condition(
        &self,
        device: i64,
        time: i64,
        condition: &Condition,
        cooldown: i64,
    ) -> Result<Option<AlertEvent>, Error> {
        let Some(active) = condition.active else {
            return Ok(None);
        };
        let previous: Option<(bool, bool, Option<i64>)> = self
            .0
            .query_row(
                "SELECT active,notified,last_raised FROM alert
            WHERE device=?1 AND rule=?2",
                params![device, condition.rule],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (was_active, notified, last) = previous.unwrap_or_default();
        if !active && !was_active {
            return Ok(None);
        }
        if active && was_active && notified {
            return Ok(None);
        }
        let state = if active && last.is_none_or(|last| time.saturating_sub(last) >= cooldown) {
            Some("raised")
        } else if !active && notified {
            Some("recovered")
        } else {
            None
        };
        let notified = active && state == Some("raised");
        let last = if notified { Some(time) } else { last };
        let severity = condition.severity.as_str();
        self.0.execute("INSERT INTO alert(device,rule,severity,active,notified,last_raised) VALUES(?1,?2,?3,?4,?5,?6)
            ON CONFLICT(device,rule) DO UPDATE SET severity=excluded.severity, active=excluded.active,
            notified=excluded.notified, last_raised=excluded.last_raised",
            params![device,condition.rule,severity,active,notified,last])?;
        if let Some(state) = state {
            self.0.execute(
                "INSERT INTO alert_event(device,time,rule,severity,state) VALUES(?1,?2,?3,?4,?5)",
                params![device, time, condition.rule, severity, state],
            )?;
            return Ok(Some(AlertEvent {
                time,
                device_row: device,
                rule: condition.rule.into(),
                severity: severity.into(),
                state,
            }));
        }
        Ok(None)
    }

    pub fn status(&self, now: i64, devices: u32, failures: u32, skipped: u32) -> Result<(), Error> {
        self.0.execute(
            "INSERT INTO cycle_state VALUES(1,?1,?2,?3,?4)
            ON CONFLICT(singleton) DO UPDATE SET time=excluded.time,devices=excluded.devices,
            failures=excluded.failures,skipped=excluded.skipped",
            params![now, devices, failures, skipped],
        )?;
        Ok(())
    }

    pub fn commit(self) -> Result<(), Error> {
        Ok(self.0.commit()?)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub id: i64,
    pub identity: String,
    pub kind: String,
    pub due: i64,
    pub state: String,
    pub updated: i64,
    pub drive_signature: String,
    pub baseline: Option<String>,
    pub outcome: Option<String>,
}

impl Store {
    pub fn record_config(&self, now: i64, config: &impl Serialize) -> Result<(), Error> {
        let body = serde_json::to_string(config)?;
        self.connection.execute("INSERT INTO config_change(time,config_json)
            SELECT ?1,?2 WHERE ?2 IS NOT (SELECT config_json FROM config_change ORDER BY row_id DESC LIMIT 1)", params![now,body])?;
        Ok(())
    }

    pub fn schedule(&self, selector: &str, now: i64, due: i64, kind: &str) -> Result<i64, Error> {
        let device = resolve(&self.connection, selector)?;
        let (identity, doc): (String, String) = self.connection.query_row(
            "SELECT identity,inventory_json FROM device WHERE row_id=?1 AND present=1",
            [device],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let stored: Value = serde_json::from_str(&doc)?;
        if identity.starts_with("attachment:") || stored["persistent_id"] != true {
            return Err(Error::Policy(
                "scheduled tests require an unambiguous persistent disk identifier",
            ));
        }
        let signature = drive_signature(&stored)?;
        self.connection.execute(
            "INSERT INTO scheduled_test(device,due,kind,identity_json,state,updated)
            VALUES(?1,?2,?3,?4,'queued',?5)",
            params![device, due, kind, signature, now],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    pub fn jobs(&self, active_only: bool, limit: u32) -> Result<Vec<Job>, Error> {
        let mut statement = self.connection.prepare("SELECT j.row_id,d.identity,j.kind,j.due,j.state,j.updated,
            j.identity_json,j.baseline_json,j.outcome FROM scheduled_test j JOIN device d ON d.row_id=j.device
            WHERE NOT ?1 OR j.state IN ('queued','dispatching','running') ORDER BY j.due,j.row_id LIMIT ?2")?;
        Ok(statement
            .query_map(params![active_only, limit.clamp(1, MAX_ROWS)], |row| {
                Ok(Job {
                    id: row.get(0)?,
                    identity: row.get(1)?,
                    kind: row.get(2)?,
                    due: row.get(3)?,
                    state: row.get(4)?,
                    updated: row.get(5)?,
                    drive_signature: row.get(6)?,
                    baseline: row.get(7)?,
                    outcome: row.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn transition(
        &self,
        id: i64,
        expected: &str,
        state: &str,
        now: i64,
        baseline: Option<&str>,
        outcome: Option<&str>,
    ) -> Result<bool, Error> {
        Ok(self.connection.execute("UPDATE scheduled_test SET state=?1,updated=?2,baseline_json=coalesce(?3,baseline_json),outcome=?4
            WHERE row_id=?5 AND state=?6", params![state,now,baseline,outcome,id,expected])? == 1)
    }

    pub fn recover_dispatches(&self, now: i64) -> Result<usize, Error> {
        Ok(self.connection.execute("UPDATE scheduled_test SET state='uncertain',updated=?1,outcome='service restarted during dispatch'
            WHERE state='dispatching'", [now])?)
    }
}

pub fn drive_signature(device: &Value) -> Result<String, Error> {
    if !device["model"].is_string()
        || !device["capacity_bytes"].is_u64()
        || (!device["serial"].is_string() && !device["wwn"].is_string())
    {
        return Err(Error::Policy(
            "scheduled tests require disk geometry, model, and a serial number or WWN",
        ));
    }
    Ok(json!([
        device["model"],
        device["capacity_bytes"],
        device["serial"],
        device["wwn"]
    ])
    .to_string())
}

/// Export-safe identity and current observations. Device paths are deliberately omitted.
pub struct MetricDisk {
    pub row: i64,
    pub collection: Option<String>,
    pub health: Option<String>,
    pub attempted: Option<i64>,
    pub values: Option<Metrics>,
}

impl Store {
    /// Private inventory lookup for metrics labels and device history.
    pub fn monitoring_inventory(&self) -> Result<Vec<Value>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT m.export_id,d.identity,d.path,d.present FROM device d
             JOIN metric_device m ON m.device=d.row_id ORDER BY d.present DESC,m.export_id LIMIT 4096"
        )?;
        Ok(statement
            .query_map([], |row| {
                Ok(json!({
                    "metric_id": row.get::<_,i64>(0)?, "device_id": row.get::<_,String>(1)?,
                    "path": row.get::<_,String>(2)?, "present": row.get::<_,bool>(3)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn metrics(&self) -> Result<Vec<MetricDisk>, Error> {
        let mut query = self.connection.prepare(
            "SELECT m.export_id, s.collection, s.health,
                (SELECT time FROM sample WHERE device=d.row_id AND collection!='deferred'
                 ORDER BY time DESC, row_id DESC LIMIT 1), s.metrics_json
             FROM device d JOIN metric_device m ON m.device=d.row_id LEFT JOIN sample s ON s.row_id=(
                 SELECT row_id FROM sample WHERE device=d.row_id ORDER BY time DESC, row_id DESC LIMIT 1
             ) WHERE d.present=1 ORDER BY m.export_id LIMIT 4096",
        )?;
        let mut rows = query.query([])?;
        let mut disks = Vec::new();
        while let Some(row) = rows.next()? {
            let metrics: Option<String> = row.get(4)?;
            disks.push(MetricDisk {
                row: row.get(0)?,
                collection: row.get(1)?,
                health: row.get(2)?,
                attempted: row.get(3)?,
                values: metrics.as_deref().map(serde_json::from_str).transpose()?,
            });
        }
        Ok(disks)
    }

    pub fn save_benchmark(
        &self,
        time: i64,
        identity: Option<&str>,
        workload: &str,
        report: &impl Serialize,
    ) -> Result<(), Error> {
        let report = serde_json::to_string(report)?;
        if report.len() > 64 * 1024 {
            return Err(Error::Policy("benchmark report exceeds 64 KiB"));
        }
        self.connection.execute(
            "INSERT INTO benchmark(time,identity,workload,report_json) VALUES(?1,?2,?3,?4)",
            params![time, identity, workload, report],
        )?;
        Ok(())
    }

    pub fn benchmarks(&self, identity: Option<&str>, limit: u32) -> Result<Vec<Value>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT time,identity,workload,report_json FROM benchmark
             WHERE (?1 IS NULL OR identity=?1) ORDER BY time DESC,row_id DESC LIMIT ?2",
        )?;
        let mut rows = statement.query(params![identity, limit.clamp(1, 500)])?;
        let mut result = vec![];
        while let Some(row) = rows.next()? {
            let report: String = row.get(3)?;
            result.push(json!({"time":row.get::<_,i64>(0)?,"device_id":row.get::<_,Option<String>>(1)?,
                "workload":row.get::<_,String>(2)?,"report":serde_json::from_str::<Value>(&report)?}));
        }
        Ok(result)
    }
}

impl Store {
    pub fn audit_operation(
        &self,
        time: i64,
        uid: u32,
        operation: &str,
        phase: &str,
        operation_id: Option<i64>,
    ) -> Result<i64, Error> {
        let transaction = self.connection.unchecked_transaction()?;
        transaction.execute("INSERT INTO operation_audit(time,actor_uid,operation,phase,operation_id) VALUES(?1,?2,?3,?4,?5)",
            params![time,uid,operation,phase,operation_id])?;
        let row_id = transaction.last_insert_rowid();
        transaction.execute(
            "DELETE FROM operation_audit WHERE row_id<?1",
            [row_id.saturating_sub(9_999)],
        )?;
        transaction.commit()?;
        Ok(row_id)
    }

    pub fn audit_history(&self, limit: u32) -> Result<Vec<Value>, Error> {
        let mut statement = self.connection.prepare(
            "SELECT time,actor_uid,operation,phase,coalesce(operation_id,row_id) FROM operation_audit
            ORDER BY row_id DESC LIMIT ?1",
        )?;
        Ok(statement
            .query_map([limit.clamp(1, 1000)], |row| {
                Ok(json!({
                    "time":row.get::<_,i64>(0)?, "actor_uid":row.get::<_,u32>(1)?,
                    "operation":row.get::<_,String>(2)?, "phase":row.get::<_,String>(3)?, "operation_id":row.get::<_,i64>(4)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_four_migration_preserves_observations_and_metrics_ids_are_not_reused() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../migrations/001.sql"))
            .unwrap();
        connection
            .pragma_update(None, "application_id", APPLICATION)
            .unwrap();
        connection.pragma_update(None, "user_version", 1).unwrap();
        connection.execute_batch(
            r#"INSERT INTO device VALUES(1,'fixture','/dev/sdz','{}',1,100);
             INSERT INTO sample VALUES(1,1,100,'complete','critical','{"pending_sectors":369}',NULL);"#
        ).unwrap();
        let store = Store::configure(connection, MIN_BYTES).unwrap();
        let metrics = store.metrics().unwrap();
        let first = metrics[0].row;
        assert_eq!(
            metrics[0].values.as_ref().unwrap().pending_sectors,
            Some(369)
        );
        assert_eq!(
            store.history("fixture", 1, false).unwrap()[0]["health"],
            "critical"
        );
        assert_eq!(store.monitoring_inventory().unwrap()[0]["metric_id"], first);
        store.connection.execute_batch(
            "DELETE FROM device; INSERT INTO device VALUES(1,'replacement','/dev/sdz','{}',1,200);"
        ).unwrap();
        let metrics = store.metrics().unwrap();
        assert_ne!(metrics[0].row, first);
        assert!(metrics[0].values.is_none());
        store.integrity().unwrap();
    }

    #[test]
    fn migration_is_atomic_and_rejects_foreign_or_future_databases() {
        let store = Store::configure(Connection::open_in_memory().unwrap(), MIN_BYTES).unwrap();
        assert_eq!(schema(&store.connection).unwrap(), (APPLICATION, VERSION));
        assert_eq!(
            store
                .connection
                .pragma_query_value(None, "auto_vacuum", |row| row.get::<_, u32>(0))
                .unwrap(),
            2
        );
        store.integrity().unwrap();
        let foreign = Connection::open_in_memory().unwrap();
        foreign
            .execute_batch("CREATE TABLE unrelated(value TEXT);")
            .unwrap();
        assert!(matches!(
            Store::configure(foreign, MIN_BYTES),
            Err(Error::Policy(_))
        ));
        let future = Connection::open_in_memory().unwrap();
        future
            .pragma_update(None, "application_id", APPLICATION)
            .unwrap();
        future
            .pragma_update(None, "user_version", VERSION + 1)
            .unwrap();
        assert!(matches!(
            Store::configure(future, MIN_BYTES),
            Err(Error::Policy(_))
        ));
    }

    #[test]
    fn rolled_back_cycle_cannot_publish_an_alert() {
        let mut store = Store::configure(Connection::open_in_memory().unwrap(), MIN_BYTES).unwrap();
        store
            .connection
            .execute(
                "INSERT INTO device VALUES(1,'disk','/dev/sdz','{}',1,1)",
                [],
            )
            .unwrap();
        let condition = Condition {
            rule: "test",
            active: Some(true),
            severity: disk_core::monitoring::Severity::Warning,
        };
        {
            let cycle = store.cycle().unwrap();
            let raised = cycle.condition(1, 10, &condition, 30).unwrap().unwrap();
            assert_eq!(raised.state, "raised");
        }
        assert!(store.alerts(10).unwrap().is_empty());
        let cycle = store.cycle().unwrap();
        assert!(cycle.condition(1, 11, &condition, 30).unwrap().is_some());
        cycle.commit().unwrap();
        assert_eq!(store.alerts(10).unwrap().len(), 1);
    }
}
