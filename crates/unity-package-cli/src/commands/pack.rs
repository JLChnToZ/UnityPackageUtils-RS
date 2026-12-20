use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use unity_package_core::{
    AssetKind, Guid, PackageAsset, find_project_root, read_guid, read_package_file,
    write_package_with_icon_progress,
};

use crate::commands::{CommandError, PackArgs};
use crate::filters::PathFilters;
use crate::policy::{ReplacePolicy, resolve_conflict, select_policy};
use crate::progress::Progress;

pub fn run(mut args: PackArgs, progress: &Progress) -> Result<(), CommandError> {
    if args.sources.is_empty() {
        let root = find_project_root(&[])?;
        args.sources = vec![root.join("Assets"), root.join("Packages")];
    }
    let output = args.output.clone().unwrap_or_else(|| {
        let name = args
            .sources
            .first()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("package");
        PathBuf::from(format!("{name}.unitypackage"))
    });
    let mut project_sources = args.sources.clone();
    project_sources.retain(|path| {
        !path.extension().is_some_and(|extension| {
            extension
                .to_string_lossy()
                .eq_ignore_ascii_case("unitypackage")
        })
    });
    let project_root = if project_sources.is_empty() {
        std::env::current_dir()?
    } else {
        find_project_root(&project_sources)?
    };
    let filters = PathFilters::new(&args.filters)?;
    let mut policy = select_policy(args.replace, args.keep, args.dry_run)?;
    let mut assets = HashMap::<Guid, PackageAsset>::new();
    let mut by_path = HashMap::<String, Guid>::new();
    let mut seen = HashSet::new();
    for source in &args.sources {
        collect_source(
            source,
            &project_root,
            &filters,
            &mut policy,
            &mut assets,
            &mut by_path,
            &mut seen,
            args.include_directory_guid,
            progress,
        )?;
    }
    progress.phase("Reading package icon");
    let icon = args
        .icon
        .as_deref()
        .map(|path| read_icon(path, progress))
        .transpose()?
        .flatten();
    let mut assets = assets.into_values().collect::<Vec<_>>();
    assets.sort_by_key(|asset| asset.guid);
    progress.begin("Writing package", assets.len());
    if args.dry_run {
        write_package_with_icon_progress(
            io::sink(),
            &assets,
            args.compression_level,
            icon.as_deref(),
            || progress.increment(),
        )?;
    } else {
        if let Some(parent) = output
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        write_package_with_icon_progress(
            File::create(&output)?,
            &assets,
            args.compression_level,
            icon.as_deref(),
            || progress.increment(),
        )?;
    }
    println!("Packed {} asset(s) into {}", assets.len(), output.display());
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn collect_source(
    source: &Path,
    root: &Path,
    filters: &PathFilters,
    policy: &mut ReplacePolicy,
    assets: &mut HashMap<Guid, PackageAsset>,
    by_path: &mut HashMap<String, Guid>,
    seen: &mut HashSet<PathBuf>,
    include_directory_guid: bool,
    progress: &Progress,
) -> Result<(), CommandError> {
    if !source.exists() {
        return Err(CommandError::InvalidArguments(format!(
            "path not found: {}",
            source.display()
        )));
    }
    collect_path(
        source,
        root,
        filters,
        policy,
        assets,
        by_path,
        seen,
        include_directory_guid,
        progress,
    )
}

#[allow(clippy::too_many_arguments)]
fn collect_path(
    path: &Path,
    root: &Path,
    filters: &PathFilters,
    policy: &mut ReplacePolicy,
    assets: &mut HashMap<Guid, PackageAsset>,
    by_path: &mut HashMap<String, Guid>,
    seen: &mut HashSet<PathBuf>,
    include_directory_guid: bool,
    progress: &Progress,
) -> Result<(), CommandError> {
    progress.phase(format!("Scanning {}", path.display()));
    let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !seen.insert(key) {
        return Ok(());
    }
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    if name.ends_with('~') || name.to_ascii_lowercase().ends_with(".tmp") {
        return Ok(());
    }
    if path.is_dir() {
        let relative = relative_path(root, path)?;
        if name.starts_with('.')
            && !relative.starts_with("Assets/StreamingAssets/")
            && relative != "Assets/StreamingAssets"
        {
            return Ok(());
        }
        if include_directory_guid {
            add_project_directory(path, root, filters, policy, assets, by_path, progress)?;
        }
        for entry in fs::read_dir(path)? {
            collect_path(
                &entry?.path(),
                root,
                filters,
                policy,
                assets,
                by_path,
                seen,
                include_directory_guid,
                progress,
            )?;
        }
        return Ok(());
    }
    if path.extension().is_some_and(|extension| {
        extension
            .to_string_lossy()
            .eq_ignore_ascii_case("unitypackage")
    }) {
        progress.phase(format!("Reading {}", path.display()));
        let package_assets = read_package_file(path, false)?;
        progress.begin(
            format!("Importing {}", path.display()),
            package_assets.len(),
        );
        for asset in package_assets {
            if asset.kind == AssetKind::Directory && !include_directory_guid {
                progress.increment();
                continue;
            }
            add_asset(asset, filters, policy, assets, by_path, progress)?;
            progress.increment();
        }
        return Ok(());
    }
    if path
        .extension()
        .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("meta"))
    {
        return Ok(());
    }
    let relative = relative_path(root, path)?;
    if name.starts_with('.') && !relative.starts_with("Assets/StreamingAssets/") {
        return Ok(());
    }
    let meta_path = PathBuf::from(format!("{}.meta", path.display()));
    let metadata = match fs::read(&meta_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            progress.suspend(|| eprintln!("(Ignored) {relative} (GUID not found or invalid)"));
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    let Some(guid) = read_guid(&metadata) else {
        progress.suspend(|| eprintln!("(Ignored) {relative} (GUID not found or invalid)"));
        return Ok(());
    };
    add_asset(
        PackageAsset {
            guid,
            path: relative,
            meta: metadata,
            content: Some(fs::read(path)?),
            kind: AssetKind::File,
        },
        filters,
        policy,
        assets,
        by_path,
        progress,
    )
}

fn add_project_directory(
    path: &Path,
    root: &Path,
    filters: &PathFilters,
    policy: &mut ReplacePolicy,
    assets: &mut HashMap<Guid, PackageAsset>,
    by_path: &mut HashMap<String, Guid>,
    progress: &Progress,
) -> Result<(), CommandError> {
    let meta_path = PathBuf::from(format!("{}.meta", path.display()));
    if !meta_path.is_file() {
        return Ok(());
    }
    let metadata = fs::read(meta_path)?;
    let Some(guid) = read_guid(&metadata) else {
        return Ok(());
    };
    add_asset(
        PackageAsset {
            guid,
            path: relative_path(root, path)?,
            meta: metadata,
            content: Some(Vec::new()),
            kind: AssetKind::Directory,
        },
        filters,
        policy,
        assets,
        by_path,
        progress,
    )
}

fn add_asset(
    asset: PackageAsset,
    filters: &PathFilters,
    policy: &mut ReplacePolicy,
    assets: &mut HashMap<Guid, PackageAsset>,
    by_path: &mut HashMap<String, Guid>,
    progress: &Progress,
) -> Result<(), CommandError> {
    if !filters.includes(&asset.path) {
        println!("(Skipped) {} (GUID: {})", asset.path, asset.guid);
        return Ok(());
    }
    if let Some(existing) = assets.get(&asset.guid) {
        if !resolve_conflict(
            policy,
            &format!(
                "same GUID already exists: {}\nexisting: {}\nnew: {}",
                asset.guid, existing.path, asset.path
            ),
            progress,
        )? {
            println!("(Ignored) {} (duplicate GUID: {})", asset.path, asset.guid);
            return Ok(());
        }
        by_path.remove(&existing.path.to_ascii_lowercase());
        by_path.insert(asset.path.to_ascii_lowercase(), asset.guid);
        assets.insert(asset.guid, asset);
        return Ok(());
    }
    let path_key = asset.path.to_ascii_lowercase();
    if let Some(other_guid) = by_path.get(&path_key).copied()
        && other_guid != asset.guid
    {
        if !resolve_conflict(
            policy,
            &format!(
                "same path already exists: {} (GUID: {other_guid})",
                asset.path
            ),
            progress,
        )? {
            return Ok(());
        }
        assets.remove(&other_guid);
    }
    by_path.insert(path_key, asset.guid);
    assets.insert(asset.guid, asset);
    Ok(())
}

fn relative_path(root: &Path, path: &Path) -> Result<String, CommandError> {
    let root = root.canonicalize()?;
    let path = path.canonicalize()?;
    Ok(path
        .strip_prefix(root)
        .map_err(|_| {
            CommandError::InvalidArguments(format!(
                "path is outside Unity project: {}",
                path.display()
            ))
        })?
        .to_string_lossy()
        .replace('\\', "/"))
}

fn read_icon(path: &Path, progress: &Progress) -> Result<Option<Vec<u8>>, CommandError> {
    if !path.is_file() {
        progress.suspend(|| eprintln!("file not found: {}", path.display()));
        return Ok(None);
    }
    let bytes = fs::read(path)?;
    if !bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        progress.suspend(|| eprintln!("invalid PNG file, icon will not be included"));
        return Ok(None);
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;
    use unity_package_core::{AssetKind, read_package_file};

    use super::*;

    #[test]
    fn directory_guids_are_opt_in() {
        let root = TempDir::new().unwrap();
        let project = root.path().join("Project");
        fs::create_dir_all(project.join("Assets/Example")).unwrap();
        fs::create_dir_all(project.join("Packages")).unwrap();
        fs::create_dir_all(project.join("ProjectSettings")).unwrap();
        fs::write(
            project.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.0f1\n",
        )
        .unwrap();
        fs::write(
            project.join("Assets/Example.meta"),
            "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\nfolderAsset: yes\n",
        )
        .unwrap();
        fs::write(project.join("Assets/Example/File.txt"), "contents\n").unwrap();
        fs::write(
            project.join("Assets/Example/File.txt.meta"),
            "fileFormatVersion: 2\nguid: 22222222222222222222222222222222\n",
        )
        .unwrap();

        let without_directories = root.path().join("without.unitypackage");
        run(
            pack_args(
                project.join("Assets/Example"),
                without_directories.clone(),
                false,
            ),
            &Progress::new(true),
        )
        .unwrap();
        assert!(
            read_package_file(&without_directories, true)
                .unwrap()
                .iter()
                .all(|asset| asset.kind != AssetKind::Directory)
        );

        let with_directories = root.path().join("with.unitypackage");
        run(
            pack_args(
                project.join("Assets/Example"),
                with_directories.clone(),
                true,
            ),
            &Progress::new(true),
        )
        .unwrap();
        assert_eq!(
            read_package_file(&with_directories, true)
                .unwrap()
                .iter()
                .filter(|asset| asset.kind == AssetKind::Directory)
                .map(|asset| asset.path.as_str())
                .collect::<Vec<_>>(),
            vec!["Assets/Example"]
        );
    }

    #[test]
    fn imported_package_directories_follow_the_option() {
        let root = TempDir::new().unwrap();
        let project = root.path().join("Project");
        fs::create_dir_all(project.join("Assets")).unwrap();
        fs::create_dir_all(project.join("Packages")).unwrap();
        fs::create_dir_all(project.join("ProjectSettings")).unwrap();
        fs::write(
            project.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.0f1\n",
        )
        .unwrap();
        let source = root.path().join("source.unitypackage");
        let assets = vec![
            PackageAsset {
                guid: "11111111111111111111111111111111".parse().unwrap(),
                path: "Assets/Example".to_owned(),
                meta: b"fileFormatVersion: 2\nguid: 11111111111111111111111111111111\nfolderAsset: yes\n"
                    .to_vec(),
                content: Some(Vec::new()),
                kind: AssetKind::Directory,
            },
            PackageAsset {
                guid: "22222222222222222222222222222222".parse().unwrap(),
                path: "Assets/Example/File.txt".to_owned(),
                meta: b"fileFormatVersion: 2\nguid: 22222222222222222222222222222222\n"
                    .to_vec(),
                content: Some(b"contents\n".to_vec()),
                kind: AssetKind::File,
            },
        ];
        unity_package_core::write_package(fs::File::create(&source).unwrap(), &assets, 5).unwrap();

        let output = root.path().join("output.unitypackage");
        run(
            pack_args(source, output.clone(), false),
            &Progress::new(true),
        )
        .unwrap();

        assert_eq!(read_package_file(&output, true).unwrap().len(), 1);
    }

    fn pack_args(source: PathBuf, output: PathBuf, include_directory_guid: bool) -> PackArgs {
        PackArgs {
            sources: vec![source],
            output: Some(output),
            dry_run: false,
            filters: Vec::new(),
            replace: true,
            keep: false,
            icon: None,
            compression_level: 5,
            include_directory_guid,
        }
    }
}
