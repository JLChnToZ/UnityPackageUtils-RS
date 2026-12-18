use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use unity_package_core::{Guid, read_package_file, read_project, safe_destination_path};

use crate::commands::{CommandError, ExtractArgs};
use crate::filters::PathFilters;
use crate::policy::{ReplacePolicy, resolve_conflict, select_policy};

pub fn run(args: ExtractArgs) -> Result<(), CommandError> {
    let output = args.output.clone().or_else(|| {
        args.packages
            .first()
            .and_then(|package| package.parent())
            .map(Path::to_path_buf)
            .filter(|path| !path.as_os_str().is_empty())
    });
    let Some(output) = output else {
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
        return Ok(());
    };
    let filters = PathFilters::new(&args.filters)?;
    let mut policy = select_policy(args.replace, args.keep, args.dry_run)?;
    let mut known = HashMap::<Guid, String>::new();
    if !args.skip_guid_probing
        && output.exists()
        && let Ok(project) = read_project(&output, true)
    {
        for asset in project {
            known.insert(asset.guid, asset.path);
        }
    }
    for package in args.packages {
        for asset in read_package_file(&package, false)? {
            if !filters.includes(&asset.path) {
                println!("(Skipped) {} (GUID: {})", asset.path, asset.guid);
                continue;
            }
            if let Some(existing) = known.get(&asset.guid)
                && !resolve_conflict(
                    &mut policy,
                    &format!(
                        "same GUID already exists: {}\nexisting: {existing}\nnew: {}",
                        asset.guid, asset.path
                    ),
                )?
            {
                println!("(Ignored) {} (duplicate GUID: {})", asset.path, asset.guid);
                continue;
            }
            known.insert(asset.guid, asset.path.clone());
            if args.dry_run {
                println!("(Dry run) {} (GUID: {})", asset.path, asset.guid);
                continue;
            }
            write_asset(&output, &asset, &mut policy)?;
        }
    }
    Ok(())
}

fn write_asset(
    root: &Path,
    asset: &unity_package_core::PackageAsset,
    policy: &mut ReplacePolicy,
) -> Result<(), CommandError> {
    let path = safe_destination_path(root, &asset.path)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let meta_path = PathBuf::from(format!("{}.meta", path.display()));
    if asset.is_directory() {
        if path.is_file() {
            return Err(CommandError::Operation(format!(
                "cannot extract folder over a file: {}",
                path.display()
            )));
        }
        fs::create_dir_all(&path)?;
    } else {
        if path.exists()
            && !resolve_conflict(policy, &format!("file already exists: {}", path.display()))?
        {
            return Ok(());
        }
        let Some(content) = asset.content.as_deref() else {
            eprintln!("(Ignored) {} (GUID: {})", asset.path, asset.guid);
            return Ok(());
        };
        if path.is_dir() {
            return Err(CommandError::Operation(format!(
                "cannot extract file over a folder: {}",
                path.display()
            )));
        }
        let mut output = File::create(&path)?;
        output.write_all(content)?;
    }
    if meta_path.exists()
        && !resolve_conflict(
            policy,
            &format!("metadata already exists: {}", meta_path.display()),
        )?
    {
        return Ok(());
    }
    fs::write(meta_path, &asset.meta)?;
    println!("{} (GUID: {})", asset.path, asset.guid);
    Ok(())
}
