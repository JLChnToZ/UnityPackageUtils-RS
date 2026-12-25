use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::asset::{AssetKind, Guid, ProjectAsset};
use crate::paths::{PathError, relative_file_name};

#[derive(Debug, Error)]
pub enum ProjectError {
    #[error("not a Unity project: {0}")]
    NotAProject(PathBuf),
    #[error("no common Unity project root was found")]
    NoCommonRoot,
    #[error("failed to read Unity project: {0}")]
    Io(#[from] std::io::Error),
    #[error("project path could not be normalized: {0}")]
    Path(#[from] PathError),
}

pub const PROJECT_SCAN_PROGRESS_TOTAL: u16 = 10_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectScanProgress {
    pub path: PathBuf,
    pub depth: usize,
    pub completed: usize,
    pub total: usize,
    pub position: u16,
}

pub fn is_unity_project(path: &Path) -> bool {
    path.join("Assets").is_dir()
        && path.join("Packages").is_dir()
        && path
            .join("ProjectSettings")
            .join("ProjectVersion.txt")
            .is_file()
}

pub fn find_project_root(paths: &[PathBuf]) -> Result<PathBuf, ProjectError> {
    let cwd = std::env::current_dir()?;
    find_project_root_from(&cwd, paths)
}

pub fn find_project_root_from(cwd: &Path, paths: &[PathBuf]) -> Result<PathBuf, ProjectError> {
    let starts = if paths.is_empty() {
        vec![cwd.to_path_buf()]
    } else {
        paths
            .iter()
            .map(|path| {
                let absolute = if path.is_absolute() {
                    path.clone()
                } else {
                    cwd.join(path)
                };
                if absolute.is_file() {
                    absolute.parent().unwrap_or(cwd).to_path_buf()
                } else {
                    absolute
                }
            })
            .collect()
    };
    let mut common = starts[0].clone();
    for path in &starts[1..] {
        while !path.starts_with(&common) {
            if !common.pop() {
                return Err(ProjectError::NoCommonRoot);
            }
        }
    }
    let mut candidate = Some(common.as_path());
    while let Some(path) = candidate {
        if is_unity_project(path) {
            return Ok(path.to_path_buf());
        }
        candidate = path.parent();
    }
    Err(ProjectError::NoCommonRoot)
}

pub fn read_project(
    root: &Path,
    include_orphan_metadata: bool,
) -> Result<Vec<ProjectAsset>, ProjectError> {
    read_project_with_scan_progress(root, include_orphan_metadata, |_| {})
}

pub fn read_project_with_progress(
    root: &Path,
    include_orphan_metadata: bool,
    mut on_directory: impl FnMut(&Path),
) -> Result<Vec<ProjectAsset>, ProjectError> {
    let mut visited = HashSet::new();
    read_project_with_scan_progress(root, include_orphan_metadata, |progress| {
        if visited.insert(progress.path.clone()) {
            on_directory(&progress.path);
        }
    })
}

pub fn read_project_with_scan_progress(
    root: &Path,
    include_orphan_metadata: bool,
    mut on_progress: impl FnMut(ProjectScanProgress),
) -> Result<Vec<ProjectAsset>, ProjectError> {
    let root = root.canonicalize()?;
    if !is_unity_project(&root) {
        return Err(ProjectError::NotAProject(root));
    }
    let mut result = Vec::new();
    let roots = ["Assets", "Packages", "Library/PackageCache"]
        .into_iter()
        .map(|start| root.join(start))
        .filter(|start| start.is_dir())
        .collect::<Vec<_>>();
    for (index, start) in roots.iter().enumerate() {
        let range_start = PROJECT_SCAN_PROGRESS_TOTAL as usize * index / roots.len();
        let range_end = PROJECT_SCAN_PROGRESS_TOTAL as usize * (index + 1) / roots.len();
        enumerate_directory(
            &root,
            start,
            include_orphan_metadata,
            &mut result,
            &mut on_progress,
            ScanRange {
                start: range_start,
                end: range_end,
                depth: 0,
            },
        )?;
    }
    Ok(result)
}

enum ScanItem {
    Directory(PathBuf),
    Metadata { path: PathBuf, asset_path: PathBuf },
}

#[derive(Clone, Copy)]
struct ScanRange {
    start: usize,
    end: usize,
    depth: usize,
}

fn enumerate_directory(
    root: &Path,
    directory: &Path,
    include_orphan_metadata: bool,
    output: &mut Vec<ProjectAsset>,
    on_progress: &mut impl FnMut(ProjectScanProgress),
    range: ScanRange,
) -> Result<(), ProjectError> {
    if !directory.is_dir() {
        return Ok(());
    }
    let relative = directory.strip_prefix(root).unwrap_or(directory);
    if should_skip(relative, directory) {
        return Ok(());
    }

    on_progress(ProjectScanProgress {
        path: directory.to_path_buf(),
        depth: range.depth,
        completed: 0,
        total: 0,
        position: range.start as u16,
    });

    let entries = fs::read_dir(directory)?.collect::<Result<Vec<_>, _>>()?;
    let mut entry_types = HashMap::<OsString, fs::FileType>::with_capacity(entries.len());
    let mut items = Vec::new();
    for entry in &entries {
        let file_type = entry.file_type()?;
        entry_types.insert(entry.file_name(), file_type);
    }
    for entry in &entries {
        let path = entry.path();
        let file_type = entry_types
            .get(&entry.file_name())
            .copied()
            .expect("all directory entries were classified");
        let is_directory = file_type.is_dir() || (file_type.is_symlink() && path.is_dir());
        if is_directory {
            let relative = path.strip_prefix(root).unwrap_or(&path);
            if !should_skip(relative, &path) {
                items.push(ScanItem::Directory(path));
            }
            continue;
        }
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("meta"))
            || path.file_name().and_then(|name| name.to_str()).is_none()
        {
            continue;
        }
        let name = path.file_name().and_then(|name| name.to_str()).unwrap();
        let asset_name = &name[..name.len() - 5];
        let asset_path = path.with_file_name(asset_name);
        if !include_orphan_metadata {
            let Some(asset_type) = entry_types.get(&OsString::from(asset_name)) else {
                continue;
            };
            if asset_type.is_symlink() && !asset_path.exists() {
                continue;
            }
        }
        items.push(ScanItem::Metadata { path, asset_path });
    }
    items.sort_by(|left, right| left.path().cmp(right.path()));

    let total = items.len();
    on_progress(ProjectScanProgress {
        path: directory.to_path_buf(),
        depth: range.depth,
        completed: 0,
        total,
        position: range.start as u16,
    });
    if total == 0 {
        on_progress(ProjectScanProgress {
            path: directory.to_path_buf(),
            depth: range.depth,
            completed: 0,
            total,
            position: range.end as u16,
        });
        return Ok(());
    }

    for (index, item) in items.into_iter().enumerate() {
        let item_start = range.start + (range.end - range.start) * index / total;
        let item_end = range.start + (range.end - range.start) * (index + 1) / total;
        match item {
            ScanItem::Directory(path) => enumerate_directory(
                root,
                &path,
                include_orphan_metadata,
                output,
                on_progress,
                ScanRange {
                    start: item_start,
                    end: item_end,
                    depth: range.depth + 1,
                },
            )?,
            ScanItem::Metadata { path, asset_path } => {
                let metadata = fs::read(&path)?;
                if let Some((guid, kind)) = read_project_metadata(&metadata) {
                    let relative = asset_path.strip_prefix(root).unwrap_or(&asset_path);
                    output.push(ProjectAsset {
                        guid,
                        path: relative.to_string_lossy().replace('\\', "/"),
                        asset_path,
                        meta_path: path,
                        kind,
                    });
                }
            }
        }
        on_progress(ProjectScanProgress {
            path: directory.to_path_buf(),
            depth: range.depth,
            completed: index + 1,
            total,
            position: item_end as u16,
        });
    }
    Ok(())
}

impl ScanItem {
    fn path(&self) -> &Path {
        match self {
            Self::Directory(path) => path,
            Self::Metadata { path, .. } => path,
        }
    }
}

fn read_project_metadata(metadata: &[u8]) -> Option<(Guid, AssetKind)> {
    let text = String::from_utf8_lossy(metadata);
    let mut guid = None;
    let mut kind = AssetKind::File;
    for line in text.lines() {
        if guid.is_none()
            && let Some(value) = line.strip_prefix("guid:")
        {
            guid = value.trim().parse().ok();
        }
        if let Some((key, value)) = line.split_once(':')
            && key.trim() == "folderAsset"
            && matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "yes" | "true" | "1"
            )
        {
            kind = AssetKind::Directory;
        }
    }
    guid.map(|guid| (guid, kind))
}

