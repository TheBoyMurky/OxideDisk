use clap::Parser;
use disk_daemon::runtime::{MonitorArgs, run};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "oxidediskd",
    version,
    about = "OxideDisk background monitoring"
)]
struct Args {
    #[command(flatten)]
    monitor: MonitorArgs,
}

fn main() -> ExitCode {
    match run(&Args::parse().monitor) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("oxidediskd: {error}");
            ExitCode::from(3)
        }
    }
}
