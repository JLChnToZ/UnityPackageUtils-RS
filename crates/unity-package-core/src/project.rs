use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::asset::{AssetKind, Guid, ProjectAsset};
use crate::package::is_folder_metadata;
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
    let starts = if paths.is_empty() {
        vec![cwd.clone()]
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
                    absolute.parent().unwrap_or(&cwd).to_path_buf()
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
    let root = root.canonicalize()?;
    if !is_unity_project(&root) {
        return Err(ProjectError::NotAProject(root));
    }
    let mut result = Vec::new();
    for start in ["Assets", "Packages", "Library/PackageCache"] {
        enumerate_root(
            &root,
            &root.join(start),
            include_orphan_metadata,
            &mut result,
        )?;
    }
    Ok(result)
}

fn enumerate_root(
    root: &Path,
    start: &Path,
    include_orphan_metadata: bool,
    output: &mut Vec<ProjectAsset>,
) -> Result<(), ProjectError> {
    let mut queue = VecDeque::from([start.to_path_buf()]);
    while let Some(directory) = queue.pop_front() {
        if !directory.is_dir() {
            continue;
        }
        let relative = directory.strip_prefix(root).unwrap_or(&directory);
        if should_skip(relative, &directory) {
            continue;
        }
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                queue.push_back(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("meta"))
                && let Some(name) = path.file_name().and_then(|name| name.to_str())
            {
                let asset_path = path.with_file_name(&name[..name.len() - 5]);
                if !asset_path.exists() && !include_orphan_metadata {
                    continue;
                }
                let metadata = fs::read(&path)?;
                let Some(guid) = read_guid(&metadata) else {
                    continue;
                };
                let relative = asset_path.strip_prefix(root).unwrap_or(&asset_path);
                output.push(ProjectAsset {
                    guid,
                    path: relative.to_string_lossy().replace('\\', "/"),
                    asset_path: asset_path.clone(),
                    meta_path: path,
                    kind: if is_folder_metadata(&metadata) {
                        AssetKind::Directory
                    } else {
                        AssetKind::File
                    },
                });
            }
        }
    }
    Ok(())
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
}
