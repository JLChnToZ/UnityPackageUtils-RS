use std::borrow::Cow;
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use unity_package_core::{is_package_cache_path, safe_destination_path};

use crate::MergeError;
use crate::inventory::{Content, Inventory};

#[derive(Clone, Debug, Eq, PartialEq)]
enum Expected {
    Missing,
    File([u8; 32]),
    Directory,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Staged<'a> {
    File(Cow<'a, [u8]>),
    Directory,
    Delete,
}

pub(crate) enum ContentToStage<'a> {
    File(Cow<'a, [u8]>),
    Directory,
}

#[derive(Clone, Debug)]
struct Operation<'a> {
    relative_path: String,
    expected: Expected,
    staged: Staged<'a>,
}

pub struct CommitPlan<'a> {
    operations: Vec<Operation<'a>>,
    touched: HashSet<String>,
}

impl<'a> CommitPlan<'a> {
    pub fn new() -> Self {
        Self {
            operations: Vec::new(),
            touched: HashSet::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.operations.len()
    }

    pub fn delete_pair(&mut self, path: &str, inventory: &Inventory) -> Result<(), MergeError> {
        let asset = inventory
            .get_path(path)
            .ok_or_else(|| MergeError::InvalidArguments(format!("asset not found: {path}")))?;
        self.add_operation(path, expected_content(&asset.content), Staged::Delete)?;
        self.add_operation(
            &format!("{path}.meta"),
            Expected::File(hash_bytes(&asset.meta)),
            Staged::Delete,
        )?;
        Ok(())
    }

    pub fn stage_pair(
        &mut self,
        path: &str,
        content: ContentToStage<'a>,
        metadata: Cow<'a, [u8]>,
        inventory: &Inventory,
    ) -> Result<(), MergeError> {
        let existing = inventory.get_path(path);
        let unchanged = existing.is_some_and(|asset| match (&asset.content, &content) {
            (Content::File(existing), ContentToStage::File(incoming)) => {
                existing.as_slice() == incoming.as_ref()
            }
            (Content::Directory, ContentToStage::Directory) => true,
            _ => false,
        });
        if !unchanged {
            self.add_operation(
                path,
                existing.map_or(Expected::Missing, |asset| expected_content(&asset.content)),
                match content {
                    ContentToStage::File(contents) => Staged::File(contents),
                    ContentToStage::Directory => Staged::Directory,
                },
            )?;
        }
        if existing.is_none_or(|asset| asset.meta != metadata.as_ref()) {
            self.add_operation(
                &format!("{path}.meta"),
                existing.map_or(Expected::Missing, |asset| {
                    Expected::File(hash_bytes(&asset.meta))
                }),
                Staged::File(metadata),
            )?;
        }
        Ok(())
    }

    fn add_operation(
        &mut self,
        relative_path: &str,
        expected: Expected,
        staged: Staged<'a>,
    ) -> Result<(), MergeError> {
        unity_package_core::normalize_relative_path(relative_path)?;
        if is_package_cache_path(relative_path) {
            return Err(MergeError::InvalidArguments(
                "Library/PackageCache is managed by Unity and cannot be modified by merge"
                    .to_owned(),
            ));
        }
        let key = relative_path.to_ascii_lowercase();
        if !self.touched.insert(key) {
            return Ok(());
        }
        self.operations.push(Operation {
            relative_path: relative_path.to_owned(),
            expected,
            staged,
        });
        Ok(())
    }

    #[allow(dead_code)]
    pub fn commit(&self, root: &Path, session: &Path) -> Result<(), MergeError> {
        self.commit_with_hook(root, session, &mut |_| Ok(()))
    }

    pub(crate) fn commit_with_progress(
        &self,
        root: &Path,
        session: &Path,
        progress: &mut dyn FnMut(usize),
    ) -> Result<(), MergeError> {
        let mut before_apply = |index| {
            progress(index);
            Ok(())
        };
        let result = self.commit_with_hook(root, session, &mut before_apply);
        if result.is_ok() {
            progress(self.operations.len());
        }
        result
    }

    fn commit_with_hook(
        &self,
        root: &Path,
        session: &Path,
        before_apply: &mut dyn FnMut(usize) -> Result<(), MergeError>,
    ) -> Result<(), MergeError> {
        for operation in &self.operations {
            let target = safe_destination_path(root, &operation.relative_path)?;
            let actual = expected_at(&target)?;
            if actual != operation.expected {
                return Err(MergeError::Operation(format!(
                    "destination changed while merge was in progress: {}",
                    operation.relative_path
                )));
            }
        }

        let backup_root = session.join("backup");
        fs::create_dir_all(&backup_root)?;
        for (index, operation) in self.operations.iter().enumerate() {
            let target = safe_destination_path(root, &operation.relative_path)?;
            if target.is_file() {
                fs::copy(&target, backup_root.join(format!("{index}.backup")))?;
            }
        }

        let mut applied = 0;
        let result = (|| -> Result<(), MergeError> {
            for (index, operation) in self.operations.iter().enumerate() {
                applied = index + 1;
                before_apply(index)?;
                let target = safe_destination_path(root, &operation.relative_path)?;
                match &operation.staged {
                    Staged::Delete => {
                        if target.is_file() {
                            fs::remove_file(&target)?;
                        } else if target.is_dir() && fs::read_dir(&target)?.next().is_none() {
                            fs::remove_dir(&target)?;
                        }
                    }
                    Staged::File(contents) => {
                        if let Some(parent) = target.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        fs::write(&target, contents)?;
                    }
                    Staged::Directory => {
                        fs::create_dir_all(&target)?;
                    }
                }
                let expected = staged_expected(&operation.staged);
                if expected_at(&target)? != expected {
                    return Err(MergeError::Operation(format!(
                        "merged output verification failed: {}",
                        operation.relative_path
                    )));
                }
            }
            Ok(())
        })();
        if result.is_err() {
            for (index, operation) in self.operations[..applied].iter().enumerate().rev() {
                let target = safe_destination_path(root, &operation.relative_path)?;
                if target.is_file() {
                    fs::remove_file(&target)?;
                } else if target.is_dir() && fs::read_dir(&target)?.next().is_none() {
                    fs::remove_dir(&target)?;
                }
                let backup: PathBuf = backup_root.join(format!("{index}.backup"));
                if backup.is_file() {
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::copy(backup, target)?;
                }
            }
        }
        result
    }
}

fn expected_content(content: &Content) -> Expected {
    match content {
        Content::File(contents) => Expected::File(hash_bytes(contents)),
        Content::Directory => Expected::Directory,
    }
}

fn staged_expected(staged: &Staged<'_>) -> Expected {
    match staged {
        Staged::File(contents) => Expected::File(hash_bytes(contents)),
        Staged::Directory => Expected::Directory,
        Staged::Delete => Expected::Missing,
    }
}

fn expected_at(path: &Path) -> Result<Expected, MergeError> {
    if path.is_file() {
        Ok(Expected::File(hash_file(path)?))
    } else if path.is_dir() {
        Ok(Expected::Directory)
    } else {
        Ok(Expected::Missing)
    }
}

fn hash_bytes(contents: &[u8]) -> [u8; 32] {
    Sha256::digest(contents).into()
}

fn hash_file(path: &Path) -> Result<[u8; 32], MergeError> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 8192];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(hash.finalize().into())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use tempfile::TempDir;

    #[test]
    fn restores_applied_files_when_a_later_operation_fails() {
        let root = TempDir::new().unwrap();
        let session = TempDir::new().unwrap();
        create_project(root.path());
        let first = root.path().join("Assets/First.txt");
        let second = root.path().join("Assets/Second.txt");
        write_asset(root.path(), "Assets/First.txt", "old first\n");
        write_asset(root.path(), "Assets/Second.txt", "old second\n");
        let inventory = Inventory::from_project(root.path()).unwrap();
        let mut plan = CommitPlan::new();
        plan.stage_pair(
            "Assets/First.txt",
            ContentToStage::File(Cow::Owned(b"new first\n".to_vec())),
            Cow::Owned(metadata("11111111111111111111111111111111")),
            &inventory,
        )
        .unwrap();
        plan.stage_pair(
            "Assets/Second.txt",
            ContentToStage::File(Cow::Owned(b"new second\n".to_vec())),
            Cow::Owned(metadata("22222222222222222222222222222222")),
            &inventory,
        )
        .unwrap();

        let error = plan
            .commit_with_hook(root.path(), session.path(), &mut |index| {
                if index == 1 {
                    Err(MergeError::Operation("injected".to_owned()))
                } else {
                    Ok(())
                }
            })
            .unwrap_err();

        assert!(matches!(error, MergeError::Operation(_)));
        assert_eq!(fs::read_to_string(first).unwrap(), "old first\n");
        assert_eq!(fs::read_to_string(second).unwrap(), "old second\n");
    }

    #[test]
    fn detects_destination_drift_before_commit() {
        let root = TempDir::new().unwrap();
        let session = TempDir::new().unwrap();
        create_project(root.path());
        write_asset(root.path(), "Assets/First.txt", "old\n");
        let inventory = Inventory::from_project(root.path()).unwrap();
        let mut plan = CommitPlan::new();
        plan.stage_pair(
            "Assets/First.txt",
            ContentToStage::File(Cow::Owned(b"new\n".to_vec())),
            Cow::Owned(metadata("11111111111111111111111111111111")),
            &inventory,
        )
        .unwrap();
        fs::write(root.path().join("Assets/First.txt"), "drift\n").unwrap();

        assert!(matches!(
            plan.commit(root.path(), session.path()),
            Err(MergeError::Operation(_))
        ));
        assert_eq!(
            fs::read_to_string(root.path().join("Assets/First.txt")).unwrap(),
            "drift\n"
        );
    }

    fn create_project(root: &Path) {
        fs::create_dir_all(root.join("Assets")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 2022.3.0f1\n",
        )
        .unwrap();
    }

    fn write_asset(root: &Path, relative: &str, contents: &str) {
        let path = root.join(relative);
        fs::write(&path, contents).unwrap();
        let guid = if relative.contains("First") {
            "11111111111111111111111111111111"
        } else {
            "22222222222222222222222222222222"
        };
        fs::write(format!("{}.meta", path.display()), metadata(guid)).unwrap();
    }

    fn metadata(guid: &str) -> Vec<u8> {
        format!("fileFormatVersion: 2\nguid: {guid}\n").into_bytes()
    }
}
