use std::collections::{HashMap, HashSet};

use sha2::{Digest, Sha256};

use crate::asset::{AssetKind, Guid};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetIdentity {
    pub kind: AssetKind,
    pub extension: Option<String>,
    pub importer: Option<String>,
    pub unity_class_id: Option<u32>,
    pub script_guids: Vec<Guid>,
}

impl AssetIdentity {
    pub fn new(path: &str, kind: AssetKind, metadata: &[u8], content: Option<&[u8]>) -> Self {
        let extension = std::path::Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase);
        let metadata_text = String::from_utf8_lossy(metadata);
        let importer = metadata_text.lines().find_map(|line| {
            let line = line.trim();
            let key = line.strip_suffix(':')?;
            (!key.contains(char::is_whitespace) && key.ends_with("Importer"))
                .then(|| key.to_owned())
        });
        let content_text = content
            .filter(|content| is_likely_text(content))
            .and_then(|content| std::str::from_utf8(content).ok());
        let unity_class_id = content_text.and_then(parse_unity_class_id);
        let script_guids = content_text.map(parse_script_guids).unwrap_or_default();
        Self {
            kind,
            extension,
            importer,
            unity_class_id,
            script_guids,
        }
    }

    pub fn is_compatible_with(&self, other: &Self) -> bool {
        self.difference(other).is_none()
    }

    pub fn difference(&self, other: &Self) -> Option<String> {
        if self.kind != other.kind {
            return Some(format!(
                "kind differs ({} vs {})",
                kind_name(self.kind),
                kind_name(other.kind)
            ));
        }
        if let (Some(left), Some(right)) = (&self.extension, &other.extension)
            && left != right
        {
            return Some(format!("extension differs ({left} vs {right})"));
        }
        if let (Some(left), Some(right)) = (&self.importer, &other.importer)
            && left != right
        {
            return Some(format!("importer differs ({left} vs {right})"));
        }
        if let (Some(left), Some(right)) = (self.unity_class_id, other.unity_class_id)
            && left != right
        {
            return Some(format!("Unity class differs ({left} vs {right})"));
        }
        if !self.script_guids.is_empty()
            && !other.script_guids.is_empty()
            && self.script_guids != other.script_guids
        {
            return Some("serialized script type differs".to_owned());
        }
        None
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GuidRewriteResult {
    pub contents: Vec<u8>,
    pub replacements: usize,
    pub binary_references: Vec<Guid>,
    pub binary_unrewritten: bool,
}

pub fn rewrite_guid_references(contents: &[u8], remaps: &HashMap<Guid, Guid>) -> GuidRewriteResult {
    if remaps.is_empty() {
        return GuidRewriteResult {
            contents: contents.to_vec(),
            ..GuidRewriteResult::default()
        };
    }
    if !is_likely_text(contents) || std::str::from_utf8(contents).is_err() {
        return GuidRewriteResult {
            contents: contents.to_vec(),
            binary_references: find_binary_references(contents, remaps),
            binary_unrewritten: true,
            ..GuidRewriteResult::default()
        };
    }

    let mut output = Vec::with_capacity(contents.len());
    let mut replacements = 0;
    let mut index = 0;
    while index < contents.len() {
        if let Some(guid) = guid_token_at(contents, index)
            && let Some(replacement) = remaps.get(&guid)
        {
            write_hex_guid(&mut output, replacement);
            replacements += 1;
            index += 32;
            continue;
        }
        output.push(contents[index]);
        index += 1;
    }
    GuidRewriteResult {
        contents: output,
        replacements,
        ..GuidRewriteResult::default()
    }
}

pub fn generate_remapped_guid(
    original: Guid,
    incoming_path: &str,
    existing_path: &str,
    occupied: &HashSet<Guid>,
) -> Guid {
    for counter in 0_u32.. {
        let mut hash = Sha256::new();
        hash.update(original.as_bytes());
        hash.update([0]);
        hash.update(incoming_path.as_bytes());
        hash.update([0]);
        hash.update(existing_path.as_bytes());
        hash.update(counter.to_le_bytes());
        let digest = hash.finalize();
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&digest[..16]);
        let candidate = Guid::from_bytes(bytes);
        if !occupied.contains(&candidate) {
            return candidate;
        }
    }
    unreachable!("a 128-bit GUID candidate space is not exhausted")
}

