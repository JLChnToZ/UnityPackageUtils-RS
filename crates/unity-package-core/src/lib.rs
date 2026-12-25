mod asset;
mod guid_remap;
mod package;
mod paths;
mod project;
mod relocation;

pub use asset::{AssetKind, Guid, PackageAsset, ProjectAsset};
pub use guid_remap::{
    AssetIdentity, GuidRewriteResult, generate_remapped_guid, rewrite_guid_references,
};
pub use package::{
    PackageError, list_package, list_package_file, read_package, read_package_file, write_package,
    write_package_with_icon, write_package_with_icon_progress,
};
pub use paths::{PathError, normalize_relative_path, safe_destination_path};
pub use project::{
    PROJECT_SCAN_PROGRESS_TOTAL, ProjectError, ProjectScanProgress, find_project_root,
    find_project_root_from, is_unity_project, read_guid, read_project, read_project_with_progress,
    read_project_with_scan_progress,
};
pub use relocation::{DirectoryIdentity, PathRelocator, is_package_cache_path};
