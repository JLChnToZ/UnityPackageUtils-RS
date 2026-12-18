use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Guid([u8; 16]);

impl Guid {
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl fmt::Display for Guid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl FromStr for Guid {
    type Err = GuidError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = value.trim();
        if value.len() != 32 {
            return Err(GuidError(value.to_owned()));
        }
        let mut bytes = [0; 16];
        for (index, pair) in value.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            let text = std::str::from_utf8(pair).map_err(|_| GuidError(value.to_owned()))?;
            bytes[index] = u8::from_str_radix(text, 16).map_err(|_| GuidError(value.to_owned()))?;
        }
        Ok(Self(bytes))
    }
}

#[derive(Debug, Error)]
#[error("invalid Unity GUID: {0}")]
pub struct GuidError(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssetKind {
    File,
    Directory,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageAsset {
    pub guid: Guid,
    pub path: String,
    pub meta: Vec<u8>,
    pub content: Option<Vec<u8>>,
    pub kind: AssetKind,
}

impl PackageAsset {
    pub fn is_directory(&self) -> bool {
        self.kind == AssetKind::Directory
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectAsset {
    pub guid: Guid,
    pub path: String,
    pub asset_path: PathBuf,
    pub meta_path: PathBuf,
    pub kind: AssetKind,
}

impl ProjectAsset {
    pub fn is_directory(&self) -> bool {
        self.kind == AssetKind::Directory
    }
}
