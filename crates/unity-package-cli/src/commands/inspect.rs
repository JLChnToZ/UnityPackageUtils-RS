use unity_package_core::list_package_file;

use crate::commands::{CommandError, InspectArgs};
use crate::filters::PathFilters;
use crate::progress::Progress;

pub fn run(args: InspectArgs, progress: &Progress) -> Result<(), CommandError> {
    let filters = PathFilters::new(&args.filters)?;
    for package in args.packages {
        progress.phase(format!("Reading {}", package.display()));
        let assets = list_package_file(&package)?;
        progress.begin(format!("Inspecting {}", package.display()), assets.len());
        for (guid, path) in assets {
            if filters.includes(&path) {
                println!("{} (GUID: {})", path, guid);
            } else {
                println!("(Skipped) {} (GUID: {})", path, guid);
            }
            progress.increment();
        }
    }
    Ok(())
}
