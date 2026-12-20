use std::borrow::Cow;
use std::ops::Range;

use similar::{Algorithm, DiffTag, capture_diff_slices};
use thiserror::Error;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TextConflict {
    pub base_line: usize,
    pub base_count: usize,
    pub local_line: usize,
    pub upstream_line: usize,
    pub local_lines: Vec<String>,
    pub upstream_lines: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TextMergeResult {
    pub output: Vec<u8>,
    pub conflicts: Vec<TextConflict>,
}

impl TextMergeResult {
    pub fn is_clean(&self) -> bool {
        self.conflicts.is_empty()
    }
}

#[derive(Debug, Error)]
#[error("text files are not valid UTF-8")]
pub struct TextError;

#[derive(Clone, Debug)]
struct Edit<'a> {
    base: Range<usize>,
    replacement: Vec<&'a str>,
}

pub fn merge_text(
    base: &[u8],
    local: &[u8],
    upstream: &[u8],
) -> Result<TextMergeResult, TextError> {
    let base_text = std::str::from_utf8(base).map_err(|_| TextError)?;
    let local_text = std::str::from_utf8(local).map_err(|_| TextError)?;
    let upstream_text = std::str::from_utf8(upstream).map_err(|_| TextError)?;
    let base_lines = lines(base_text);
    let local_lines = lines(local_text);
    let upstream_lines = lines(upstream_text);
    let local_edits = edits(&base_lines, &local_lines);
    let upstream_edits = edits(&base_lines, &upstream_lines);
    let mut output = Vec::new();
    let mut conflicts = Vec::new();
    let mut cursor = 0;
    let (mut local_index, mut upstream_index) = (0, 0);

    while local_index < local_edits.len() || upstream_index < upstream_edits.len() {
        let next_start = match (
            local_edits.get(local_index),
            upstream_edits.get(upstream_index),
        ) {
            (Some(local), Some(upstream)) => local.base.start.min(upstream.base.start),
            (Some(local), None) => local.base.start,
            (None, Some(upstream)) => upstream.base.start,
            (None, None) => break,
        };
        if cursor < next_start {
            output.extend(
                base_lines[cursor..next_start]
                    .iter()
                    .copied()
                    .map(Cow::Borrowed),
            );
        }

        let mut cluster_end = next_start;
        let local_group_start = local_index;
        let upstream_group_start = upstream_index;
        loop {
            let before = cluster_end;
            while let Some(edit) = local_edits.get(local_index)
                && edit.base.start <= cluster_end
            {
                cluster_end = cluster_end.max(edit.base.end);
                local_index += 1;
            }
            while let Some(edit) = upstream_edits.get(upstream_index)
                && edit.base.start <= cluster_end
            {
                cluster_end = cluster_end.max(edit.base.end);
                upstream_index += 1;
            }
            if cluster_end == before {
                break;
            }
        }
        let local_group = &local_edits[local_group_start..local_index];
        let upstream_group = &upstream_edits[upstream_group_start..upstream_index];
        if local_group.is_empty() {
            output.extend(
                apply_edits(&base_lines, next_start, cluster_end, upstream_group)
                    .into_iter()
                    .map(Cow::Borrowed),
            );
        } else if upstream_group.is_empty() {
            output.extend(
                apply_edits(&base_lines, next_start, cluster_end, local_group)
                    .into_iter()
                    .map(Cow::Borrowed),
            );
        } else {
            let local_result = apply_edits(&base_lines, next_start, cluster_end, local_group);
            let upstream_result = apply_edits(&base_lines, next_start, cluster_end, upstream_group);
            if local_result == upstream_result {
                output.extend(local_result.into_iter().map(Cow::Borrowed));
            } else {
                conflicts.push(TextConflict {
                    base_line: next_start + 1,
                    base_count: cluster_end.saturating_sub(next_start).max(1),
                    local_line: mapped_line(&local_edits, next_start, local_index),
                    upstream_line: mapped_line(&upstream_edits, next_start, upstream_index),
                    local_lines: local_result.iter().copied().map(str::to_owned).collect(),
                    upstream_lines: upstream_result.iter().copied().map(str::to_owned).collect(),
                });
                output.push(Cow::Owned(format!(
                    "<<<<<<< LOCAL (line {})",
                    next_start + 1
                )));
                output.extend(local_result.into_iter().map(Cow::Borrowed));
                output.push(Cow::Borrowed("======="));
                output.extend(upstream_result.into_iter().map(Cow::Borrowed));
                output.push(Cow::Owned(format!(
                    ">>>>>>> UPSTREAM (line {})",
                    next_start + 1
                )));
            }
        }
        cursor = cluster_end;
    }
    output.extend(base_lines[cursor..].iter().copied().map(Cow::Borrowed));
    render(
        output,
        local_text.contains("\r\n"),
        local_text.ends_with('\n'),
        conflicts,
    )
}

