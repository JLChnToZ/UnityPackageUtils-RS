mod commands;
mod filters;
mod policy;
mod progress;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "unity-package-util")]
#[command(about = "Inspect, pack, extract, and merge Unity packages")]
#[command(
    version = option_env!("UNITY_PACKAGE_UTIL_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
)]
struct Cli {
    #[arg(long, visible_alias = "slient", global = true)]
    silent: bool,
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
    let progress = progress::Progress::new(cli.silent);
    let result = match cli.command {
        Command::Pack(args) => commands::pack::run(args, &progress),
        Command::Extract(args) => commands::extract::run(args, &progress),
        Command::Inspect(args) => commands::inspect::run(args, &progress),
        Command::Merge(args) => commands::merge::run(args, &progress),
    };
    progress.finish_and_clear();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(error.exit_code())
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::{Cli, Command};

    #[test]
    fn silent_is_available_after_subcommand() {
        let cli = Cli::try_parse_from(["unity-package-util", "inspect", "--silent", "a"]).unwrap();
        assert!(cli.silent);
    }

    #[test]
    fn misspelled_silent_alias_is_supported() {
        let cli = Cli::try_parse_from(["unity-package-util", "inspect", "--slient", "a"]).unwrap();
        assert!(cli.silent);
    }

    #[test]
    fn pack_can_include_directory_guids() {
        let cli = Cli::try_parse_from(["unity-package-util", "pack", "--include-directory-guid"])
            .unwrap();
        let Command::Pack(args) = cli.command else {
            panic!("expected pack command");
        };
        assert!(args.include_directory_guid);
    }
}
