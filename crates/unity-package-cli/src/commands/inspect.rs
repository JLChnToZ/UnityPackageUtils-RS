use unity_package_core::read_package_file;

use crate::commands::{CommandError, InspectArgs};
use crate::filters::PathFilters;
use crate::progress::Progress;

pub fn run(args: InspectArgs, progress: &Progress) -> Result<(), CommandError> {
    let filters = PathFilters::new(&args.filters)?;
    for package in args.packages {
        progress.phase(format!("Reading {}", package.display()));
        let assets = read_package_file(&package, false)?;
        progress.begin(format!("Inspecting {}", package.display()), assets.len());
        for asset in assets {
            if filters.includes(&asset.path) {
                println!("{} (GUID: {})", asset.path, asset.guid);
            } else {
                println!("(Skipped) {} (GUID: {})", asset.path, asset.guid);
            }
            progress.increment();
        }
    }
    Ok(())
}
