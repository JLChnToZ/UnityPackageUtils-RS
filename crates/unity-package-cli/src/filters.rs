use globset::{Glob, GlobSet, GlobSetBuilder};

use crate::commands::CommandError;

#[derive(Clone, Debug, Default)]
pub struct PathFilters(GlobSet);

impl PathFilters {
    pub fn new(patterns: &[String]) -> Result<Self, CommandError> {
        let mut builder = GlobSetBuilder::new();
        for pattern in patterns {
            builder.add(
                Glob::new(pattern)
                    .map_err(|error| CommandError::InvalidArguments(error.to_string()))?,
            );
        }
        Ok(Self(builder.build().map_err(|error| {
            CommandError::InvalidArguments(error.to_string())
        })?))
    }

    pub fn includes(&self, path: &str) -> bool {
        self.0.is_empty() || self.0.is_match(path)
    }
}
