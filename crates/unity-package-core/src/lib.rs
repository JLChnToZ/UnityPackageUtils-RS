mod asset;
mod package;
mod paths;
mod project;

pub use asset::{AssetKind, Guid, PackageAsset, ProjectAsset};
pub use package::{
    PackageError, read_package, read_package_file, write_package, write_package_with_icon,
    write_package_with_icon_progress,
};
pub use paths::{PathError, normalize_relative_path, safe_destination_path};
pub use project::{
    PROJECT_SCAN_PROGRESS_TOTAL, ProjectError, ProjectScanProgress, find_project_root,
    is_unity_project, read_guid, read_project, read_project_with_progress,
    read_project_with_scan_progress,
};
