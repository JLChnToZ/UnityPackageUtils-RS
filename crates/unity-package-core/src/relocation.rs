use std::borrow::{Borrow, Cow};
use std::collections::HashMap;

use crate::asset::{AssetKind, Guid, PackageAsset, ProjectAsset};
use crate::paths::{PathError, normalize_relative_path};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectoryIdentity {
    pub guid: Guid,
    pub path: String,
}

impl DirectoryIdentity {
    pub fn new(guid: Guid, path: impl Into<String>) -> Self {
        Self {
            guid,
            path: path.into(),
        }
    }
}

impl From<&PackageAsset> for DirectoryIdentity {
    fn from(asset: &PackageAsset) -> Self {
        Self::new(asset.guid, asset.path.clone())
    }
}

impl From<&ProjectAsset> for DirectoryIdentity {
    fn from(asset: &ProjectAsset) -> Self {
        Self::new(asset.guid, asset.path.clone())
    }
}

#[derive(Clone, Debug, Default)]
pub struct PathRelocator {
    package_directories: HashMap<String, Guid>,
    destination_directories: HashMap<String, Guid>,
    destination_paths_by_guid: HashMap<Guid, Option<String>>,
}

impl PathRelocator {
    pub fn new(
        package_directories: impl IntoIterator<Item = DirectoryIdentity>,
        destination_directories: impl IntoIterator<Item = DirectoryIdentity>,
    ) -> Self {
        Self::new_borrowed(package_directories, destination_directories)
    }

    pub fn new_borrowed<P, D, PI, DI>(package_directories: P, destination_directories: D) -> Self
    where
        P: IntoIterator<Item = PI>,
        D: IntoIterator<Item = DI>,
        PI: Borrow<DirectoryIdentity>,
        DI: Borrow<DirectoryIdentity>,
    {
        let mut relocator = Self::default();
        for directory in package_directories {
            let directory = directory.borrow();
            if let Ok(path) = normalize_path_key(&directory.path) {
                relocator.package_directories.insert(path, directory.guid);
            }
        }
        for directory in destination_directories {
            let directory = directory.borrow();
            let Ok(path) = normalize_relative_path(&directory.path) else {
                continue;
            };
            if is_package_cache_path(&path) {
                continue;
            }
            relocator
                .destination_directories
                .insert(path.to_ascii_lowercase(), directory.guid);
            let entry = relocator
                .destination_paths_by_guid
                .entry(directory.guid)
                .or_insert_with(|| Some(path.clone()));
            if entry
                .as_deref()
                .is_some_and(|existing| !existing.eq_ignore_ascii_case(&path))
            {
                *entry = None;
            }
        }
        relocator
    }

    pub fn relocate(&self, path: &str, kind: AssetKind) -> Result<String, PathError> {
        let path = normalize_relative_path(path)?;
        let parts = path.split('/').collect::<Vec<_>>();
        let mut resolved = parts[0].to_owned();
        let directory_components = if kind == AssetKind::Directory {
            parts.len()
        } else {
            parts.len().saturating_sub(1)
        };

        for index in 1..directory_components {
            let named_path = format!("{resolved}/{}", parts[index]);
            let named_key = named_path.to_ascii_lowercase();
            let package_path = parts[..=index].join("/");
            if self.destination_directories.contains_key(&named_key) {
                resolved = named_path;
                continue;
            }
            let Some(guid) = self
                .package_directories
                .get(&package_path.to_ascii_lowercase())
                .copied()
            else {
                resolved = named_path;
                continue;
            };
            if let Some(Some(guid_path)) = self.destination_paths_by_guid.get(&guid)
                && !is_package_cache_path(guid_path)
            {
                resolved.clone_from(guid_path);
                continue;
            }
            resolved = named_path;
        }

        if kind == AssetKind::File {
            resolved.push('/');
            resolved.push_str(parts[parts.len() - 1]);
        }
        Ok(resolved)
    }
}

pub fn is_package_cache_path(path: &str) -> bool {
    let path: Cow<'_, str> = if path.contains('\\') {
        Cow::Owned(path.replace('\\', "/"))
    } else {
        Cow::Borrowed(path)
    };
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    parts
        .next()
        .is_some_and(|part| part.eq_ignore_ascii_case("Library"))
        && parts
            .next()
            .is_some_and(|part| part.eq_ignore_ascii_case("PackageCache"))
}

fn normalize_path_key(path: &str) -> Result<String, PathError> {
    normalize_relative_path(path).map(|path| path.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(path: &str, guid: &str) -> DirectoryIdentity {
        DirectoryIdentity::new(guid.parse().unwrap(), path)
    }

    #[test]
    fn routes_children_to_a_directory_moved_by_guid() {
        let guid = "11111111111111111111111111111111";
        let relocator = PathRelocator::new(
            [directory("Assets/Old", guid)],
            [directory("Assets/Moved", guid)],
        );

        assert_eq!(
            relocator
                .relocate("Assets/Old/New.txt", AssetKind::File)
                .unwrap(),
            "Assets/Moved/New.txt"
        );
    }

    #[test]
    fn routes_nested_directories_at_each_guid_depth() {
        let parent = "11111111111111111111111111111111";
        let child = "22222222222222222222222222222222";
        let relocator = PathRelocator::new(
            [
                directory("Assets/Old", parent),
                directory("Assets/Old/Child", child),
            ],
            [
                directory("Assets/Moved", parent),
                directory("Assets/Elsewhere", child),
            ],
        );

        assert_eq!(
            relocator
                .relocate("Assets/Old/Child/New.txt", AssetKind::File)
                .unwrap(),
            "Assets/Elsewhere/New.txt"
        );
    }

    #[test]
    fn routes_guid_matches_across_writable_project_roots() {
        let guid = "11111111111111111111111111111111";
        let relocator = PathRelocator::new(
            [directory("Assets/Old", guid)],
            [directory("Packages/Moved", guid)],
        );

        assert_eq!(
            relocator
                .relocate("Assets/Old/New.txt", AssetKind::File)
                .unwrap(),
            "Packages/Moved/New.txt"
        );
    }

    #[test]
    fn exact_directory_name_has_priority_over_matching_guid() {
        let guid = "11111111111111111111111111111111";
        let relocator = PathRelocator::new(
            [directory("Assets/Example", guid)],
            [
                directory("Assets/Example", "22222222222222222222222222222222"),
                directory("Assets/Moved", guid),
            ],
        );

        assert_eq!(
            relocator
                .relocate("Assets/Example/New.txt", AssetKind::File)
                .unwrap(),
            "Assets/Example/New.txt"
        );
    }

    #[test]
    fn falls_back_to_original_path_without_directory_guids() {
        let relocator = PathRelocator::new([], []);

        assert_eq!(
            relocator
                .relocate("Assets/Original/New.txt", AssetKind::File)
                .unwrap(),
            "Assets/Original/New.txt"
        );
    }

    #[test]
    fn never_routes_into_package_cache() {
        let guid = "11111111111111111111111111111111";
        let relocator = PathRelocator::new(
            [directory("Packages/Example", guid)],
            [directory("Library/PackageCache/Example", guid)],
        );

        assert_eq!(
            relocator
                .relocate("Packages/Example/New.txt", AssetKind::File)
                .unwrap(),
            "Packages/Example/New.txt"
        );
    }

    #[test]
    fn recognizes_package_cache_case_insensitively() {
        assert!(is_package_cache_path(
            r"Library\PackageCache\com.example\file.txt"
        ));
        assert!(!is_package_cache_path("Library/PackageCacheData/file.txt"));
    }
}
