mod arguments;
pub mod extract;
pub mod inspect;
pub mod merge;
pub mod pack;

pub use arguments::{ExtractArgs, InspectArgs, MergeArgs, PackArgs};

use std::io;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CommandError {
    #[error("{0}")]
    InvalidArguments(String),
    #[error("operation failed: {0}")]
    Operation(String),
    #[error("operation failed: {0}")]
    Io(#[from] io::Error),
    #[error("operation failed: {0}")]
    Core(#[from] unity_package_core::PackageError),
    #[error("operation failed: {0}")]
    Project(#[from] unity_package_core::ProjectError),
    #[error("operation failed: {0}")]
    Merge(#[from] unity_package_merge::MergeError),
    #[error("invalid package path: {0}")]
    Path(#[from] unity_package_core::PathError),
}

impl CommandError {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::InvalidArguments(_) | Self::Project(_) | Self::Path(_) => 2,
            Self::Merge(error) => error.exit_code(),
            _ => 4,
        }
    }
}
