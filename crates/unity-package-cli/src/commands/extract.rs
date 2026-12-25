use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use unity_package_core::{
    AssetIdentity, AssetKind, DirectoryIdentity, Guid, PackageAsset, PathRelocator, ProjectError,
    find_project_root_from, generate_remapped_guid, is_package_cache_path, list_package_file,
    read_package_file, read_project_with_scan_progress, rewrite_guid_references,
    safe_destination_path,
};

use crate::commands::{CommandError, ExtractArgs};
use crate::filters::PathFilters;
use crate::policy::{ReplacePolicy, resolve_conflict, select_policy};
use crate::progress::Progress;

pub fn run(args: ExtractArgs, progress: &Progress) -> Result<(), CommandError> {
    let cwd = std::env::current_dir()?;
    let resolved = resolve_extract_inputs(args.packages, args.output, &cwd)?;
    let Some(output) = resolved.output else {
        let filters = PathFilters::new(&args.filters)?;
        for package in resolved.packages {
            progress.phase(format!("Reading {}", package.display()));
            let assets = list_package_file(&package)?;
            progress.begin(format!("Listing {}", package.display()), assets.len());
            for (guid, path) in assets {
                if filters.includes(&path) {
                    println!("{} (GUID: {})", path, guid);
                } else {
                    println!("(Skipped) {} (GUID: {})", path, guid);
                }
                progress.increment();
            }
        }
        return Ok(());
    };
    let filters = PathFilters::new(&args.filters)?;
    let mut policy = select_policy(args.replace, args.keep, args.dry_run)?;
    let collision_policy = GuidCollisionPolicy::from_flags(args.replace, args.keep);
    let mut known = HashMap::<Guid, KnownAsset>::new();
    let mut destination_directories = Vec::new();
    if !args.skip_guid_probing && output.exists() {
        progress.phase(format!("Scanning GUIDs in {}", output.display()));
        if let Ok(project) = read_project_with_scan_progress(&output, true, |scan| {
            progress.scan_project(&scan);
        }) {
            progress.begin("Indexing discovered GUIDs", project.len());
            for asset in project {
                if asset.kind == AssetKind::Directory && !is_package_cache_path(&asset.path) {
                    destination_directories.push(DirectoryIdentity::from(&asset));
                }
                known.insert(asset.guid, KnownAsset::from_project(asset));
                progress.increment();
            }
        }
    }
    for package in resolved.packages {
        progress.phase(format!("Reading {}", package.display()));
        let mut assets = read_package_file(&package, false)?;
        let skipped_collisions = prepare_package_assets(
            &mut assets,
            &filters,
            &mut known,
            collision_policy,
            progress,
        )?;
        let relocator = PathRelocator::new_borrowed(
            assets
                .iter()
                .filter(|asset| asset.kind == AssetKind::Directory)
                .map(DirectoryIdentity::from),
            destination_directories.iter(),
        );
        progress.begin(
            format!(
                "{} {}",
                if args.dry_run {
                    "Checking"
                } else {
                    "Extracting"
                },
                package.display()
            ),
            assets.len(),
        );
        for asset in assets {
            if !filters.includes(&asset.path) {
                println!("(Skipped) {} (GUID: {})", asset.path, asset.guid);
                progress.increment();
                continue;
            }
            if skipped_collisions.contains(&asset.guid) {
                println!(
                    "(Ignored) {} (incompatible GUID kept in destination: {})",
                    asset.path, asset.guid
                );
                progress.increment();
                continue;
            }
            let resolved_path = relocator.relocate(&asset.path, asset.kind)?;
            if is_package_cache_path(&resolved_path) {
                progress.suspend(|| {
                    eprintln!(
                        "(Skipped) {} (Unity-managed Library/PackageCache)",
                        resolved_path
                    )
                });
                progress.increment();
                continue;
            }
            let asset = unity_package_core::PackageAsset {
                path: resolved_path,
                ..asset
            };
            if let Some(existing) = known.get(&asset.guid) {
                let keep_existing = !resolve_conflict(
                    &mut policy,
                    &format!(
                        "same GUID already exists: {}\nexisting: {}\nnew: {}",
                        asset.guid,
                        existing.path(),
                        asset.path
                    ),
                    progress,
                )?;
                if keep_existing {
                    println!("(Ignored) {} (duplicate GUID: {})", asset.path, asset.guid);
                    progress.increment();
                    continue;
                }
            }
            known.insert(asset.guid, KnownAsset::from_package(&asset));
            if args.dry_run {
                println!("(Dry run) {} (GUID: {})", asset.path, asset.guid);
                progress.increment();
                continue;
            }
            if write_asset(&output, &asset, &mut policy, progress)?
                && asset.kind == AssetKind::Directory
            {
                destination_directories.retain(|directory| {
                    directory.guid != asset.guid
                        && !directory.path.eq_ignore_ascii_case(&asset.path)
                });
                destination_directories.push(DirectoryIdentity::from(&asset));
            }
            progress.increment();
        }
    }
    Ok(())
}

