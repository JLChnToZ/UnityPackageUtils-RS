use std::collections::HashMap;
use std::fs;
use std::path::Path;

use unity_package_core::{
    AssetKind, DirectoryIdentity, Guid, ProjectScanProgress, is_package_cache_path,
    read_package_file, read_project_with_scan_progress,
};

use crate::MergeError;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Content {
    File(Vec<u8>),
    Directory,
}

impl Content {
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::File(contents) => Some(contents),
            Self::Directory => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InventoryAsset {
    pub guid: Guid,
    pub path: String,
    pub content: Content,
    pub meta: Vec<u8>,
}

impl InventoryAsset {
    pub fn is_directory(&self) -> bool {
        matches!(self.content, Content::Directory)
    }
}

pub struct Inventory {
    by_guid: HashMap<Guid, InventoryAsset>,
    by_path: HashMap<String, Guid>,
}

impl Inventory {
    pub fn from_package(path: &Path) -> Result<Self, MergeError> {
        let mut inventory = Self {
            by_guid: HashMap::new(),
            by_path: HashMap::new(),
        };
        let assets = read_package_file(path, true)?;
        for asset in assets {
            inventory.add(InventoryAsset {
                guid: asset.guid,
                path: asset.path,
                content: if asset.kind == AssetKind::Directory {
                    Content::Directory
                } else {
                    Content::File(asset.content.unwrap_or_default())
                },
                meta: asset.meta,
            })?;
        }
        if inventory.by_guid.is_empty() {
            return Err(MergeError::InvalidArguments(format!(
                "no valid assets were found in Unity package: {}",
                path.display()
            )));
        }
        Ok(inventory)
    }

    #[allow(dead_code)]
    pub fn from_project(root: &Path) -> Result<Self, MergeError> {
        Self::from_project_with_progress(root, |_| {})
    }

    pub fn from_project_with_progress(
        root: &Path,
        on_progress: impl FnMut(ProjectScanProgress),
    ) -> Result<Self, MergeError> {
        let mut inventory = Self {
            by_guid: HashMap::new(),
            by_path: HashMap::new(),
        };
        for asset in read_project_with_scan_progress(root, false, on_progress)? {
            inventory.add(InventoryAsset {
                guid: asset.guid,
                path: asset.path,
                content: if asset.kind == AssetKind::Directory {
                    Content::Directory
                } else {
                    Content::File(fs::read(&asset.asset_path)?)
                },
                meta: fs::read(&asset.meta_path)?,
            })?;
        }
        Ok(inventory)
    }

    fn add(&mut self, asset: InventoryAsset) -> Result<(), MergeError> {
        if self.by_guid.contains_key(&asset.guid) {
            return Err(MergeError::InvalidArguments(format!(
                "duplicate GUID in inventory: {} ({})",
                asset.guid, asset.path
            )));
        }
        let path_key = asset.path.to_ascii_lowercase();
        if let Some(existing) = self.by_path.get(&path_key) {
            return Err(MergeError::InvalidArguments(format!(
                "duplicate path in inventory: {} ({existing}, {})",
                asset.path, asset.guid
            )));
        }
        self.by_path.insert(path_key, asset.guid);
        self.by_guid.insert(asset.guid, asset);
        Ok(())
    }

    pub fn guids(&self) -> impl Iterator<Item = &Guid> {
        self.by_guid.keys()
    }

    pub fn get(&self, guid: Guid) -> Option<&InventoryAsset> {
        self.by_guid.get(&guid)
    }

    pub fn get_path(&self, path: &str) -> Option<&InventoryAsset> {
        self.by_path
            .get(&path.to_ascii_lowercase())
            .and_then(|guid| self.by_guid.get(guid))
    }

    pub fn directories(&self) -> impl Iterator<Item = DirectoryIdentity> + '_ {
        self.by_guid
            .values()
            .filter(|asset| asset.is_directory())
            .filter(|asset| !is_package_cache_path(&asset.path))
            .map(|asset| DirectoryIdentity::new(asset.guid, &asset.path))
    }
}

pub fn is_likely_text(contents: &[u8]) -> bool {
    let sample = &contents[..contents.len().min(4096)];
    if sample.is_empty() {
        return true;
    }
    if sample.contains(&0) {
        return false;
    }
    let controls = sample
        .iter()
        .filter(|value| **value < 9 || (**value > 13 && **value < 32))
        .count();
    controls <= sample.len() / 100
}

pub fn is_unity_yaml(contents: &[u8]) -> bool {
    if !is_likely_text(contents) {
        return false;
    }
    let first_line = contents
        .split(|byte| *byte == b'\n')
        .next()
        .unwrap_or_default();
    let first_line = first_line.strip_suffix(b"\r").unwrap_or(first_line);
    first_line.starts_with(b"%YAML") || first_line.starts_with(b"fileFormatVersion:")
}
