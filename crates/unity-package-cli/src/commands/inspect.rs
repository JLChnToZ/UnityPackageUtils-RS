use unity_package_core::read_package_file;

use crate::commands::{CommandError, InspectArgs};
use crate::filters::PathFilters;

pub fn run(args: InspectArgs) -> Result<(), CommandError> {
    let filters = PathFilters::new(&args.filters)?;
    for package in args.packages {
        for asset in read_package_file(&package, false)? {
            if filters.includes(&asset.path) {
                println!("{} (GUID: {})", asset.path, asset.guid);
            } else {
                println!("(Skipped) {} (GUID: {})", asset.path, asset.guid);
            }
        }
    }
    Ok(())
}
