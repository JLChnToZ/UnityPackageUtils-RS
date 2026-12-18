# UnityPackageUtil

This directory contains the standalone Rust implementation of UnityPackageUtil. It
reads and writes the same gzip/tar Unity package layout as the .NET implementation
and includes pack, inspect, extract, and three-way merge workflows.

This is an experimental project on porting [whole tool originally written in C#](https://github.com/JLChnToZ/UnityPackageUtils) to Rust with Copilot.

## Build

```powershell
cargo build --release
```

The executable is written to `target\release\unity-package-util.exe` on Windows
or `target\release\unity-package-util` on Unix-like platforms.

## Commands

```text
unity-package-util pack [sources...] [--output PATH]
unity-package-util inspect package.unitypackage [...]
unity-package-util extract package.unitypackage [...] --output PATH
unity-package-util merge old.unitypackage new.unitypackage [destination-project]
```

Run `unity-package-util <command> --help` for all options.

The CLI intentionally uses Rust-native help and option spelling. Core workflows
remain compatible with the original implementation:

| Capability | Rust options |
| --- | --- |
| Output and dry run | `--output`, `--dry-run` |
| Glob filtering | `--filter` (repeatable) |
| Collision policy | `--replace`, `--keep` |
| Package icon/compression | `--icon`, `--compression-level 0..9` |
| Duplicate GUID discovery | `--skip-guid-probing` |
| Merge policy | `--keep-local`, `--keep-upstream` |
| Unity YAML merge | `--unity-yaml-merge PATH` |

The familiar `pack` (`p`), `extract` (`e`/`unpack`), and `merge` (`m`) aliases remain
available. The Unity package format, GUID-based merge semantics, conflict safety,
dry-run guarantees, and exit categories are the compatibility contract.

## Exit codes

- `0`: success
- `2`: invalid arguments, package, path, or Unity project
- `3`: unresolved merge conflict
- `4`: filesystem, process, or operation failure

## Tests and checks

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The tests cover gzip/tar round trips, folder records, strict incomplete-entry
handling, safe paths, GUID-based three-way merges, text conflicts, newline
preservation, renames, deletions, dry runs, destination drift, and rollback.

## Dependencies

Dependencies are compiled into the executable; users do not need Rust, .NET, or
another runtime. The dependency set is limited to CLI parsing, gzip/tar, glob
matching, sequence diffing, SHA-256 fingerprints, temporary files, and typed errors.
`flate2` uses its Rust miniz backend rather than a system compression library.