struct ResolvedExtractArgs {
    packages: Vec<PathBuf>,
    output: Option<PathBuf>,
}

fn resolve_extract_inputs(
    paths: Vec<PathBuf>,
    explicit_output: Option<PathBuf>,
    cwd: &Path,
) -> Result<ResolvedExtractArgs, CommandError> {
    let mut packages = Vec::new();
    let mut directories = Vec::new();

    for path in paths {
        let candidate = if path.is_absolute() {
            path.clone()
        } else {
            cwd.join(&path)
        };
        if candidate.is_dir() {
            directories.push(path);
        } else {
            packages.push(path);
        }
    }

    if directories.len() > 1 {
        let listed = directories
            .iter()
            .map(|dir| dir.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(CommandError::InvalidArguments(format!(
            "multiple destination directories provided: {listed}"
        )));
    }

    if explicit_output.is_some() && !directories.is_empty() {
        return Err(CommandError::InvalidArguments(format!(
            "cannot combine --output with destination directory argument: {}",
            directories[0].display()
        )));
    }

    if packages.is_empty() {
        return Err(CommandError::InvalidArguments(
            "at least one package file is required".to_owned(),
        ));
    }

    let output = match explicit_output.or_else(|| directories.into_iter().next()) {
        Some(output) => Some(output),
        None => resolve_default_output(&packages, cwd)?,
    };

    Ok(ResolvedExtractArgs { packages, output })
}

fn resolve_default_output(
    packages: &[PathBuf],
    cwd: &Path,
) -> Result<Option<PathBuf>, CommandError> {
    match find_project_root_from(cwd, &[]) {
        Ok(root) => Ok(Some(root)),
        Err(ProjectError::NoCommonRoot) => Ok(packages
            .first()
            .and_then(|package| package.parent())
            .map(Path::to_path_buf)
            .filter(|path| !path.as_os_str().is_empty())),
        Err(error) => Err(error.into()),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GuidCollisionPolicy {
    Remap,
    Keep,
    Replace,
}

impl GuidCollisionPolicy {
    fn from_flags(replace: bool, keep: bool) -> Self {
        if replace {
            Self::Replace
        } else if keep {
            Self::Keep
        } else {
            Self::Remap
        }
    }
}

struct KnownAsset {
    path: String,
    kind: AssetKind,
    asset_path: Option<PathBuf>,
    meta_path: Option<PathBuf>,
    identity: Option<AssetIdentity>,
}

impl KnownAsset {
    fn from_project(asset: unity_package_core::ProjectAsset) -> Self {
        Self {
            path: asset.path,
            kind: asset.kind,
            asset_path: Some(asset.asset_path),
            meta_path: Some(asset.meta_path),
            identity: None,
        }
    }

    fn from_package(asset: &PackageAsset) -> Self {
        Self {
            path: asset.path.clone(),
            kind: asset.kind,
            asset_path: None,
            meta_path: None,
            identity: Some(asset_identity(asset)),
        }
    }

    fn path(&self) -> &str {
        &self.path
    }

    fn identity(&mut self) -> Result<&AssetIdentity, CommandError> {
        if self.identity.is_none() {
            let metadata = fs::read(
                self.meta_path
                    .as_ref()
                    .expect("project inventories always have metadata paths"),
            )?;
            let content = if self.kind == AssetKind::File {
                let path = self
                    .asset_path
                    .as_ref()
                    .expect("project files always have asset paths");
                match fs::read(path) {
                    Ok(content) => Some(content),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(error) => return Err(error.into()),
                }
            } else {
                None
            };
            self.identity = Some(AssetIdentity::new(
                &self.path,
                self.kind,
                &metadata,
                content.as_deref(),
            ));
        }
        Ok(self.identity.as_ref().expect("identity is initialized"))
    }
}

fn prepare_package_assets(
    assets: &mut [PackageAsset],
    filters: &PathFilters,
    known: &mut HashMap<Guid, KnownAsset>,
    policy: GuidCollisionPolicy,
    progress: &Progress,
) -> Result<HashSet<Guid>, CommandError> {
    let mut occupied = known.keys().copied().collect::<HashSet<_>>();
    occupied.extend(assets.iter().map(|asset| asset.guid));
    let mut remaps = HashMap::new();
    let mut skipped = HashSet::new();
    for asset in assets.iter() {
        if !filters.includes(&asset.path) {
            continue;
        }
        let Some(existing) = known.get_mut(&asset.guid) else {
            continue;
        };
        let incoming_identity = asset_identity(asset);
        let existing_identity = existing.identity()?;
        if incoming_identity.is_compatible_with(existing_identity) {
            continue;
        }
        let reason = incoming_identity
            .difference(existing_identity)
            .expect("incompatible identities have a reason");
        match policy {
            GuidCollisionPolicy::Remap => {
                let replacement =
                    generate_remapped_guid(asset.guid, &asset.path, existing.path(), &occupied);
                occupied.insert(replacement);
                remaps.insert(asset.guid, replacement);
                progress.suspend(|| {
                    eprintln!(
                        "(Remapping GUID) {} -> {} for {} ({existing_path}); {reason}",
                        asset.guid,
                        replacement,
                        asset.path,
                        existing_path = existing.path()
                    )
                });
            }
            GuidCollisionPolicy::Keep => {
                skipped.insert(asset.guid);
                progress.suspend(|| {
                    eprintln!(
                        "(Keeping destination) {} ({}) conflicts with {}; {reason}",
                        asset.guid,
                        existing.path(),
                        asset.path
                    )
                });
            }
            GuidCollisionPolicy::Replace => {}
        }
    }

    if remaps.is_empty() {
        return Ok(skipped);
    }
    for asset in assets {
        if !filters.includes(&asset.path) {
            continue;
        }
        if let Some(replacement) = remaps.get(&asset.guid).copied() {
            asset.guid = replacement;
        }
        let meta = rewrite_guid_references(&asset.meta, &remaps);
        if meta.binary_unrewritten {
            report_binary_references(
                progress,
                &format!("{}.meta", asset.path),
                &meta.binary_references,
            );
        }
        asset.meta = meta.contents;
        if let Some(content) = asset.content.as_deref() {
            let rewritten = rewrite_guid_references(content, &remaps);
            if rewritten.binary_unrewritten {
                report_binary_references(progress, &asset.path, &rewritten.binary_references);
            }
            asset.content = Some(rewritten.contents);
        }
    }
    Ok(skipped)
}

fn asset_identity(asset: &PackageAsset) -> AssetIdentity {
    AssetIdentity::new(
        &asset.path,
        asset.kind,
        &asset.meta,
        asset.content.as_deref(),
    )
}

fn report_binary_references(progress: &Progress, path: &str, guids: &[Guid]) {
    progress.suspend(|| {
        let guids = guids
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        if guids.is_empty() {
            eprintln!(
                "(Warning) {path} appears to be binary; references to remapped GUIDs cannot be safely inspected or changed"
            );
        } else {
            eprintln!(
                "(Warning) {path} appears to be binary and references remapped GUID(s) {guids}; those bytes were not changed"
            );
        }
    });
}

fn write_asset(
    root: &Path,
    asset: &unity_package_core::PackageAsset,
    policy: &mut ReplacePolicy,
    progress: &Progress,
) -> Result<bool, CommandError> {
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
            && !resolve_conflict(
                policy,
                &format!("file already exists: {}", path.display()),
                progress,
            )?
        {
            return Ok(false);
        }
        let Some(content) = asset.content.as_deref() else {
            progress.suspend(|| eprintln!("(Ignored) {} (GUID: {})", asset.path, asset.guid));
            return Ok(false);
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
            progress,
        )?
    {
        return Ok(false);
    }
    fs::write(meta_path, &asset.meta)?;
    println!("{} (GUID: {})", asset.path, asset.guid);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;
    use unity_package_core::{PackageAsset, write_package};

    use super::*;

    const DIRECTORY: &str = "11111111111111111111111111111111";
    const FILE: &str = "22222222222222222222222222222222";
    const COLLIDING: &str = "33333333333333333333333333333333";

    #[test]
    fn extracts_new_children_under_a_moved_directory() {
        let root = TempDir::new().unwrap();
        let project = create_project(root.path(), "Project");
        fs::create_dir_all(project.join("Assets/Moved")).unwrap();
        fs::write(
            project.join("Assets/Moved.meta"),
            directory_metadata(DIRECTORY),
        )
        .unwrap();
        let package = package(
            root.path(),
            "moved",
            vec![
                PackageAsset {
                    guid: DIRECTORY.parse().unwrap(),
                    path: "Assets/Original".to_owned(),
                    meta: directory_metadata(DIRECTORY),
                    content: Some(Vec::new()),
                    kind: AssetKind::Directory,
                },
                PackageAsset {
                    guid: FILE.parse().unwrap(),
                    path: "Assets/Original/New.txt".to_owned(),
                    meta: format!("fileFormatVersion: 2\nguid: {FILE}\n").into_bytes(),
                    content: Some(b"new\n".to_vec()),
                    kind: AssetKind::File,
                },
            ],
        );

        run(
            extract_args(vec![package], project.clone()),
            &Progress::new(true),
        )
        .unwrap();

        assert_eq!(
            fs::read_to_string(project.join("Assets/Moved/New.txt")).unwrap(),
            "new\n"
        );
        assert!(!project.join("Assets/Original/New.txt").exists());
    }

    #[test]
    fn skips_writes_into_unity_package_cache() {
        let root = TempDir::new().unwrap();
        let project = create_project(root.path(), "Project");
        let package = package(
            root.path(),
            "cache",
            vec![PackageAsset {
                guid: FILE.parse().unwrap(),
                path: "Library/PackageCache/example/File.txt".to_owned(),
                meta: format!("fileFormatVersion: 2\nguid: {FILE}\n").into_bytes(),
                content: Some(b"unsafe\n".to_vec()),
                kind: AssetKind::File,
            }],
        );

        run(
            extract_args(vec![package], project.clone()),
            &Progress::new(true),
        )
        .unwrap();

        assert!(
            !project
                .join("Library/PackageCache/example/File.txt")
                .exists()
        );
    }

    #[test]
    fn later_packages_use_directories_created_by_earlier_packages() {
        let root = TempDir::new().unwrap();
        let project = create_project(root.path(), "Project");
        let first = package(
            root.path(),
            "first",
            vec![PackageAsset {
                guid: DIRECTORY.parse().unwrap(),
                path: "Assets/Created".to_owned(),
                meta: directory_metadata(DIRECTORY),
                content: Some(Vec::new()),
                kind: AssetKind::Directory,
            }],
        );
        let second = package(
            root.path(),
            "second",
            vec![
                PackageAsset {
                    guid: DIRECTORY.parse().unwrap(),
                    path: "Assets/Elsewhere".to_owned(),
                    meta: directory_metadata(DIRECTORY),
                    content: Some(Vec::new()),
                    kind: AssetKind::Directory,
                },
                PackageAsset {
                    guid: FILE.parse().unwrap(),
                    path: "Assets/Elsewhere/File.txt".to_owned(),
                    meta: format!("fileFormatVersion: 2\nguid: {FILE}\n").into_bytes(),
                    content: Some(b"second\n".to_vec()),
                    kind: AssetKind::File,
                },
            ],
        );

        run(
            extract_args(vec![first, second], project.clone()),
            &Progress::new(true),
        )
        .unwrap();

        assert_eq!(
            fs::read_to_string(project.join("Assets/Created/File.txt")).unwrap(),
            "second\n"
        );
    }

    #[test]
    fn remaps_incompatible_collision_and_all_package_references() {
        let root = TempDir::new().unwrap();
        let project = create_project(root.path(), "Project");
        fs::write(project.join("Assets/Existing.png"), b"existing\n").unwrap();
        fs::write(
            project.join("Assets/Existing.png.meta"),
            format!("fileFormatVersion: 2\nguid: {COLLIDING}\nTextureImporter:\n"),
        )
        .unwrap();
        let package = package(
            root.path(),
            "collision",
            vec![
                PackageAsset {
                    guid: FILE.parse().unwrap(),
                    path: "Assets/Example.prefab".to_owned(),
                    meta: format!("fileFormatVersion: 2\nguid: {FILE}\nPrefabImporter:\n")
                        .into_bytes(),
                    content: Some(
                        format!(
                            "%YAML 1.1\n--- !u!114 &1\nm_Material: {{fileID: 0, guid: {COLLIDING}, type: 2}}\n"
                        )
                        .into_bytes(),
                    ),
                    kind: AssetKind::File,
                },
                PackageAsset {
                    guid: COLLIDING.parse().unwrap(),
                    path: "Assets/Incoming.mat".to_owned(),
                    meta: format!(
                        "fileFormatVersion: 2\nguid: {COLLIDING}\nNativeFormatImporter:\n"
                    )
                    .into_bytes(),
                    content: Some(b"%YAML 1.1\n--- !u!21 &1\n".to_vec()),
                    kind: AssetKind::File,
                },
            ],
        );

        run(
            extract_args_with_policy(vec![package], project.clone(), false, false, false),
            &Progress::new(true),
        )
        .unwrap();

        let incoming_meta = fs::read(project.join("Assets/Incoming.mat.meta")).unwrap();
        let replacement = unity_package_core::read_guid(&incoming_meta).unwrap();
        assert_ne!(replacement.to_string(), COLLIDING);
        let prefab = fs::read_to_string(project.join("Assets/Example.prefab")).unwrap();
        assert!(prefab.contains(&replacement.to_string()));
        assert!(!prefab.contains(COLLIDING));
        assert_eq!(
            unity_package_core::read_guid(
                &fs::read(project.join("Assets/Existing.png.meta")).unwrap()
            )
            .unwrap()
            .to_string(),
            COLLIDING
        );
    }

    #[test]
    fn keep_skips_incompatible_colliding_owner() {
        let root = TempDir::new().unwrap();
        let project = create_project(root.path(), "Project");
        fs::write(project.join("Assets/Existing.png"), b"existing\n").unwrap();
        fs::write(
            project.join("Assets/Existing.png.meta"),
            format!("fileFormatVersion: 2\nguid: {COLLIDING}\nTextureImporter:\n"),
        )
        .unwrap();
        let package = package(
            root.path(),
            "keep-collision",
            vec![PackageAsset {
                guid: COLLIDING.parse().unwrap(),
                path: "Assets/Incoming.mat".to_owned(),
                meta: format!("fileFormatVersion: 2\nguid: {COLLIDING}\nNativeFormatImporter:\n")
                    .into_bytes(),
                content: Some(b"%YAML 1.1\n--- !u!21 &1\n".to_vec()),
                kind: AssetKind::File,
            }],
        );

        run(
            extract_args_with_policy(vec![package], project.clone(), false, true, false),
            &Progress::new(true),
        )
        .unwrap();

        assert!(!project.join("Assets/Incoming.mat").exists());
        assert_eq!(
            fs::read_to_string(project.join("Assets/Existing.png")).unwrap(),
            "existing\n"
        );
    }

    #[test]
    fn replace_preserves_incompatible_guid_overwrite_behavior() {
        let root = TempDir::new().unwrap();
        let project = create_project(root.path(), "Project");
        fs::write(project.join("Assets/Existing.png"), b"existing\n").unwrap();
        fs::write(
            project.join("Assets/Existing.png.meta"),
            format!("fileFormatVersion: 2\nguid: {COLLIDING}\nTextureImporter:\n"),
        )
        .unwrap();
        let package = package(
            root.path(),
            "replace-collision",
            vec![PackageAsset {
                guid: COLLIDING.parse().unwrap(),
                path: "Assets/Incoming.mat".to_owned(),
                meta: format!("fileFormatVersion: 2\nguid: {COLLIDING}\nNativeFormatImporter:\n")
                    .into_bytes(),
                content: Some(b"%YAML 1.1\n--- !u!21 &1\n".to_vec()),
                kind: AssetKind::File,
            }],
        );

        run(
            extract_args_with_policy(vec![package], project.clone(), true, false, false),
            &Progress::new(true),
        )
        .unwrap();

        assert_eq!(
            unity_package_core::read_guid(
                &fs::read(project.join("Assets/Incoming.mat.meta")).unwrap()
            )
            .unwrap()
            .to_string(),
            COLLIDING
        );
    }

    #[test]
    fn dry_run_previews_remap_without_writing() {
        let root = TempDir::new().unwrap();
        let project = create_project(root.path(), "Project");
        fs::write(project.join("Assets/Existing.png"), b"existing\n").unwrap();
        fs::write(
            project.join("Assets/Existing.png.meta"),
            format!("fileFormatVersion: 2\nguid: {COLLIDING}\nTextureImporter:\n"),
        )
        .unwrap();
        let package = package(
            root.path(),
            "dry-run-collision",
            vec![PackageAsset {
                guid: COLLIDING.parse().unwrap(),
                path: "Assets/Incoming.mat".to_owned(),
                meta: format!("fileFormatVersion: 2\nguid: {COLLIDING}\nNativeFormatImporter:\n")
                    .into_bytes(),
                content: Some(b"%YAML 1.1\n--- !u!21 &1\n".to_vec()),
                kind: AssetKind::File,
            }],
        );

        run(
            extract_args_with_policy(vec![package], project.clone(), false, false, true),
            &Progress::new(true),
        )
        .unwrap();

        assert!(!project.join("Assets/Incoming.mat").exists());
    }

    #[test]
    fn default_output_prefers_enclosing_unity_project_over_package_parent() {
        let root = TempDir::new().unwrap();
        let project = create_project(root.path(), "Project");
        let nested = project.join("Assets/Subfolder");
        fs::create_dir_all(&nested).unwrap();
        let external_package = root.path().join("Other/example.unitypackage");
        let bare_package = PathBuf::from("example.unitypackage");

        assert_eq!(
            resolve_default_output(std::slice::from_ref(&external_package), &project).unwrap(),
            Some(project.clone())
        );
        assert_eq!(
            resolve_default_output(&[external_package], &nested).unwrap(),
            Some(project.clone())
        );
        assert_eq!(
            resolve_default_output(&[bare_package], &nested).unwrap(),
            Some(project)
        );
    }

    #[test]
    fn default_output_falls_back_to_package_parent_or_listing_outside_project() {
        let root = TempDir::new().unwrap();
        let outside = root.path().join("Outside");
        let package_dir = root.path().join("PackagesDir");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&package_dir).unwrap();
        let package_with_parent = package_dir.join("example.unitypackage");
        let bare_package = PathBuf::from("example.unitypackage");

        assert_eq!(
            resolve_default_output(&[package_with_parent], &outside).unwrap(),
            Some(package_dir)
        );
        assert_eq!(
            resolve_default_output(&[bare_package], &outside).unwrap(),
            None
        );
    }

    #[test]
    fn positional_directory_is_detected_in_any_position() {
        let root = TempDir::new().unwrap();
        let cwd = root.path();
        let dest = cwd.join("dest");
        fs::create_dir_all(&dest).unwrap();
        let first = PathBuf::from("first.unitypackage");
        let second = PathBuf::from("second.unitypackage");
        let rel_dest = PathBuf::from("dest");

        let at_end = resolve_extract_inputs(
            vec![first.clone(), second.clone(), rel_dest.clone()],
            None,
            cwd,
        )
        .unwrap();
        assert_eq!(at_end.packages, vec![first.clone(), second.clone()]);
        assert_eq!(at_end.output, Some(rel_dest.clone()));

        let at_start = resolve_extract_inputs(
            vec![rel_dest.clone(), first.clone(), second.clone()],
            None,
            cwd,
        )
        .unwrap();
        assert_eq!(at_start.packages, vec![first.clone(), second.clone()]);
        assert_eq!(at_start.output, Some(rel_dest.clone()));

        let in_middle = resolve_extract_inputs(
            vec![first.clone(), rel_dest.clone(), second.clone()],
            None,
            cwd,
        )
        .unwrap();
        assert_eq!(in_middle.packages, vec![first, second]);
        assert_eq!(in_middle.output, Some(rel_dest));
    }

    #[test]
    fn positional_directory_overrides_enclosing_unity_project() {
        let root = TempDir::new().unwrap();
        let project = create_project(root.path(), "Project");
        let other = root.path().join("Other");
        fs::create_dir_all(&other).unwrap();
        let pkg = root.path().join("example.unitypackage");

        let resolved =
            resolve_extract_inputs(vec![pkg.clone(), other.clone()], None, &project).unwrap();
        assert_eq!(resolved.packages, vec![pkg]);
        assert_eq!(resolved.output, Some(other));
    }

    #[test]
    fn multiple_positional_directories_error() {
        let root = TempDir::new().unwrap();
        let cwd = root.path();
        let dir1 = cwd.join("dir1");
        let dir2 = cwd.join("dir2");
        fs::create_dir_all(&dir1).unwrap();
        fs::create_dir_all(&dir2).unwrap();
        let pkg = PathBuf::from("example.unitypackage");

        let distinct = resolve_extract_inputs(
            vec![pkg.clone(), PathBuf::from("dir1"), PathBuf::from("dir2")],
            None,
            cwd,
        )
        .err()
        .expect("expected error for multiple directories");
        assert!(matches!(distinct, CommandError::InvalidArguments(_)));
        assert_eq!(distinct.exit_code(), 2);

        let duplicate = resolve_extract_inputs(
            vec![pkg, PathBuf::from("dir1"), PathBuf::from("./dir1")],
            None,
            cwd,
        )
        .err()
        .expect("expected error for duplicate directory arguments");
        assert!(matches!(duplicate, CommandError::InvalidArguments(_)));
        assert_eq!(duplicate.exit_code(), 2);
    }

    #[test]
    fn positional_directory_conflicts_with_output_flag() {
        let root = TempDir::new().unwrap();
        let cwd = root.path();
        fs::create_dir_all(cwd.join("dest")).unwrap();

        let error = resolve_extract_inputs(
            vec![PathBuf::from("example.unitypackage"), PathBuf::from("dest")],
            Some(PathBuf::from("other")),
            cwd,
        )
        .err()
        .expect("expected error when combining --output with positional directory");
        assert!(matches!(error, CommandError::InvalidArguments(_)));
        assert_eq!(error.exit_code(), 2);
    }

    #[test]
    fn directory_only_argument_errors_without_packages() {
        let root = TempDir::new().unwrap();
        let cwd = root.path();
        fs::create_dir_all(cwd.join("dest")).unwrap();

        let error = resolve_extract_inputs(vec![PathBuf::from("dest")], None, cwd)
            .err()
            .expect("expected error when no packages are provided");
        assert!(matches!(error, CommandError::InvalidArguments(_)));
        assert_eq!(error.exit_code(), 2);
    }

    #[test]
    fn non_existent_output_flag_is_preserved() {
        let root = TempDir::new().unwrap();
        let cwd = root.path();
        let output = cwd.join("NewDestination");
        let pkg = PathBuf::from("example.unitypackage");

        let resolved =
            resolve_extract_inputs(vec![pkg.clone()], Some(output.clone()), cwd).unwrap();
        assert_eq!(resolved.packages, vec![pkg]);
        assert_eq!(resolved.output, Some(output));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_to_directory_is_detected_as_destination() {
        let root = TempDir::new().unwrap();
        let cwd = root.path();
        let target = cwd.join("real_dir");
        let link = cwd.join("link_dir");
        fs::create_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let pkg = PathBuf::from("example.unitypackage");

        let resolved = resolve_extract_inputs(vec![pkg.clone(), link.clone()], None, cwd).unwrap();
        assert_eq!(resolved.packages, vec![pkg]);
        assert_eq!(resolved.output, Some(link));
    }

    #[test]
    fn extracts_into_positional_directory_without_output_flag() {
        let root = TempDir::new().unwrap();
        let dest = create_project(root.path(), "Dest");
        let pkg = package(
            root.path(),
            "positional",
            vec![PackageAsset {
                guid: FILE.parse().unwrap(),
                path: "Assets/Hello.txt".to_owned(),
                meta: format!("fileFormatVersion: 2\nguid: {FILE}\n").into_bytes(),
                content: Some(b"hello\n".to_vec()),
                kind: AssetKind::File,
            }],
        );

        let args = ExtractArgs {
            packages: vec![dest.clone(), pkg],
            output: None,
            dry_run: false,
            filters: Vec::new(),
            replace: false,
            keep: true,
            skip_guid_probing: false,
        };
        run(args, &Progress::new(true)).unwrap();

        assert_eq!(
            fs::read_to_string(dest.join("Assets/Hello.txt")).unwrap(),
            "hello\n"
        );
    }

    fn extract_args(packages: Vec<PathBuf>, output: PathBuf) -> ExtractArgs {
        extract_args_with_policy(packages, output, false, true, false)
    }

    fn extract_args_with_policy(
        packages: Vec<PathBuf>,
        output: PathBuf,
        replace: bool,
        keep: bool,
        dry_run: bool,
    ) -> ExtractArgs {
        ExtractArgs {
            packages,
            output: Some(output),
            dry_run,
            filters: Vec::new(),
            replace,
            keep,
            skip_guid_probing: false,
        }
    }

    fn create_project(root: &Path, name: &str) -> PathBuf {
        let project = root.join(name);
        fs::create_dir_all(project.join("Assets")).unwrap();
        fs::create_dir_all(project.join("Packages")).unwrap();
        fs::create_dir_all(project.join("ProjectSettings")).unwrap();
        fs::write(
            project.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.0f1\n",
        )
        .unwrap();
        project
    }

    fn package(root: &Path, name: &str, assets: Vec<PackageAsset>) -> PathBuf {
        let path = root.join(format!("{name}.unitypackage"));
        write_package(fs::File::create(&path).unwrap(), &assets, 5).unwrap();
        path
    }

    fn directory_metadata(guid: &str) -> Vec<u8> {
        format!("fileFormatVersion: 2\nguid: {guid}\nfolderAsset: yes\n").into_bytes()
    }
}
