use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use tar::{Archive, Builder, Header};
use thiserror::Error;

use crate::asset::{AssetKind, Guid, PackageAsset};
use crate::paths::{PathError, normalize_relative_path};

#[derive(Debug, Error)]
pub enum PackageError {
    #[error("failed to access Unity package: {0}")]
    Io(#[from] std::io::Error),
    #[error("package path is invalid: {0}")]
    Path(#[from] PathError),
    #[error("Unity package contains an incomplete asset entry: {0}")]
    Incomplete(Guid),
    #[error("Unity package contains an asset whose data is invalid")]
    InvalidAsset,
}

#[derive(Default)]
struct PartialAsset {
    content: Option<Vec<u8>>,
    meta: Option<Vec<u8>>,
    path: Option<String>,
}

pub fn read_package<R: Read>(
    reader: R,
    reject_incomplete: bool,
) -> Result<Vec<PackageAsset>, PackageError> {
    let mut archive = Archive::new(GzDecoder::new(reader));
    let mut partials: HashMap<Guid, PartialAsset> = HashMap::new();
    let mut order = Vec::new();

    for entry in archive.entries()? {
        let mut entry = entry?;
        let entry_path = entry.path()?;
        let mut components = entry_path
            .components()
            .filter(|component| !matches!(component, std::path::Component::CurDir));
        let Some(guid_component) = components.next() else {
            continue;
        };
        let Some(member_component) = components.next() else {
            continue;
        };
        if components.next().is_some() {
            continue;
        }
        let Some(guid_text) = guid_component.as_os_str().to_str() else {
            continue;
        };
        let Some(member) = member_component.as_os_str().to_str() else {
            continue;
        };
        let member = match member {
            "asset" => 0,
            "asset.meta" => 1,
            "pathname" => 2,
            _ => continue,
        };
        let Ok(guid) = guid_text.parse::<Guid>() else {
            continue;
        };
        let mut contents = Vec::new();
        if !entry.header().entry_type().is_dir() {
            if let Ok(size) = usize::try_from(entry.size()) {
                contents.reserve(size);
            }
            entry.read_to_end(&mut contents)?;
        }
        let partial = partials.entry(guid).or_insert_with(|| {
            order.push(guid);
            PartialAsset::default()
        });
        match member {
            0 if !entry.header().entry_type().is_dir() => partial.content = Some(contents),
            1 => partial.meta = Some(contents),
            2 => {
                let text = String::from_utf8_lossy(&contents);
                let path = text.lines().next().unwrap_or_default().to_owned();
                partial.path = Some(normalize_relative_path(&path)?);
            }
            _ => continue,
        }
    }

    let mut complete = Vec::with_capacity(partials.len());
    for guid in order {
        let Some(mut partial) = partials.remove(&guid) else {
            continue;
        };
        let Some(path) = partial.path.take() else {
            if reject_incomplete {
                return Err(PackageError::Incomplete(guid));
            }
            continue;
        };
        let Some(meta) = partial.meta.take() else {
            if reject_incomplete {
                return Err(PackageError::Incomplete(guid));
            }
            continue;
        };
        if is_folder_metadata(&meta) {
            complete.push(PackageAsset {
                guid,
                path,
                meta,
                content: Some(Vec::new()),
                kind: AssetKind::Directory,
            });
        } else if let Some(content) = partial.content.take() {
            complete.push(PackageAsset {
                guid,
                path,
                meta,
                content: Some(content),
                kind: AssetKind::File,
            });
        } else if reject_incomplete {
            return Err(PackageError::Incomplete(guid));
        }
    }
    Ok(complete)
}

pub fn write_package<W: Write>(
    writer: W,
    assets: &[PackageAsset],
    compression_level: u32,
) -> Result<(), PackageError> {
    write_package_with_icon(writer, assets, compression_level, None)
}

pub fn write_package_with_icon<W: Write>(
    writer: W,
    assets: &[PackageAsset],
    compression_level: u32,
    icon: Option<&[u8]>,
) -> Result<(), PackageError> {
    write_package_with_icon_progress(writer, assets, compression_level, icon, || {})
}

pub fn write_package_with_icon_progress<W: Write>(
    writer: W,
    assets: &[PackageAsset],
    compression_level: u32,
    icon: Option<&[u8]>,
    mut on_asset_written: impl FnMut(),
) -> Result<(), PackageError> {
    if compression_level > 9 {
        return Err(PackageError::InvalidAsset);
    }
    let encoder = GzEncoder::new(writer, Compression::new(compression_level));
    let mut builder = Builder::new(encoder);
    for asset in assets {
        append_member(
            &mut builder,
            format!("{}/pathname", asset.guid),
            asset.path.as_bytes(),
        )?;
        if let Some(content) = asset.content.as_deref()
            && !asset.is_directory()
        {
            append_member(&mut builder, format!("{}/asset", asset.guid), content)?;
        }
        append_member(
            &mut builder,
            format!("{}/asset.meta", asset.guid),
            &asset.meta,
        )?;
        on_asset_written();
    }
    if let Some(icon) = icon {
        append_member(&mut builder, ".icon.png".to_owned(), icon)?;
    }
    let encoder = builder.into_inner()?;
    encoder.finish()?;
    Ok(())
}

pub fn read_package_file(
    path: &Path,
    reject_incomplete: bool,
) -> Result<Vec<PackageAsset>, PackageError> {
    read_package(File::open(path)?, reject_incomplete)
}

pub fn list_package<R: Read>(reader: R) -> Result<Vec<(Guid, String)>, PackageError> {
    let mut archive = Archive::new(GzDecoder::new(reader));
    let mut entries = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let entry_path = entry.path()?;
        let mut components = entry_path
            .components()
            .filter(|component| !matches!(component, std::path::Component::CurDir));
        let Some(guid_component) = components.next() else {
            continue;
        };
        let Some(member_component) = components.next() else {
            continue;
        };
        if components.next().is_some()
            || member_component.as_os_str() != std::ffi::OsStr::new("pathname")
        {
            continue;
        }
        let Some(guid_text) = guid_component.as_os_str().to_str() else {
            continue;
        };
        let Ok(guid) = guid_text.parse::<Guid>() else {
            continue;
        };
        let mut contents = Vec::new();
        if let Ok(size) = usize::try_from(entry.size()) {
            contents.reserve(size);
        }
        entry.read_to_end(&mut contents)?;
        let text = String::from_utf8_lossy(&contents);
        let path = text.lines().next().unwrap_or_default();
        entries.push((guid, normalize_relative_path(path)?));
    }
    Ok(entries)
}

pub fn list_package_file(path: &Path) -> Result<Vec<(Guid, String)>, PackageError> {
    list_package(File::open(path)?)
}

fn append_member<W: Write>(
    builder: &mut Builder<W>,
    path: String,
    contents: &[u8],
) -> Result<(), PackageError> {
    let mut header = Header::new_gnu();
    header.set_mode(0o644);
    header.set_size(contents.len() as u64);
    header.set_mtime(0);
    header.set_cksum();
    builder.append_data(&mut header, path, contents)?;
    Ok(())
}

pub fn is_folder_metadata(metadata: &[u8]) -> bool {
    String::from_utf8_lossy(metadata).lines().any(|line| {
        let Some((key, value)) = line.split_once(':') else {
            return false;
        };
        key.trim() == "folderAsset"
            && matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "yes" | "true" | "1"
            )
    })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn round_trips_file_and_folder_entries() {
        let guid = "11111111111111111111111111111111".parse().unwrap();
        let folder = "22222222222222222222222222222222".parse().unwrap();
        let assets = vec![
            PackageAsset {
                guid,
                path: "Assets/Example.txt".to_owned(),
                meta: b"fileFormatVersion: 2\nguid: 11111111111111111111111111111111\n".to_vec(),
                content: Some(b"contents\n".to_vec()),
                kind: AssetKind::File,
            },
            PackageAsset {
                guid: folder,
                path: "Assets/Folder".to_owned(),
                meta: b"fileFormatVersion: 2\nguid: 22222222222222222222222222222222\nfolderAsset: yes\n"
                    .to_vec(),
                content: Some(Vec::new()),
                kind: AssetKind::Directory,
            },
        ];
        let mut bytes = Vec::new();
        write_package(&mut bytes, &assets, 5).unwrap();
        assert_eq!(read_package(Cursor::new(bytes), true).unwrap(), assets);
    }

