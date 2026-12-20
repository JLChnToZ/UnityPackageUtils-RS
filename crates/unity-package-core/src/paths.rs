use std::borrow::Cow;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use thiserror::Error;

#[derive(Debug, Error, PartialEq)]
pub enum PathError {
    #[error("package path is empty")]
    Empty,
    #[error("package path escapes its destination: {0}")]
    Escapes(String),
    #[error("package path contains an invalid component: {0}")]
    Invalid(String),
    #[error("package path crosses a symbolic link: {0}")]
    SymbolicLink(String),
}

pub fn normalize_relative_path(path: &str) -> Result<String, PathError> {
    let path = if path.contains('\\') {
        Cow::Owned(path.replace('\\', "/"))
    } else {
        Cow::Borrowed(path)
    };
    if path.is_empty()
        || path.starts_with('/')
        || Path::new(path.as_ref()).is_absolute()
        || looks_like_windows_absolute_path(&path)
    {
        return Err(PathError::Escapes(path.to_string()));
    }

    let mut normalized = String::with_capacity(path.len());
    for part in path.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(PathError::Escapes(path.to_string()));
        }
        if part.chars().any(|character| {
            character.is_control() || matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*')
        }) {
            return Err(PathError::Invalid(path.to_string()));
        }
        if !normalized.is_empty() {
            normalized.push('/');
        }
        normalized.push_str(part);
    }
    if normalized.is_empty() {
        return Err(PathError::Empty);
    }
    Ok(normalized)
}

fn looks_like_windows_absolute_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/'
}

pub fn safe_destination_path(root: &Path, relative: &str) -> Result<PathBuf, PathError> {
    let normalized = normalize_relative_path(relative)?;
    let mut path = root.to_path_buf();
    for part in normalized.split('/') {
        path.push(part);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(PathError::SymbolicLink(normalized));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(PathError::Invalid(format!("{}: {error}", path.display())));
            }
        }
    }
    Ok(path)
}

pub(crate) fn relative_file_name(path: &Path) -> Option<&OsStr> {
    path.file_name()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_safe_paths() {
        assert_eq!(
            normalize_relative_path(r"Assets\Example\.\file.txt").unwrap(),
            "Assets/Example/file.txt"
        );
    }

    #[test]
    fn rejects_escapes_and_windows_absolute_paths() {
        assert!(normalize_relative_path("../outside").is_err());
        assert!(normalize_relative_path("/outside").is_err());
        assert!(normalize_relative_path("C:/outside").is_err());
    }
}