fn parse_unity_class_id(contents: &str) -> Option<u32> {
    contents.lines().find_map(|line| {
        let (_, rest) = line.split_once("--- !u!")?;
        rest.split_whitespace().next()?.parse().ok()
    })
}

fn parse_script_guids(contents: &str) -> Vec<Guid> {
    let mut guids = contents
        .lines()
        .filter(|line| line.trim_start().starts_with("m_Script:"))
        .filter_map(|line| {
            let offset = line.find("guid:")? + "guid:".len();
            let token = line[offset..].trim_start();
            let end = token
                .as_bytes()
                .iter()
                .position(|byte| !byte.is_ascii_hexdigit())
                .unwrap_or(token.len());
            let token = &token[..end];
            token.parse().ok()
        })
        .collect::<Vec<_>>();
    guids.sort_unstable();
    guids.dedup();
    guids
}

fn find_binary_references(contents: &[u8], remaps: &HashMap<Guid, Guid>) -> Vec<Guid> {
    remaps
        .keys()
        .copied()
        .filter(|guid| {
            let mut expected = [0; 32];
            write_hex_guid_bytes(&mut expected, *guid);
            contents.windows(expected.len()).any(|window| {
                window
                    .iter()
                    .zip(&expected)
                    .all(|(left, right)| left.eq_ignore_ascii_case(right))
            })
        })
        .collect()
}

fn write_hex_guid(output: &mut Vec<u8>, guid: &Guid) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    output.reserve(32);
    for byte in guid.as_bytes() {
        output.push(HEX[(byte >> 4) as usize]);
        output.push(HEX[(byte & 0x0f) as usize]);
    }
}

fn write_hex_guid_bytes(output: &mut [u8; 32], guid: Guid) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for (index, byte) in guid.as_bytes().iter().enumerate() {
        output[index * 2] = HEX[(byte >> 4) as usize];
        output[index * 2 + 1] = HEX[(byte & 0x0f) as usize];
    }
}

fn guid_token_at(contents: &[u8], index: usize) -> Option<Guid> {
    let token = contents.get(index..index.checked_add(32)?)?;
    if index > 0 && contents[index - 1].is_ascii_hexdigit() {
        return None;
    }
    if contents.get(index + 32).is_some_and(u8::is_ascii_hexdigit) {
        return None;
    }
    token
        .iter()
        .all(u8::is_ascii_hexdigit)
        .then(|| std::str::from_utf8(token).ok()?.parse().ok())
        .flatten()
}

fn is_likely_text(contents: &[u8]) -> bool {
    if contents.contains(&0) {
        return false;
    }
    let sample = &contents[..contents.len().min(4096)];
    if sample.is_empty() {
        return true;
    }
    let controls = sample
        .iter()
        .filter(|value| **value < 9 || (**value > 13 && **value < 32))
        .count();
    controls <= sample.len() / 100
}

