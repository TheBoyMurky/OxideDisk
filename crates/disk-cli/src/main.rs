mod benchmark;
mod monitoring;
mod self_test;
mod surface;

use clap::{Parser, Subcommand, ValueEnum};
use disk_core::{Collection, DeviceKind, Discovery, Error, Health, Inspection, Report};
use disk_discovery::LinuxDiscovery;
use disk_health::Policy;
use disk_security::Tool;
use disk_smart::Smartctl;
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal, Write},
    process::ExitCode,
};

#[derive(Parser)]
#[command(
    name = "oxidedisk",
    version,
    about = "Linux storage health and diagnostics"
)]
struct Args {
    #[arg(long, global = true, value_enum, default_value_t = Format::Table)]
    format: Format,

    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Table,
    Json,
    Csv,
}

#[derive(Subcommand)]
enum Command {
    /// List whole physical and virtual disks; use --all for full block inventory.
    List {
        #[arg(long)]
        all: bool,
    },
    /// Show device and collection information.
    Inspect(Target),
    /// Evaluate SMART health and emit the documented health exit code.
    Health(Target),
    /// Show diagnostic attributes, log data and capabilities.
    Smart(Target),
    /// Show device error and self-test logs.
    Errors(Target),
    /// Export device inventory, diagnostics, evidence and raw smartctl JSON.
    Report(Target),
    /// Check required executable locations and Linux sysfs access.
    Doctor,
    /// Export Prometheus text from the local monitoring database.
    Metrics {
        #[arg(long)]
        database: Option<std::path::PathBuf>,
    },
    /// Run file-based storage benchmarks and query recorded results.
    Benchmark {
        #[command(subcommand)]
        command: benchmark::Command,
    },
    /// Run the background collector in the foreground.
    Monitor(disk_daemon::runtime::MonitorArgs),
    /// Export stored monitoring history.
    History(monitoring::HistoryArgs),
    /// Check, back up, or query the monitoring database.
    Database {
        #[command(subcommand)]
        command: monitoring::Database,
    },
    /// Queue, list, or cancel a scheduled device self-test.
    Schedule {
        #[command(subcommand)]
        command: monitoring::Schedule,
    },
    /// Verify a logical block range with sequential direct reads.
    Scan(surface::ScanArgs),
    /// Manage supported device self-tests.
    Test {
        #[command(subcommand)]
        command: self_test::TestCommand,
    },
}

#[derive(clap::Args)]
struct Target {
    /// Exact path or identifier from list.
    device: String,
    #[arg(long, default_value_t = 55, value_parser = clap::value_parser!(i64).range(1..=150))]
    temperature_warning: i64,
    #[arg(long, default_value_t = 90, value_parser = clap::value_parser!(u64).range(1..=100))]
    endurance_warning: u64,
    #[arg(long)]
    recommend_professional_recovery: bool,
    /// Use the installed Polkit-authorized D-Bus inspection service.
    #[arg(long)]
    via_system_service: bool,
    /// Allow the system service to ask Polkit for an interactive authorization.
    #[arg(long, requires = "via_system_service")]
    authorize: bool,
}

fn inspect(target: &Target) -> Result<Report, Error> {
    let assessor = Policy {
        temperature_warning_celsius: target.temperature_warning,
        endurance_warning_percent: target.endurance_warning,
        recommend_professional_recovery: target.recommend_professional_recovery,
    };
    if target.via_system_service {
        Inspection {
            discovery: LinuxDiscovery,
            diagnostics: disk_ipc::SystemDiagnostics {
                interactive: target.authorize,
            },
            assessor,
        }
        .inspect(&target.device)
    } else {
        Inspection {
            discovery: LinuxDiscovery,
            diagnostics: Smartctl,
            assessor,
        }
        .inspect(&target.device)
    }
}

fn status(report: &Report, health_command: bool) -> u8 {
    if health_command {
        match report.assessment.health {
            Health::Warning | Health::Degraded => return 10,
            Health::Critical | Health::Failed => return 11,
            Health::Unknown | Health::Unsupported => return 12,
            Health::Healthy => {}
        }
    }
    match report.diagnostics.collection {
        Collection::Complete => 0,
        Collection::Partial | Collection::Unsupported => 12,
        Collection::Unavailable => 3,
    }
}

