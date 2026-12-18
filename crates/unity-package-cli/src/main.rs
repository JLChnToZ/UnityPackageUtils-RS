mod commands;
mod filters;
mod policy;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "unity-package-util")]
#[command(about = "Inspect, pack, extract, and merge Unity packages")]
#[command(
    version = option_env!("UNITY_PACKAGE_UTIL_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    #[command(alias = "p")]
    Pack(commands::PackArgs),
    #[command(alias = "e", alias = "unpack")]
    Extract(commands::ExtractArgs),
    Inspect(commands::InspectArgs),
    #[command(alias = "m")]
    Merge(commands::MergeArgs),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Pack(args) => commands::pack::run(args),
        Command::Extract(args) => commands::extract::run(args),
        Command::Inspect(args) => commands::inspect::run(args),
        Command::Merge(args) => commands::merge::run(args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(error.exit_code())
        }
    }
}
