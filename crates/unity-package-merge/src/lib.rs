mod commit;
mod conflict;
mod inventory;
mod text;
mod yaml;

use std::borrow::Cow;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

use sha2::{Digest, Sha256};
use tempfile::TempDir;
use thiserror::Error;
use unity_package_core::{Guid, PathRelocator, ProjectScanProgress, is_package_cache_path};

pub use conflict::{ConflictResolver, MergeChoice, MergePolicy};
pub use text::{TextConflict, TextMergeResult};

use commit::{CommitPlan, ContentToStage};
use conflict::PolicyResolver;
use inventory::{Content, Inventory, InventoryAsset};

#[derive(Clone, Debug)]
pub struct MergeOptions {
    pub dry_run: bool,
    pub policy: MergePolicy,
    pub unity_yaml_merge: Option<std::path::PathBuf>,
}

#[derive(Clone, Debug, Default)]
pub struct MergeSummary {
    pub destination_operations: usize,
    pub messages: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MergeProgress {
    ReadingOldPackage,
    ReadingNewPackage,
    ReadingDestination,
    ScanningDestination(ProjectScanProgress),
    Planning { completed: usize, total: usize },
    Committing { completed: usize, total: usize },
    ConflictDetected,
}

#[derive(Debug, Error)]
pub enum MergeError {
    #[error("{0}")]
    InvalidArguments(String),
    #[error("{0}")]
    Conflict(String),
    #[error("operation failed: {0}")]
    Operation(String),
    #[error("operation failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("operation failed: {0}")]
    Package(#[from] unity_package_core::PackageError),
    #[error("operation failed: {0}")]
    Project(#[from] unity_package_core::ProjectError),
    #[error("invalid path: {0}")]
    Path(#[from] unity_package_core::PathError),
    #[error("text merge failed: {0}")]
    Text(#[from] text::TextError),
}

impl MergeError {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::InvalidArguments(_) | Self::Project(_) | Self::Path(_) => 2,
            Self::Conflict(_) => 3,
            _ => 4,
        }
    }
}

pub fn merge_with_policy(
    old_package: &Path,
    new_package: &Path,
    destination: &Path,
    options: MergeOptions,
) -> Result<MergeSummary, MergeError> {
    let mut resolver = PolicyResolver::new(options.policy);
    merge_with_resolver_and_progress(
        old_package,
        new_package,
        destination,
        options,
        &mut resolver,
        |_| {},
    )
}

pub fn merge_with_policy_progress(
    old_package: &Path,
    new_package: &Path,
    destination: &Path,
    options: MergeOptions,
    progress: impl FnMut(MergeProgress),
) -> Result<MergeSummary, MergeError> {
    let mut resolver = PolicyResolver::new(options.policy);
    merge_with_resolver_and_progress(
        old_package,
        new_package,
        destination,
        options,
        &mut resolver,
        progress,
    )
}

pub fn merge_with_resolver(
    old_package: &Path,
    new_package: &Path,
    destination: &Path,
    options: MergeOptions,
    resolver: &mut dyn ConflictResolver,
) -> Result<MergeSummary, MergeError> {
    merge_with_resolver_and_progress(
        old_package,
        new_package,
        destination,
        options,
        resolver,
        |_| {},
    )
}

pub fn merge_with_resolver_and_progress(
    old_package: &Path,
    new_package: &Path,
    destination: &Path,
    options: MergeOptions,
    resolver: &mut dyn ConflictResolver,
    mut progress: impl FnMut(MergeProgress),
) -> Result<MergeSummary, MergeError> {
    if !old_package.is_file() {
        return Err(MergeError::InvalidArguments(format!(
            "old Unity package was not found: {}",
            old_package.display()
        )));
    }
    if !new_package.is_file() {
        return Err(MergeError::InvalidArguments(format!(
            "new Unity package was not found: {}",
            new_package.display()
        )));
    }
    let destination = destination.canonicalize().map_err(|error| {
        MergeError::InvalidArguments(format!(
            "destination could not be opened ({}): {error}",
            destination.display()
        ))
    })?;
    if !unity_package_core::is_unity_project(&destination) {
        return Err(MergeError::InvalidArguments(format!(
            "destination is not a Unity project: {}",
            destination.display()
        )));
    }
    let yaml = options
        .unity_yaml_merge
        .as_deref()
        .map(yaml::UnityYamlMergeRunner::new)
        .transpose()?;
    let session = TempDir::with_prefix("unity-package-merge-")?;
    progress(MergeProgress::ReadingOldPackage);
    let old = Inventory::from_package(old_package)?;
    progress(MergeProgress::ReadingNewPackage);
    let new = Inventory::from_package(new_package)?;
    progress(MergeProgress::ReadingDestination);
    let local = Inventory::from_project_with_progress(&destination, |scan| {
        progress(MergeProgress::ScanningDestination(scan));
    })?;
    let mut plan = CommitPlan::new();
    let mut summary = MergeSummary::default();
    let guids = [&old, &new, &local]
        .into_iter()
        .flat_map(Inventory::guids)
        .copied()
        .collect::<HashSet<_>>();
    let relocator = PathRelocator::new(
        old.directories().chain(new.directories()),
        local.directories(),
    );
    let total = guids.len();
    progress(MergeProgress::Planning {
        completed: 0,
        total,
    });

    for (completed, guid) in guids.into_iter().enumerate() {
        plan_asset(
            guid,
            old.get(guid),
            new.get(guid),
            local.get(guid),
            &local,
            &relocator,
            yaml.as_ref(),
            resolver,
            session.path(),
            &mut plan,
            &mut summary,
            &mut progress,
        )?;
        progress(MergeProgress::Planning {
            completed: completed + 1,
            total,
        });
    }
    summary.destination_operations = plan.len();
    if !options.dry_run {
        let total = plan.len();
        progress(MergeProgress::Committing {
            completed: 0,
            total,
        });
        plan.commit_with_progress(&destination, session.path(), &mut |completed| {
            progress(MergeProgress::Committing { completed, total });
        })?;
    }
    Ok(summary)
}

#[allow(clippy::too_many_arguments)]
fn plan_asset<'a>(
    guid: Guid,
    old: Option<&'a InventoryAsset>,
    new: Option<&'a InventoryAsset>,
    local: Option<&'a InventoryAsset>,
    local_inventory: &'a Inventory,
    relocator: &PathRelocator,
    yaml: Option<&yaml::UnityYamlMergeRunner>,
    resolver: &mut dyn ConflictResolver,
    session: &Path,
    plan: &mut CommitPlan<'a>,
    summary: &mut MergeSummary,
    progress: &mut dyn FnMut(MergeProgress),
) -> Result<(), MergeError> {
    let relocated_new_path = new
        .map(|asset| {
            relocator
                .relocate(
                    &asset.path,
                    if asset.is_directory() {
                        unity_package_core::AssetKind::Directory
                    } else {
                        unity_package_core::AssetKind::File
                    },
                )
                .map_err(MergeError::from)
        })
        .transpose()?;
    if old.is_none() && new.is_none() {
        return Ok(());
    }
    if old.is_some_and(|asset| is_package_cache_path(&asset.path))
        || new.is_some_and(|asset| is_package_cache_path(&asset.path))
        || local.is_some_and(|asset| is_package_cache_path(&asset.path))
        || relocated_new_path
            .as_deref()
            .is_some_and(is_package_cache_path)
    {
        return Err(MergeError::InvalidArguments(
            "Library/PackageCache is managed by Unity and cannot be modified by merge".to_owned(),
        ));
    }
    let identity = format!(
        "{guid} ({})",
        new.or(old)
            .or(local)
            .map(|asset| asset.path.as_str())
            .unwrap_or("unknown")
    );
    if let Some(local) = local
        && local.is_directory()
    {
        if new.is_none() {
            summary
                .messages
                .push(format!("preserved destination folder {}", local.path));
            return Ok(());
        }
        let new_asset = new.expect("checked above");
        let new_path = relocated_new_path
            .as_deref()
            .expect("new assets have a relocated path");
        if !local.path.eq_ignore_ascii_case(new_path)
            && (old.is_none()
                || !old
                    .expect("checked above")
                    .path
                    .eq_ignore_ascii_case(&new_asset.path))
        {
            return Err(MergeError::Conflict(format!(
                "{identity}: upstream folder moves require manual resolution to protect local files"
            )));
        }
    }

    let Some(new_asset) = new else {
        let Some(local_asset) = local else {
            return Ok(());
        };
        if old.is_some_and(|old| old == local_asset) {
            plan.delete_pair(&local_asset.path, local_inventory)?;
            summary
                .messages
                .push(format!("deleted {}", local_asset.path));
            return Ok(());
        }
        return match resolve(
            resolver,
            &format!("{identity}: upstream deleted the asset, but it was changed or added locally"),
        )? {
            MergeChoice::Local => Ok(()),
            MergeChoice::Upstream => {
                plan.delete_pair(&local_asset.path, local_inventory)?;
                Ok(())
            }
            MergeChoice::Edit | MergeChoice::Abort | MergeChoice::None => {
                Err(MergeError::Conflict(format!(
                    "{identity}: locally modified upstream deletion is unresolved"
                )))
            }
        };
    };

    if local.is_none() && old.is_some() && old != Some(new_asset) {
        match resolve(
            resolver,
            &format!("{identity}: the asset was deleted locally but changed upstream"),
        )? {
            MergeChoice::Local => return Ok(()),
            MergeChoice::Upstream => {}
            MergeChoice::Edit | MergeChoice::Abort | MergeChoice::None => {
                return Err(MergeError::Conflict(format!(
                    "{identity}: local deletion versus upstream modification is unresolved"
                )));
            }
        }
    }
    if old.is_none()
        && let Some(local_asset) = local
        && local_asset != new_asset
    {
        let (path, content, meta) = match resolve(
            resolver,
            &format!("{identity}: destination and new upstream package added the same GUID"),
        )? {
            MergeChoice::Local => (
                &local_asset.path,
                content_to_stage(&local_asset.content),
                Cow::Borrowed(local_asset.meta.as_slice()),
            ),
            MergeChoice::Upstream => (
                &new_asset.path,
                content_to_stage(&new_asset.content),
                Cow::Borrowed(new_asset.meta.as_slice()),
            ),
            MergeChoice::Edit | MergeChoice::Abort | MergeChoice::None => {
                return Err(MergeError::Conflict(format!(
                    "{identity}: conflicting additions are unresolved"
                )));
            }
        };
        plan.stage_pair(path, content, meta, local_inventory)?;
        return Ok(());
    }

    let target_path = merge_path(
        old.map(|asset| asset.path.as_str()),
        relocated_new_path
            .as_deref()
            .expect("new assets have a relocated path"),
        local.map(|asset| asset.path.as_str()),
        &identity,
        resolver,
    )?;
    if let Some(path_owner) = local_inventory.get_path(&target_path)
        && path_owner.guid != guid
    {
        match resolve(
            resolver,
            &format!(
                "{identity}: target path '{target_path}' belongs to another destination GUID {}",
                path_owner.guid
            ),
        )? {
            MergeChoice::Local => return Ok(()),
            MergeChoice::Upstream => {}
            MergeChoice::Edit | MergeChoice::Abort | MergeChoice::None => {
                return Err(MergeError::Conflict(format!(
                    "{identity}: path collision at '{target_path}' is unresolved"
                )));
            }
        }
    }

    let merged_content = if new_asset.is_directory() {
        None
    } else {
        merge_content(
            old.and_then(|asset| asset.content.as_bytes()),
            local.and_then(|asset| asset.content.as_bytes()),
            new_asset.content.as_bytes().expect("file content"),
            &format!("{identity} content"),
            is_unity_yaml_path(
                relocated_new_path
                    .as_deref()
                    .expect("new assets have a relocated path"),
            ),
            yaml,
            resolver,
            session,
            progress,
        )?
    };
    let merged_meta = merge_content(
        old.map(|asset| asset.meta.as_slice()),
        local.map(|asset| asset.meta.as_slice()),
        &new_asset.meta,
        &format!("{identity} metadata"),
        true,
        yaml,
        resolver,
        session,
        progress,
    )?
    .expect("metadata always has an upstream side");
    if let Some(local_asset) = local
        && !local_asset.path.eq_ignore_ascii_case(&target_path)
    {
        plan.delete_pair(&local_asset.path, local_inventory)?;
    }
    let content = if new_asset.is_directory() {
        ContentToStage::Directory
    } else {
        ContentToStage::File(merged_content.expect("file merge always has an upstream side"))
    };
    plan.stage_pair(&target_path, content, merged_meta, local_inventory)?;
    summary.messages.push(format!("{target_path} ({guid})"));
    Ok(())
}

fn merge_path(
    base: Option<&str>,
    upstream: &str,
    local: Option<&str>,
    identity: &str,
    resolver: &mut dyn ConflictResolver,
) -> Result<String, MergeError> {
    if local.is_none()
        || local
            .zip(base)
            .is_some_and(|(local, base)| local.eq_ignore_ascii_case(base))
    {
        return Ok(upstream.to_owned());
    }
    let local = local.expect("checked above");
    if base.is_some_and(|base| base.eq_ignore_ascii_case(upstream))
        || local.eq_ignore_ascii_case(upstream)
    {
        return Ok(local.to_owned());
    }
    match resolve(
        resolver,
        &format!(
            "{identity}: both destination and upstream changed the path ({local} vs {upstream})"
        ),
    )? {
        MergeChoice::Local => Ok(local.to_owned()),
        MergeChoice::Upstream => Ok(upstream.to_owned()),
        MergeChoice::Edit | MergeChoice::Abort | MergeChoice::None => Err(MergeError::Conflict(
            format!("{identity}: conflicting paths are unresolved"),
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn merge_content<'a>(
    base: Option<&'a [u8]>,
    local: Option<&'a [u8]>,
    upstream: &'a [u8],
    description: &str,
    unity_yaml: bool,
    yaml: Option<&yaml::UnityYamlMergeRunner>,
    resolver: &mut dyn ConflictResolver,
    session: &Path,
    progress: &mut dyn FnMut(MergeProgress),
) -> Result<Option<Cow<'a, [u8]>>, MergeError> {
    let Some(local) = local else {
        return Ok(Some(Cow::Borrowed(upstream)));
    };
    if local == upstream {
        return Ok(Some(Cow::Borrowed(local)));
    }
    if base == Some(local) {
        return Ok(Some(Cow::Borrowed(upstream)));
    }
    if base == Some(upstream) {
        return Ok(Some(Cow::Borrowed(local)));
    }
    if let (Some(base), Some(yaml)) = (base, yaml)
        && (unity_yaml
            || inventory::is_unity_yaml(base)
            || inventory::is_unity_yaml(local)
            || inventory::is_unity_yaml(upstream))
        && let Some(merged) = yaml.try_merge(base, local, upstream, session)?
    {
        return Ok(Some(Cow::Owned(merged)));
    }
    if let Some(base) = base
        && inventory::is_likely_text(base)
        && inventory::is_likely_text(local)
        && inventory::is_likely_text(upstream)
    {
        let result = text::merge_text(base, local, upstream)?;
        if result.is_clean() {
            return Ok(Some(Cow::Owned(result.output)));
        }
        let digest = Sha256::digest(description.as_bytes());
        let conflict_path = session.join(format!(
            "conflict-{}.txt",
            digest
                .iter()
                .take(8)
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        ));
        fs::write(&conflict_path, &result.output)?;
        loop {
            progress(MergeProgress::ConflictDetected);
            report_text_conflicts(description, &result);
            match resolve_editable(
                resolver,
                &format!("{description}: both destination and upstream changed the same text"),
                &conflict_path,
            )? {
                MergeChoice::Edit => {
                    let edited = fs::read(&conflict_path)?;
                    if !contains_conflict_markers(&edited) {
                        return Ok(Some(Cow::Owned(edited)));
                    }
                }
                MergeChoice::Local => return Ok(Some(Cow::Borrowed(local))),
                MergeChoice::Upstream => return Ok(Some(Cow::Borrowed(upstream))),
                MergeChoice::Abort | MergeChoice::None => {
                    return Err(MergeError::Conflict(format!(
                        "{description}: text changes are unresolved"
                    )));
                }
            }
        }
    }
    match resolve(
        resolver,
        &format!("{description}: both destination and upstream changed the same content"),
    )? {
        MergeChoice::Local => Ok(Some(Cow::Borrowed(local))),
        MergeChoice::Upstream => Ok(Some(Cow::Borrowed(upstream))),
        MergeChoice::Edit | MergeChoice::Abort | MergeChoice::None => Err(MergeError::Conflict(
            format!("{description}: overlapping or binary content changes are unresolved"),
        )),
    }
}

fn content_to_stage(content: &Content) -> ContentToStage<'_> {
    match content {
        Content::File(contents) => ContentToStage::File(Cow::Borrowed(contents)),
        Content::Directory => ContentToStage::Directory,
    }
}

fn resolve(
    resolver: &mut dyn ConflictResolver,
    description: &str,
) -> Result<MergeChoice, MergeError> {
    resolve_editable(resolver, description, Path::new(""))
}

fn is_unity_yaml_path(path: &str) -> bool {
    [".unity", ".prefab", ".asset", ".meta"]
        .iter()
        .any(|extension| path.to_ascii_lowercase().ends_with(extension))
}

fn resolve_editable(
    resolver: &mut dyn ConflictResolver,
    description: &str,
    path: &Path,
) -> Result<MergeChoice, MergeError> {
    let choice = resolver.resolve(description, (!path.as_os_str().is_empty()).then_some(path));
    if choice == MergeChoice::Abort {
        return Err(MergeError::Conflict("merge aborted by the user".to_owned()));
    }
    Ok(choice)
}

fn report_text_conflicts(description: &str, result: &TextMergeResult) {
    eprintln!(
        "Text conflicts in {description} ({} hunk(s)):",
        result.conflicts.len()
    );
    for (index, conflict) in result.conflicts.iter().take(20).enumerate() {
        eprintln!(
            "  Hunk {}: old line {}, local line {}, upstream line {}",
            index + 1,
            conflict.base_line,
            conflict.local_line,
            conflict.upstream_line
        );
    }
}

pub(crate) fn contains_conflict_markers(contents: &[u8]) -> bool {
    contents.split(|byte| *byte == b'\n').any(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let offset = line
            .iter()
            .position(|byte| !byte.is_ascii_whitespace())
            .unwrap_or(line.len());
        let line = &line[offset..];
        line.starts_with(b"<<<<<<<") || line.starts_with(b"=======") || line.starts_with(b">>>>>>>")
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    use tempfile::TempDir;
    use unity_package_core::{AssetKind, PackageAsset, write_package};

    use super::*;

    const THING: &str = "11111111111111111111111111111111";
    const KEEP: &str = "22222222222222222222222222222222";

    #[test]
    fn applies_upstream_only_change() {
        let fixture = Fixture::new();
        let old = asset_map(&[("Assets/Thing.txt", THING, "one\ntwo\nthree\n")]);
        let new = asset_map(&[("Assets/Thing.txt", THING, "one\nUPSTREAM\nthree\n")]);
        let old_package = fixture.package("old", &old);
        let new_package = fixture.package("new", &new);
        let destination = fixture.project("destination", &old);

        merge(
            &old_package,
            &new_package,
            &destination,
            false,
            MergePolicy::Ask,
        )
        .unwrap();

        assert_eq!(
            fs::read_to_string(destination.join("Assets/Thing.txt")).unwrap(),
            "one\nUPSTREAM\nthree\n"
        );
    }

    #[test]
    fn preserves_local_only_change() {
        let fixture = Fixture::new();
        let old = asset_map(&[("Assets/Thing.txt", THING, "one\ntwo\nthree\n")]);
        let old_package = fixture.package("old", &old);
        let new_package = fixture.package("new", &old);
        let destination = fixture.project("destination", &old);
        fs::write(destination.join("Assets/Thing.txt"), "one\nlocal\nthree\n").unwrap();

        merge(
            &old_package,
            &new_package,
            &destination,
            false,
            MergePolicy::Ask,
        )
        .unwrap();

        assert_eq!(
            fs::read_to_string(destination.join("Assets/Thing.txt")).unwrap(),
            "one\nlocal\nthree\n"
        );
    }

    #[test]
    fn merges_disjoint_changes() {
        let fixture = Fixture::new();
        let old = asset_map(&[("Assets/Thing.txt", THING, "one\ntwo\nthree\n")]);
        let new = asset_map(&[("Assets/Thing.txt", THING, "one\ntwo\nUPSTREAM\n")]);
        let old_package = fixture.package("old", &old);
        let new_package = fixture.package("new", &new);
        let destination = fixture.project("destination", &old);
        fs::write(destination.join("Assets/Thing.txt"), "LOCAL\ntwo\nthree\n").unwrap();

        merge(
            &old_package,
            &new_package,
            &destination,
            false,
            MergePolicy::Ask,
        )
        .unwrap();

        assert_eq!(
            fs::read_to_string(destination.join("Assets/Thing.txt")).unwrap(),
            "LOCAL\ntwo\nUPSTREAM\n"
        );
    }

    #[test]
    fn unresolved_conflict_does_not_modify_destination() {
        let fixture = Fixture::new();
        let old = asset_map(&[("Assets/Thing.txt", THING, "one\ntwo\nthree\n")]);
        let new = asset_map(&[("Assets/Thing.txt", THING, "one\nupstream\nthree\n")]);
        let old_package = fixture.package("old", &old);
        let new_package = fixture.package("new", &new);
        let destination = fixture.project("destination", &old);
        fs::write(destination.join("Assets/Thing.txt"), "one\nlocal\nthree\n").unwrap();

        assert!(matches!(
            merge(
                &old_package,
                &new_package,
                &destination,
                false,
                MergePolicy::Ask
            ),
            Err(MergeError::Conflict(_))
        ));
        assert_eq!(
            fs::read_to_string(destination.join("Assets/Thing.txt")).unwrap(),
            "one\nlocal\nthree\n"
        );
    }

    #[test]
    fn dry_run_leaves_destination_unchanged() {
        let fixture = Fixture::new();
        let old = asset_map(&[("Assets/Thing.txt", THING, "old\n")]);
        let new = asset_map(&[("Assets/Thing.txt", THING, "new\n")]);
        let old_package = fixture.package("old", &old);
        let new_package = fixture.package("new", &new);
        let destination = fixture.project("destination", &old);

        let summary = merge(
            &old_package,
            &new_package,
            &destination,
            true,
            MergePolicy::Ask,
        )
        .unwrap();

        assert_eq!(summary.destination_operations, 1);
        assert_eq!(
            fs::read_to_string(destination.join("Assets/Thing.txt")).unwrap(),
            "old\n"
        );
    }

    #[test]
    fn renames_and_deletes_assets_by_guid() {
        let fixture = Fixture::new();
        let old = asset_map(&[
            ("Assets/Before.txt", THING, "contents\n"),
            ("Assets/Keep.txt", KEEP, "keep\n"),
        ]);
        let new = asset_map(&[
            ("Assets/After.txt", THING, "contents\n"),
            ("Assets/Keep.txt", KEEP, "keep\n"),
        ]);
        let old_package = fixture.package("old", &old);
        let new_package = fixture.package("new", &new);
        let destination = fixture.project("destination", &old);

        merge(
            &old_package,
            &new_package,
            &destination,
            false,
            MergePolicy::Ask,
        )
        .unwrap();

        assert!(!destination.join("Assets/Before.txt").exists());
        assert_eq!(
            fs::read_to_string(destination.join("Assets/After.txt")).unwrap(),
            "contents\n"
        );
    }

    #[test]
    fn preserves_contents_when_upstream_removes_a_folder() {
        let fixture = Fixture::new();
        let folder_meta = format!("fileFormatVersion: 2\nguid: {THING}\nfolderAsset: yes\n");
        let old = fixture.package_assets(
            "old-folder",
            vec![
                PackageAsset {
                    guid: THING.parse().unwrap(),
                    path: "Assets/Example".to_owned(),
                    meta: folder_meta.as_bytes().to_vec(),
                    content: Some(Vec::new()),
                    kind: AssetKind::Directory,
                },
                PackageAsset {
                    guid: KEEP.parse().unwrap(),
                    path: "Assets/Example/Thing.txt".to_owned(),
                    meta: format!("fileFormatVersion: 2\nguid: {KEEP}\n").into_bytes(),
                    content: Some(b"old\n".to_vec()),
                    kind: AssetKind::File,
                },
            ],
        );
        let new = fixture.package_assets(
            "new-folder",
            vec![PackageAsset {
                guid: "33333333333333333333333333333333".parse().unwrap(),
                path: "Assets/Other.txt".to_owned(),
                meta: b"fileFormatVersion: 2\nguid: 33333333333333333333333333333333\n".to_vec(),
                content: Some(b"other\n".to_vec()),
                kind: AssetKind::File,
            }],
        );
        let destination = fixture.project(
            "folder-destination",
            &asset_map(&[("Assets/Example/Thing.txt", KEEP, "old\n")]),
        );
        fs::create_dir_all(destination.join("Assets/Example")).unwrap();
        fs::write(destination.join("Assets/Example.meta"), folder_meta).unwrap();
        fs::write(destination.join("Assets/Example/local.txt"), "local\n").unwrap();

        merge(&old, &new, &destination, false, MergePolicy::Ask).unwrap();

        assert!(!destination.join("Assets/Example/Thing.txt").exists());
        assert_eq!(
            fs::read_to_string(destination.join("Assets/Example/local.txt")).unwrap(),
            "local\n"
        );
    }

    #[test]
    fn routes_new_children_to_a_locally_moved_folder() {
        let fixture = Fixture::new();
        let folder_meta = format!("fileFormatVersion: 2\nguid: {THING}\nfolderAsset: yes\n");
        let old = fixture.package_assets(
            "old-moved-folder",
            vec![
                PackageAsset {
                    guid: THING.parse().unwrap(),
                    path: "Assets/Original".to_owned(),
                    meta: folder_meta.as_bytes().to_vec(),
                    content: Some(Vec::new()),
                    kind: AssetKind::Directory,
                },
                PackageAsset {
                    guid: KEEP.parse().unwrap(),
                    path: "Assets/Original/Existing.txt".to_owned(),
                    meta: format!("fileFormatVersion: 2\nguid: {KEEP}\n").into_bytes(),
                    content: Some(b"old\n".to_vec()),
                    kind: AssetKind::File,
                },
            ],
        );
        let new = fixture.package_assets(
            "new-moved-folder",
            vec![
                PackageAsset {
                    guid: THING.parse().unwrap(),
                    path: "Assets/Original".to_owned(),
                    meta: folder_meta.as_bytes().to_vec(),
                    content: Some(Vec::new()),
                    kind: AssetKind::Directory,
                },
                PackageAsset {
                    guid: KEEP.parse().unwrap(),
                    path: "Assets/Original/Existing.txt".to_owned(),
                    meta: format!("fileFormatVersion: 2\nguid: {KEEP}\n").into_bytes(),
                    content: Some(b"updated\n".to_vec()),
                    kind: AssetKind::File,
                },
                PackageAsset {
                    guid: "33333333333333333333333333333333".parse().unwrap(),
                    path: "Assets/Original/New.txt".to_owned(),
                    meta: b"fileFormatVersion: 2\nguid: 33333333333333333333333333333333\n"
                        .to_vec(),
                    content: Some(b"new\n".to_vec()),
                    kind: AssetKind::File,
                },
            ],
        );
        let destination = fixture.project(
            "moved-folder-destination",
            &asset_map(&[("Assets/Moved/Existing.txt", KEEP, "old\n")]),
        );
        fs::create_dir_all(destination.join("Assets/Moved")).unwrap();
        fs::write(
            destination.join("Assets/Moved.meta"),
            folder_meta.as_bytes(),
        )
        .unwrap();

        merge(&old, &new, &destination, false, MergePolicy::Ask).unwrap();

        assert_eq!(
            fs::read_to_string(destination.join("Assets/Moved/Existing.txt")).unwrap(),
            "updated\n"
        );
        assert_eq!(
            fs::read_to_string(destination.join("Assets/Moved/New.txt")).unwrap(),
            "new\n"
        );
        assert!(!destination.join("Assets/Original").exists());
    }

    #[test]
    fn directory_name_wins_when_a_moved_guid_also_exists() {
        let fixture = Fixture::new();
        let package_folder = format!("fileFormatVersion: 2\nguid: {THING}\nfolderAsset: yes\n");
        let other_folder =
            "fileFormatVersion: 2\nguid: 44444444444444444444444444444444\nfolderAsset: yes\n";
        let old = fixture.package_assets(
            "old-name-priority",
            vec![PackageAsset {
                guid: THING.parse().unwrap(),
                path: "Assets/Example".to_owned(),
                meta: package_folder.as_bytes().to_vec(),
                content: Some(Vec::new()),
                kind: AssetKind::Directory,
            }],
        );
        let new = fixture.package_assets(
            "new-name-priority",
            vec![
                PackageAsset {
                    guid: THING.parse().unwrap(),
                    path: "Assets/Example".to_owned(),
                    meta: package_folder.as_bytes().to_vec(),
                    content: Some(Vec::new()),
                    kind: AssetKind::Directory,
                },
                PackageAsset {
                    guid: KEEP.parse().unwrap(),
                    path: "Assets/Example/New.txt".to_owned(),
                    meta: format!("fileFormatVersion: 2\nguid: {KEEP}\n").into_bytes(),
                    content: Some(b"new\n".to_vec()),
                    kind: AssetKind::File,
                },
            ],
        );
        let destination = fixture.project("name-priority-destination", &asset_map(&[]));
        for (path, metadata) in [
            ("Assets/Example", other_folder.as_bytes()),
            ("Assets/Moved", package_folder.as_bytes()),
        ] {
            fs::create_dir_all(destination.join(path)).unwrap();
            fs::write(
                format!("{}.meta", destination.join(path).display()),
                metadata,
            )
            .unwrap();
        }

        merge(&old, &new, &destination, false, MergePolicy::Ask).unwrap();

        assert_eq!(
            fs::read_to_string(destination.join("Assets/Example/New.txt")).unwrap(),
            "new\n"
        );
        assert!(!destination.join("Assets/Moved/New.txt").exists());
    }

    #[test]
    fn rejects_merge_operations_in_package_cache() {
        let fixture = Fixture::new();
        let old = asset_map(&[("Library/PackageCache/example/File.txt", THING, "old\n")]);
        let new = asset_map(&[("Library/PackageCache/example/File.txt", THING, "new\n")]);
        let old = fixture.package("old-cache", &old);
        let new = fixture.package("new-cache", &new);
        let destination = fixture.project(
            "cache-destination",
            &asset_map(&[("Library/PackageCache/example/File.txt", THING, "old\n")]),
        );

        assert!(matches!(
            merge(&old, &new, &destination, false, MergePolicy::KeepUpstream),
            Err(MergeError::InvalidArguments(_))
        ));
        assert_eq!(
            fs::read_to_string(destination.join("Library/PackageCache/example/File.txt")).unwrap(),
            "old\n"
        );
    }

    #[test]
    fn ignores_unrelated_local_package_cache_assets() {
        let fixture = Fixture::new();
        let old = asset_map(&[("Assets/Thing.txt", THING, "old\n")]);
        let new = asset_map(&[("Assets/Thing.txt", THING, "new\n")]);
        let old_package = fixture.package("old-with-unrelated-cache", &old);
        let new_package = fixture.package("new-with-unrelated-cache", &new);
        let destination = fixture.project("unrelated-cache-destination", &old);
        let cache_path = destination.join("Library/PackageCache/example/Managed.txt");
        fs::create_dir_all(cache_path.parent().unwrap()).unwrap();
        fs::write(&cache_path, "managed\n").unwrap();
        fs::write(
            format!("{}.meta", cache_path.display()),
            format!("fileFormatVersion: 2\nguid: {KEEP}\n"),
        )
        .unwrap();

        merge(
            &old_package,
            &new_package,
            &destination,
            false,
            MergePolicy::KeepUpstream,
        )
        .unwrap();

        assert_eq!(
            fs::read_to_string(destination.join("Assets/Thing.txt")).unwrap(),
            "new\n"
        );
        assert_eq!(fs::read_to_string(cache_path).unwrap(), "managed\n");
    }

    #[test]
    fn applies_unchanged_upstream_deletion() {
        let fixture = Fixture::new();
        let old = asset_map(&[
            ("Assets/Thing.txt", THING, "contents\n"),
            ("Assets/Keep.txt", KEEP, "keep\n"),
        ]);
        let new = asset_map(&[("Assets/Keep.txt", KEEP, "keep\n")]);
        let old_package = fixture.package("old", &old);
        let new_package = fixture.package("new", &new);
        let destination = fixture.project("destination", &old);

        merge(
            &old_package,
            &new_package,
            &destination,
            false,
            MergePolicy::Ask,
        )
        .unwrap();

        assert!(!destination.join("Assets/Thing.txt").exists());
        assert!(!destination.join("Assets/Thing.txt.meta").exists());
    }

    #[test]
    fn modified_deletion_requires_explicit_policy() {
        let fixture = Fixture::new();
        let old = asset_map(&[("Assets/Thing.txt", THING, "old\n")]);
        let new = asset_map(&[]);
        let old_package = fixture.package("old", &old);
        let new_package = fixture.package("new", &asset_map(&[("Assets/Other.txt", KEEP, "x\n")]));
        let destination = fixture.project("destination", &old);
        fs::write(destination.join("Assets/Thing.txt"), "local\n").unwrap();
        let _ = new;

        assert!(
            merge(
                &old_package,
                &new_package,
                &destination,
                false,
                MergePolicy::Ask
            )
            .is_err()
        );
        merge(
            &old_package,
            &new_package,
            &destination,
            false,
            MergePolicy::KeepUpstream,
        )
        .unwrap();
        assert!(!destination.join("Assets/Thing.txt").exists());
    }

    #[test]
    fn reports_loading_planning_and_commit_progress() {
        let fixture = Fixture::new();
        let old = asset_map(&[("Assets/Thing.txt", THING, "old\n")]);
        let new = asset_map(&[("Assets/Thing.txt", THING, "new\n")]);
        let old_package = fixture.package("progress-old", &old);
        let new_package = fixture.package("progress-new", &new);
        let destination = fixture.project("progress-destination", &old);
        let mut events = Vec::new();

        merge_with_policy_progress(
            &old_package,
            &new_package,
            &destination,
            MergeOptions {
                dry_run: false,
                policy: MergePolicy::KeepUpstream,
                unity_yaml_merge: None,
            },
            |event| events.push(event),
        )
        .unwrap();

        assert_eq!(events[0], MergeProgress::ReadingOldPackage);
        assert_eq!(events[1], MergeProgress::ReadingNewPackage);
        assert_eq!(events[2], MergeProgress::ReadingDestination);
        assert!(events.contains(&MergeProgress::Planning {
            completed: 0,
            total: 1,
        }));
        assert!(events.contains(&MergeProgress::Planning {
            completed: 1,
            total: 1,
        }));
        assert!(events.iter().any(
            |event| matches!(event, MergeProgress::Committing { completed, total } if completed == total && *total > 0)
        ));
    }

    fn merge(
        old: &Path,
        new: &Path,
        destination: &Path,
        dry_run: bool,
        policy: MergePolicy,
    ) -> Result<MergeSummary, MergeError> {
        merge_with_policy(
            old,
            new,
            destination,
            MergeOptions {
                dry_run,
                policy,
                unity_yaml_merge: None,
            },
        )
    }

    fn asset_map(entries: &[(&str, &str, &str)]) -> BTreeMap<String, (Guid, Vec<u8>)> {
        entries
            .iter()
            .map(|(path, guid, contents)| {
                (
                    (*path).to_owned(),
                    (guid.parse().unwrap(), contents.as_bytes().to_vec()),
                )
            })
            .collect()
    }

    struct Fixture {
        root: TempDir,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                root: TempDir::new().unwrap(),
            }
        }

        fn package(
            &self,
            name: &str,
            entries: &BTreeMap<String, (Guid, Vec<u8>)>,
        ) -> std::path::PathBuf {
            let assets = entries
                .iter()
                .map(|(path, (guid, contents))| PackageAsset {
                    guid: *guid,
                    path: path.clone(),
                    meta: format!("fileFormatVersion: 2\nguid: {guid}\n").into_bytes(),
                    content: Some(contents.clone()),
                    kind: AssetKind::File,
                })
                .collect::<Vec<_>>();
            let path = self.root.path().join(format!("{name}.unitypackage"));
            let mut bytes = Vec::new();
            write_package(&mut bytes, &assets, 5).unwrap();
            fs::write(&path, bytes).unwrap();
            path
        }

        fn package_assets(&self, name: &str, assets: Vec<PackageAsset>) -> std::path::PathBuf {
            let path = self.root.path().join(format!("{name}.unitypackage"));
            let mut bytes = Vec::new();
            write_package(&mut bytes, &assets, 5).unwrap();
            fs::write(&path, bytes).unwrap();
            path
        }

        fn project(
            &self,
            name: &str,
            entries: &BTreeMap<String, (Guid, Vec<u8>)>,
        ) -> std::path::PathBuf {
            let root = self.root.path().join(name);
            fs::create_dir_all(root.join("Assets")).unwrap();
            fs::create_dir_all(root.join("Packages")).unwrap();
            fs::create_dir_all(root.join("ProjectSettings")).unwrap();
            fs::write(
                root.join("ProjectSettings/ProjectVersion.txt"),
                "m_EditorVersion: 2022.3.0f1\n",
            )
            .unwrap();
            for (path, (guid, contents)) in entries {
                let path = root.join(path);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, contents).unwrap();
                fs::write(
                    format!("{}.meta", path.display()),
                    format!("fileFormatVersion: 2\nguid: {guid}\n"),
                )
                .unwrap();
            }
            root
        }
    }
}
