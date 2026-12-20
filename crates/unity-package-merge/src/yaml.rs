use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::MergeError;

pub struct UnityYamlMergeRunner {
    executable: PathBuf,
}

impl UnityYamlMergeRunner {
    pub fn new(executable: &Path) -> Result<Self, MergeError> {
        if !executable.is_file() {
            return Err(MergeError::InvalidArguments(format!(
                "UnityYAMLMerge executable was not found: {}",
                executable.display()
            )));
        }
        Ok(Self {
            executable: executable.canonicalize()?,
        })
    }

    pub fn try_merge(
        &self,
        base: &[u8],
        local: &[u8],
        upstream: &[u8],
        session: &Path,
    ) -> Result<Option<Vec<u8>>, MergeError> {
        let mut hash = Sha256::new();
        hash.update(base);
        hash.update(local);
        hash.update(upstream);
        let digest = hash.finalize();
        let folder = session.join(
            digest
                .iter()
                .take(8)
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
        );
        fs::create_dir_all(&folder)?;
        let base_path = folder.join("base");
        let local_path = folder.join("local");
        let upstream_path = folder.join("upstream");
        let output_path = folder.join("output");
        fs::write(&base_path, base)?;
        fs::write(&local_path, local)?;
        fs::write(&upstream_path, upstream)?;
        fs::write(&output_path, local)?;
        let output = Command::new(&self.executable)
            .arg("merge")
            .arg("-p")
            .arg(&base_path)
            .arg(&local_path)
            .arg(&upstream_path)
            .arg(&output_path)
            .output()?;
        if !output.status.success() {
            return Ok(None);
        }
        let merged = fs::read(output_path)?;
        if crate::contains_conflict_markers(&merged) {
            Ok(None)
        } else {
            Ok(Some(merged))
        }
    }
}