fn should_skip(relative: &Path, absolute: &Path) -> bool {
    let name = relative_file_name(absolute)
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    name.ends_with('~')
        || name.eq_ignore_ascii_case("cvs")
        || name.to_ascii_lowercase().ends_with(".tmp")
        || (name.starts_with('.')
            && !relative
                .to_string_lossy()
                .replace('\\', "/")
                .starts_with("Assets/StreamingAssets"))
}

pub fn read_guid(metadata: &[u8]) -> Option<Guid> {
    String::from_utf8_lossy(metadata).lines().find_map(|line| {
        let value = line.strip_prefix("guid:")?;
        value.trim().parse().ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_guid_without_requiring_valid_utf8_elsewhere() {
        let metadata = b"fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\n";
        assert_eq!(
            read_guid(metadata).unwrap().to_string(),
            "0123456789abcdef0123456789abcdef"
        );
    }

    #[test]
    fn reports_directories_while_reading_project() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "unity-package-project-progress-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("Assets/Nested")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.0f1\n",
        )
        .unwrap();
        fs::write(root.join("Assets/Nested/Example.txt"), "contents\n").unwrap();
        fs::write(
            root.join("Assets/Nested/Example.txt.meta"),
            "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\n",
        )
        .unwrap();

        let mut scanned = Vec::new();
        let assets = read_project_with_progress(&root, false, |directory| {
            scanned.push(directory.to_path_buf());
        })
        .unwrap();
        let result = fs::remove_dir_all(&root);

        assert_eq!(assets.len(), 1);
        assert!(scanned.iter().any(|path| path.ends_with("Assets/Nested")));
        assert!(result.is_ok());
    }

    #[test]
    fn scans_depth_first_with_monotonic_hierarchical_progress() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "unity-package-dfs-progress-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("Assets/A/Deep")).unwrap();
        fs::create_dir_all(root.join("Assets/B")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.0f1\n",
        )
        .unwrap();
        fs::write(root.join("Assets/A/Deep/First.txt"), "first\n").unwrap();
        fs::write(
            root.join("Assets/A/Deep/First.txt.meta"),
            "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\n",
        )
        .unwrap();
        fs::write(root.join("Assets/B/Second.txt"), "second\n").unwrap();
        fs::write(
            root.join("Assets/B/Second.txt.meta"),
            "fileFormatVersion: 2\nguid: 22222222222222222222222222222222\n",
        )
        .unwrap();

        let mut progress = Vec::new();
        let assets =
            read_project_with_scan_progress(&root, false, |event| progress.push(event)).unwrap();
        let result = fs::remove_dir_all(&root);

        assert_eq!(assets[0].path, "Assets/A/Deep/First.txt");
        assert_eq!(assets[1].path, "Assets/B/Second.txt");
        assert!(
            progress
                .windows(2)
                .all(|pair| pair[0].position <= pair[1].position)
        );
        assert_eq!(
            progress.last().unwrap().position,
            PROJECT_SCAN_PROGRESS_TOTAL
        );
        let first_b = progress
            .iter()
            .position(|event| event.path.ends_with("Assets/B"))
            .unwrap();
        let last_deep = progress
            .iter()
            .rposition(|event| event.path.ends_with("Assets/A/Deep"))
            .unwrap();
        assert!(last_deep < first_b);
        assert!(progress.iter().any(|event| {
            event.path.ends_with("Assets")
                && event.depth == 0
                && event.completed == 0
                && event.total == 2
        }));
        assert!(result.is_ok());
    }

    #[test]
    fn parses_guid_and_folder_kind_in_one_pass() {
        let metadata =
            b"fileFormatVersion: 2\nguid: abcdef0123456789abcdef0123456789\nfolderAsset: yes\n";
        let (guid, kind) = read_project_metadata(metadata).unwrap();
        assert_eq!(guid.to_string(), "abcdef0123456789abcdef0123456789");
        assert_eq!(kind, AssetKind::Directory);
    }

    #[test]
    fn preserves_orphan_metadata_filtering() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "unity-package-orphan-progress-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("Assets")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.0f1\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Orphan.txt.meta"),
            "fileFormatVersion: 2\nguid: 33333333333333333333333333333333\n",
        )
        .unwrap();

        let without_orphans = read_project(&root, false).unwrap();
        let with_orphans = read_project(&root, true).unwrap();
        let result = fs::remove_dir_all(&root);

        assert!(without_orphans.is_empty());
        assert_eq!(with_orphans.len(), 1);
        assert_eq!(with_orphans[0].path, "Assets/Orphan.txt");
        assert!(result.is_ok());
    }

    #[test]
    fn finds_enclosing_project_root_from_cwd_or_subdirectory() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "unity-package-find-root-{}-{unique}",
            std::process::id()
        ));
        let project = root.join("Project");
        let nested = project.join("Assets/Nested/Deep");
        let outside = root.join("Outside");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir_all(project.join("Packages")).unwrap();
        fs::create_dir_all(project.join("ProjectSettings")).unwrap();
        fs::write(
            project.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.0f1\n",
        )
        .unwrap();
        fs::create_dir_all(&outside).unwrap();

        let from_root = find_project_root_from(&project, &[]);
        let from_nested = find_project_root_from(&nested, &[]);
        let from_outside = find_project_root_from(&outside, &[]);
        let result = fs::remove_dir_all(&root);

        assert_eq!(from_root.unwrap(), project);
        assert_eq!(from_nested.unwrap(), project);
        assert!(matches!(from_outside, Err(ProjectError::NoCommonRoot)));
        assert!(result.is_ok());
    }
}