fn run(args: Args) -> Result<(Value, u8), Error> {
    let result = match &args.command {
        Command::Benchmark { command } => return benchmark::run(command),
        Command::Metrics { .. } => {
            return Err(Error::Process("metrics export requires text output".into()));
        }
        Command::Monitor(monitor) => {
            disk_daemon::runtime::run(monitor)
                .map_err(|error| Error::Process(error.to_string()))?;
            return Ok((json!({"monitor":"stopped"}), 0));
        }
        Command::History(args) => return monitoring::history(args),
        Command::Database { command } => return monitoring::maintenance(command),
        Command::Schedule { command } => return monitoring::schedule(command),
        Command::Test { command } => return self_test::run(command),
        Command::Scan(scan) => return surface::run(scan, io::stderr().is_terminal()),
        Command::List { all } => {
            let devices = LinuxDiscovery.discover()?;
            let devices: Vec<_> = devices
                .into_iter()
                .filter(|device| {
                    *all || matches!(
                        device.kind,
                        DeviceKind::Physical | DeviceKind::Virtual | DeviceKind::UnknownDisk
                    )
                })
                .collect();
            (serde_json::to_value(devices)?, 0)
        }
        Command::Doctor => {
            let lsblk = Tool::Lsblk.executable();
            let smartctl = Tool::Smartctl.executable();
            let sysfs = std::fs::read_dir("/sys/class/block").is_ok();
            let code = u8::from(lsblk.is_err() || smartctl.is_err() || !sysfs) * 3;
            (
                json!({
                    "lsblk": lsblk.ok(), "smartctl": smartctl.ok(), "sysfs": sysfs,
                    "checks_device_permissions": false,
                }),
                code,
            )
        }
        Command::Inspect(target)
        | Command::Health(target)
        | Command::Smart(target)
        | Command::Errors(target)
        | Command::Report(target) => {
            let mut report = inspect(target)?;
            let code = status(&report, matches!(args.command, Command::Health(_)));
            let data = match args.command {
                Command::Inspect(_) => json!({
                    "device": report.device, "protocol": report.diagnostics.protocol,
                    "collection": report.diagnostics.collection, "messages": report.diagnostics.messages,
                    "rotation_rpm": report.diagnostics.rotation_rpm,
                    "negotiated_speed_bits_per_second": report.diagnostics.negotiated_speed_bits_per_second,
                    "model_family": report.diagnostics.model_family, "assessment": report.assessment,
                }),
                Command::Health(_) => json!({
                    "device_id": report.device.id, "collection": report.diagnostics.collection,
                    "smart_passed": report.diagnostics.overall_passed,
                    "messages": report.diagnostics.messages, "assessment": report.assessment,
                }),
                Command::Smart(_) => {
                    report.diagnostics.raw_json = None;
                    serde_json::to_value(report.diagnostics)?
                }
                Command::Errors(_) => json!({
                    "collection": report.diagnostics.collection, "messages": report.diagnostics.messages,
                    "logs": report.diagnostics.logs, "self_tests": report.diagnostics.self_tests,
                }),
                Command::Report(_) => serde_json::to_value(report)?,
                _ => return Err(Error::InvalidData("unexpected CLI command".into())),
            };
            (data, code)
        }
    };
    Ok(result)
}

fn terminal(value: &Value) -> String {
    match value {
        Value::String(text) => text
            .chars()
            .flat_map(|c| {
                if c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                {
                    c.escape_default().to_string().chars().collect::<Vec<_>>()
                } else {
                    vec![c]
                }
            })
            .collect(),
        Value::Null => "—".into(),
        _ => value.to_string(),
    }
}

fn table(out: &mut impl Write, value: &Value, prefix: &str) -> io::Result<()> {
    match value {
        Value::Object(fields) if !fields.is_empty() => {
            for (key, item) in fields {
                let label = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                table(out, item, &label)?;
            }
            Ok(())
        }
        Value::Array(items) if items.iter().any(|item| item.is_object()) => {
            for (index, item) in items.iter().enumerate() {
                table(out, item, &format!("{prefix}[{index}]"))?;
            }
            Ok(())
        }
        _ => writeln!(
            out,
            "{:<40} {}",
            terminal(&Value::String(prefix.into())),
            terminal(value)
        ),
    }
}