fn kind_name(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::File => "file",
        AssetKind::Directory => "directory",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatible_assets_can_move_without_remapping() {
        let left = AssetIdentity::new(
            "Assets/Old/Thing.png",
            AssetKind::File,
            b"TextureImporter:\n",
            None,
        );
        let right = AssetIdentity::new(
            "Assets/New/Thing.png",
            AssetKind::File,
            b"TextureImporter:\n",
            None,
        );

        assert!(left.is_compatible_with(&right));
    }

    #[test]
    fn detects_kind_extension_and_importer_differences() {
        let file = AssetIdentity::new(
            "Assets/Thing.png",
            AssetKind::File,
            b"TextureImporter:\n",
            None,
        );
        let folder = AssetIdentity::new(
            "Assets/Thing",
            AssetKind::Directory,
            b"folderAsset: yes\n",
            None,
        );
        let material = AssetIdentity::new(
            "Assets/Thing.mat",
            AssetKind::File,
            b"NativeFormatImporter:\n",
            None,
        );

        assert!(!file.is_compatible_with(&folder));
        assert!(!file.is_compatible_with(&material));
    }

    #[test]
    fn compares_available_unity_text_type_anchors() {
        let first = AssetIdentity::new(
            "Assets/Thing.asset",
            AssetKind::File,
            b"NativeFormatImporter:\n",
            Some(b"%YAML 1.1\n--- !u!114 &1\nMonoBehaviour:\n  m_Script: {fileID: 11500000, guid: 11111111111111111111111111111111, type: 3}\n"),
        );
        let second = AssetIdentity::new(
            "Assets/Thing.asset",
            AssetKind::File,
            b"NativeFormatImporter:\n",
            Some(b"%YAML 1.1\n--- !u!115 &1\nMonoBehaviour:\n  m_Script: {fileID: 11500000, guid: 22222222222222222222222222222222, type: 3}\n"),
        );
        let missing = AssetIdentity::new(
            "Assets/Thing.asset",
            AssetKind::File,
            b"NativeFormatImporter:\n",
            Some(b"binary-like"),
        );

        assert!(!first.is_compatible_with(&second));
        assert!(first.is_compatible_with(&missing));
    }

    #[test]
    fn rewrites_multiple_references_without_chaining() {
        let old: Guid = "11111111111111111111111111111111".parse().unwrap();
        let middle: Guid = "22222222222222222222222222222222".parse().unwrap();
        let new: Guid = "33333333333333333333333333333333".parse().unwrap();
        let remaps = HashMap::from([(old, middle), (middle, new)]);
        let result = rewrite_guid_references(
            b"guid: 11111111111111111111111111111111\r\nm: 22222222222222222222222222222222\r\n",
            &remaps,
        );

        assert_eq!(result.replacements, 2);
        assert_eq!(
            String::from_utf8(result.contents).unwrap(),
            "guid: 22222222222222222222222222222222\r\nm: 33333333333333333333333333333333\r\n"
        );
    }

    #[test]
    fn leaves_binary_data_and_reports_possible_references() {
        let old: Guid = "11111111111111111111111111111111".parse().unwrap();
        let new: Guid = "22222222222222222222222222222222".parse().unwrap();
        let contents = b"\0binary11111111111111111111111111111111data";
        let result = rewrite_guid_references(contents, &HashMap::from([(old, new)]));

        assert_eq!(result.contents, contents);
        assert_eq!(result.replacements, 0);
        assert_eq!(result.binary_references, vec![old]);
        assert!(result.binary_unrewritten);
    }

    #[test]
    fn detects_late_nul_bytes_as_binary() {
        let old: Guid = "11111111111111111111111111111111".parse().unwrap();
        let new: Guid = "22222222222222222222222222222222".parse().unwrap();
        let mut contents = vec![b'a'; 5000];
        contents[4990..].fill(0);
        contents.extend_from_slice(b"11111111111111111111111111111111");
        let result = rewrite_guid_references(&contents, &HashMap::from([(old, new)]));

        assert_eq!(result.contents, contents);
        assert_eq!(result.binary_references, vec![old]);
        assert!(result.binary_unrewritten);
    }

    #[test]
    fn generated_guids_are_deterministic_and_avoid_occupied_values() {
        let original = "11111111111111111111111111111111".parse().unwrap();
        let first = generate_remapped_guid(
            original,
            "Assets/New.mat",
            "Assets/Old.png",
            &HashSet::new(),
        );
        let second = generate_remapped_guid(
            original,
            "Assets/New.mat",
            "Assets/Old.png",
            &HashSet::from([first]),
        );

        assert_ne!(first, second);
        assert_eq!(
            first,
            generate_remapped_guid(
                original,
                "Assets/New.mat",
                "Assets/Old.png",
                &HashSet::new()
            )
        );
    }
}