    #[test]
    fn reports_each_written_asset() {
        let assets = vec![PackageAsset {
            guid: "55555555555555555555555555555555".parse().unwrap(),
            path: "Assets/Example.txt".to_owned(),
            meta: b"fileFormatVersion: 2\nguid: 55555555555555555555555555555555\n".to_vec(),
            content: Some(b"contents\n".to_vec()),
            kind: AssetKind::File,
        }];
        let mut reported = 0;
        write_package_with_icon_progress(Vec::new(), &assets, 5, None, || reported += 1).unwrap();
        assert_eq!(reported, assets.len());
    }

    #[test]
    fn lists_paths_without_requiring_complete_assets() {
        let guid = "55555555555555555555555555555555";
        let encoder = GzEncoder::new(Vec::new(), Compression::fast());
        let mut builder = Builder::new(encoder);
        append_member(
            &mut builder,
            format!("{guid}/pathname"),
            b"Assets/Listed.txt",
        )
        .unwrap();
        let package = builder.into_inner().unwrap().finish().unwrap();

        assert_eq!(
            list_package(Cursor::new(package)).unwrap(),
            vec![(guid.parse().unwrap(), "Assets/Listed.txt".to_owned())]
        );
    }

    #[test]
    fn rejects_incomplete_entries_only_in_strict_mode() {
        let package = build_partial_package("33333333333333333333333333333333");
        assert!(read_package(Cursor::new(&package), true).is_err());
        assert!(
            read_package(Cursor::new(package), false)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn accepts_folder_asset_member_after_folder_metadata() {
        let guid = "44444444444444444444444444444444";
        let encoder = GzEncoder::new(Vec::new(), Compression::fast());
        let mut builder = Builder::new(encoder);
        append_member(&mut builder, format!("{guid}/pathname"), b"Assets/Example").unwrap();
        append_member(
            &mut builder,
            format!("{guid}/asset.meta"),
            format!("fileFormatVersion: 2\nguid: {guid}\nfolderAsset: yes\n").as_bytes(),
        )
        .unwrap();
        append_member(&mut builder, format!("{guid}/asset"), b"").unwrap();
        let package = builder.into_inner().unwrap().finish().unwrap();

        let assets = read_package(Cursor::new(package), true).unwrap();
        assert_eq!(assets.len(), 1);
        assert_eq!(assets[0].kind, AssetKind::Directory);
    }

    fn build_partial_package(guid: &str) -> Vec<u8> {
        let encoder = GzEncoder::new(Vec::new(), Compression::fast());
        let mut builder = Builder::new(encoder);
        append_member(
            &mut builder,
            format!("{guid}/pathname"),
            b"Assets/Broken.txt",
        )
        .unwrap();
        builder.into_inner().unwrap().finish().unwrap()
    }
}
