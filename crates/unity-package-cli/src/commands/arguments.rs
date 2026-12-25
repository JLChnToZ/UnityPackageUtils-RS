use std::path::PathBuf;

use clap::{ArgAction, Args, ValueHint};

#[derive(Debug, Args)]
pub struct PackArgs {
    #[arg(required = false, value_hint = ValueHint::AnyPath)]
    pub sources: Vec<PathBuf>,
    #[arg(short, long, value_hint = ValueHint::FilePath)]
    pub output: Option<PathBuf>,
    #[arg(short = 'n', long = "dry-run", visible_alias = "dryrun")]
    pub dry_run: bool,
    #[arg(short, long = "filter", action = ArgAction::Append)]
    pub filters: Vec<String>,
    #[arg(short, long)]
    pub replace: bool,
    #[arg(short, long)]
    pub keep: bool,
    #[arg(long, value_hint = ValueHint::FilePath)]
    pub icon: Option<PathBuf>,
    #[arg(short = 'l', long, default_value_t = 5, value_parser = clap::value_parser!(u32).range(0..=9))]
    pub compression_level: u32,
    #[arg(long)]
    pub include_directory_guid: bool,
}

#[derive(Debug, Args)]
#[command(
    after_help = "A single positional argument resolving to a directory is treated as the destination (cannot be combined with --output). Incompatible destination GUIDs are remapped in the incoming package and their textual references are updated. --keep skips the incoming collision; --replace preserves explicit overwrite behavior. Binary serialized references are not rewritten."
)]
pub struct ExtractArgs {
    #[arg(required = true, value_name = "PATH", value_hint = ValueHint::AnyPath)]
    pub packages: Vec<PathBuf>,
    #[arg(short, long, value_hint = ValueHint::DirPath)]
    pub output: Option<PathBuf>,
    #[arg(short = 'n', long = "dry-run", visible_alias = "dryrun")]
    pub dry_run: bool,
    #[arg(short, long = "filter", action = ArgAction::Append)]
    pub filters: Vec<String>,
    #[arg(short, long)]
    pub replace: bool,
    #[arg(short, long)]
    pub keep: bool,
    #[arg(long)]
    pub skip_guid_probing: bool,
}

#[derive(Debug, Args)]
pub struct InspectArgs {
    #[arg(required = true, value_hint = ValueHint::FilePath)]
    pub packages: Vec<PathBuf>,
    #[arg(short, long = "filter", action = ArgAction::Append)]
    pub filters: Vec<String>,
}

#[derive(Debug, Args)]
pub struct MergeArgs {
    #[arg(value_hint = ValueHint::FilePath)]
    pub old_package: PathBuf,
    #[arg(value_hint = ValueHint::FilePath)]
    pub new_package: PathBuf,
    #[arg(value_hint = ValueHint::DirPath)]
    pub destination: Option<PathBuf>,
    #[arg(long, value_hint = ValueHint::FilePath)]
    pub unity_yaml_merge: Option<PathBuf>,
    #[arg(short = 'n', long = "dry-run", visible_alias = "dryrun")]
    pub dry_run: bool,
    #[arg(long)]
    pub keep_local: bool,
    #[arg(long)]
    pub keep_upstream: bool,
}