fn render(
    lines: Vec<Cow<'_, str>>,
    crlf: bool,
    final_newline: bool,
    conflicts: Vec<TextConflict>,
) -> Result<TextMergeResult, TextError> {
    let newline = if crlf { "\r\n" } else { "\n" };
    let separator_bytes = if lines.len() > 1 {
        newline.len() * (lines.len() - 1)
    } else {
        0
    };
    let mut rendered =
        String::with_capacity(lines.iter().map(|line| line.len()).sum::<usize>() + separator_bytes);
    for (index, line) in lines.iter().enumerate() {
        if index != 0 {
            rendered.push_str(newline);
        }
        rendered.push_str(line);
    }
    if final_newline && !lines.is_empty() {
        rendered.push_str(newline);
    }
    Ok(TextMergeResult {
        output: rendered.into_bytes(),
        conflicts,
    })
}

fn lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect::<Vec<_>>();
    if text.ends_with('\n') {
        lines.pop();
    }
    lines
}

fn edits<'a>(base: &[&str], changed: &[&'a str]) -> Vec<Edit<'a>> {
    capture_diff_slices(Algorithm::Myers, base, changed)
        .into_iter()
        .filter_map(|operation| {
            let (tag, old, new) = operation.as_tag_tuple();
            if tag == DiffTag::Equal {
                None
            } else {
                Some(Edit {
                    base: old,
                    replacement: changed[new].to_vec(),
                })
            }
        })
        .collect()
}

fn apply_edits<'a>(base: &[&'a str], start: usize, end: usize, edits: &[Edit<'a>]) -> Vec<&'a str> {
    let mut result = Vec::new();
    let mut cursor = start;
    for edit in edits {
        if cursor < edit.base.start {
            result.extend_from_slice(&base[cursor..edit.base.start]);
        }
        result.extend(edit.replacement.iter().cloned());
        cursor = edit.base.end.max(cursor);
    }
    if cursor < end {
        result.extend_from_slice(&base[cursor..end]);
    }
    result
}

fn mapped_line(edits: &[Edit<'_>], base_line: usize, consumed: usize) -> usize {
    let mut delta: isize = 0;
    for edit in edits.iter().take(consumed) {
        if edit.base.start > base_line {
            break;
        }
        delta += edit.replacement.len() as isize
            - edit.base.end.saturating_sub(edit.base.start) as isize;
    }
    (base_line as isize + delta + 1).max(1) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_disjoint_changes() {
        let result = merge_text(
            b"one\ntwo\nthree\n",
            b"ONE\ntwo\nthree\n",
            b"one\ntwo\nTHREE\n",
        )
        .unwrap();
        assert!(result.is_clean());
        assert_eq!(result.output, b"ONE\ntwo\nTHREE\n");
    }

    #[test]
    fn produces_git_style_overlap() {
        let result = merge_text(b"one\ntwo\n", b"one\nlocal\n", b"one\nupstream\n").unwrap();
        assert_eq!(result.conflicts.len(), 1);
        assert_eq!(
            String::from_utf8(result.output).unwrap(),
            "one\n<<<<<<< LOCAL (line 2)\nlocal\n=======\nupstream\n>>>>>>> UPSTREAM (line 2)\n"
        );
    }

    #[test]
    fn preserves_crlf_and_final_newline() {
        let result = merge_text(
            b"one\r\ntwo\r\nthree",
            b"ONE\r\ntwo\r\nthree",
            b"one\r\ntwo\r\nTHREE",
        )
        .unwrap();
        assert_eq!(result.output, b"ONE\r\ntwo\r\nTHREE");
    }

    #[test]
    fn produces_conflict_for_overlapping_insertions() {
        let result = merge_text(
            b"first\nsecond\n",
            b"first\nlocal\nsecond\n",
            b"first\nupstream\nsecond\n",
        )
        .unwrap();
        assert_eq!(result.conflicts.len(), 1);
        assert_eq!(result.conflicts[0].base_line, 2);
    }

    #[test]
    fn preserves_safe_changes_between_multiple_conflicts() {
        let result = merge_text(
            b"a\nb\nc\nd\ne\n",
            b"L1\nb\nc\nd\nL2\n",
            b"U1\nb\nC\nd\nU2\n",
        )
        .unwrap();
        assert_eq!(result.conflicts.len(), 2);
        let output = String::from_utf8(result.output).unwrap();
        assert!(output.contains("\nb\nC\nd\n"));
    }

    #[test]
    fn conflicts_on_deletion_versus_modification() {
        let result = merge_text(
            b"first\nsecond\nthird\n",
            b"first\nthird\n",
            b"first\nchanged\nthird\n",
        )
        .unwrap();
        assert_eq!(result.conflicts.len(), 1);
    }

    #[test]
    fn handles_files_beyond_small_matrix_sizes() {
        let base = (0..300)
            .map(|line| format!("line {line}\n"))
            .collect::<String>();
        let local = base.replacen("line 10\n", "local 10\n", 1);
        let upstream = base.replacen("line 290\n", "upstream 290\n", 1);
        let expected = upstream.replacen("line 10\n", "local 10\n", 1);
        let result = merge_text(base.as_bytes(), local.as_bytes(), upstream.as_bytes()).unwrap();
        assert!(result.is_clean());
        assert_eq!(result.output, expected.as_bytes());
    }
}