fn csv_cell(field: &str) -> String {
    let unsafe_formula = field.trim_start().starts_with(['=', '+', '-', '@'])
        || field.starts_with(['\r', '\n', '\t']);
    format!(
        "\"{}{}\"",
        if unsafe_formula { "'" } else { "" },
        field.replace('"', "\"\"")
    )
}

fn csv_row(
    out: &mut impl Write,
    fields: impl IntoIterator<Item = impl AsRef<str>>,
) -> io::Result<()> {
    let row = fields
        .into_iter()
        .map(|field| csv_cell(field.as_ref()))
        .collect::<Vec<_>>()
        .join(",");
    write!(out, "{row}\r\n")
}

fn render(out: &mut impl Write, value: &Value, format: Format, list: bool) -> io::Result<()> {
    const COLUMNS: [&str; 5] = ["path", "kind", "capacity_bytes", "model", "id"];
    match format {
        Format::Json => {
            serde_json::to_writer_pretty(&mut *out, value)?;
            writeln!(out)
        }
        Format::Table if list => {
            writeln!(
                out,
                "{:<18} {:<16} {:>16}  {:<25} ID",
                "PATH", "KIND", "CAPACITY (B)", "MODEL"
            )?;
            for row in value.as_array().into_iter().flatten() {
                writeln!(
                    out,
                    "{:<18} {:<16} {:>16}  {:<25} {}",
                    terminal(&row["path"]),
                    terminal(&row["kind"]),
                    terminal(&row["capacity_bytes"]),
                    terminal(&row["model"]),
                    terminal(&row["id"])
                )?;
            }
            Ok(())
        }
        Format::Table => table(out, value, ""),
        Format::Csv if list => {
            csv_row(out, COLUMNS)?;
            for row in value.as_array().into_iter().flatten() {
                csv_row(
                    out,
                    COLUMNS.map(|key| {
                        row[key]
                            .as_str()
                            .map_or_else(|| row[key].to_string(), str::to_owned)
                    }),
                )?;
            }
            Ok(())
        }
        Format::Csv if value.is_array() => {
            let items = value.as_array().into_iter().flatten();
            let fields: std::collections::BTreeSet<_> = items
                .clone()
                .flat_map(|item| {
                    item.as_object()
                        .into_iter()
                        .flatten()
                        .map(|(key, _)| key.as_str())
                })
                .collect();
            csv_row(out, fields.iter().copied())?;
            for item in items {
                csv_row(
                    out,
                    fields.iter().map(|key| {
                        item[*key]
                            .as_str()
                            .map_or_else(|| item[*key].to_string(), str::to_owned)
                    }),
                )?;
            }
            Ok(())
        }
        Format::Csv => {
            csv_row(out, ["field", "json_value"])?;
            for (key, field) in value.as_object().into_iter().flatten() {
                csv_row(out, [key.as_str(), &field.to_string()])?;
            }
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    let args = Args::parse();
    if let Command::Metrics { database } = args.command {
        let result = database
            .map(Ok)
            .unwrap_or_else(disk_storage::default_path)
            .and_then(|path| disk_telemetry::render(&path));
        return match result {
            Ok(text) => match io::stdout().lock().write_all(text.as_bytes()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("oxidedisk: {error}");
                    ExitCode::from(3)
                }
            },
            Err(error) => {
                eprintln!("oxidedisk: {error}");
                ExitCode::from(3)
            }
        };
    }
    let format = args.format;
    let list = matches!(args.command, Command::List { .. });
    let scan = matches!(args.command, Command::Scan(_));
    let (value, code) = match run(args) {
        Ok(result) => result,
        Err(error) => {
            eprintln!("oxidedisk: {error}");
            return ExitCode::from(3);
        }
    };
    let mut output = io::BufWriter::new(io::stdout().lock());
    let rendered = if scan && matches!(format, Format::Table) {
        surface::render(
            &mut output,
            &value,
            io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
        )
    } else {
        render(&mut output, &value, format, list)
    };
    if let Err(error) = rendered.and_then(|()| output.flush())
        && error.kind() != io::ErrorKind::BrokenPipe
    {
        eprintln!("oxidedisk: {error}");
        return ExitCode::from(3);
    }
    ExitCode::from(code)
}
