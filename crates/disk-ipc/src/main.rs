use clap::Parser;
use disk_ipc::{BUS, OBJECT, Service};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(
    name = "oxidedisk-ipc",
    version,
    about = "Polkit-authorized OxideDisk system-bus service"
)]
struct Args {
    #[arg(long, default_value = "/var/lib/oxidedisk-ipc/audit.sqlite3")]
    audit_database: PathBuf,
}

#[tokio::main(worker_threads = 2)]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(std::io::stderr)
        .init();
    match run(Args::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("oxidedisk-ipc: {error}");
            ExitCode::from(3)
        }
    }
}

async fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let service = Service::new(args.audit_database)?;
    let _connection = zbus::connection::Builder::system()
        .max_queued(const { std::num::NonZeroUsize::new(16).unwrap() })
        .name(BUS)
        .serve_at(OBJECT, service)
        .build()
        .await?;
    let mut shutdown = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result?,
        _ = shutdown.recv() => {}
    }
    Ok(())
}
