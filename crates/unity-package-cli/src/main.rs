mod commands;
mod filters;
mod policy;
mod progress;

use std::process::ExitCode;

use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::{Shell, generate};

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
    #[command(name = "completions", visible_alias = "completion")]
    Completions(CompletionArgs),
}

#[derive(Debug, clap::Args)]
struct CompletionArgs {
    #[arg(value_enum)]
    shell: Shell,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let progress = progress::Progress::new(cli.silent);
    let result = match cli.command {
        Command::Pack(args) => commands::pack::run(args, &progress),
        Command::Extract(args) => commands::extract::run(args, &progress),
        Command::Inspect(args) => commands::inspect::run(args, &progress),
        Command::Merge(args) => commands::merge::run(args, &progress),
        Command::Completions(args) => {
            generate_completion(args.shell, &mut std::io::stdout().lock());
            Ok(())
        }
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

fn generate_completion(shell: Shell, writer: &mut dyn std::io::Write) {
    generate(shell, &mut Cli::command(), "unity-package-util", writer);
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use clap_complete::Shell;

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

    #[test]
    fn merge_destination_is_optional() {
        let cli = Cli::try_parse_from([
            "unity-package-util",
            "merge",
            "old.unitypackage",
            "new.unitypackage",
        ])
        .unwrap();
        let Command::Merge(args) = cli.command else {
            panic!("expected merge command");
        };
        assert_eq!(args.destination, None);

        let cli = Cli::try_parse_from([
            "unity-package-util",
            "merge",
            "old.unitypackage",
            "new.unitypackage",
            "SomeProject",
        ])
        .unwrap();
        let Command::Merge(args) = cli.command else {
            panic!("expected merge command");
        };
        assert_eq!(
            args.destination,
            Some(std::path::PathBuf::from("SomeProject"))
        );
    }

    #[test]
    fn completion_can_generate_powershell_script() {
        let mut output = Vec::new();
        super::generate_completion(Shell::PowerShell, &mut output);
        let script = String::from_utf8(output).unwrap();

        assert!(script.contains("unity-package-util"));
        assert!(script.contains("completions"));
    }
}
