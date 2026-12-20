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

For a release build that also remaps local source paths, run the following from
the repository root using PowerShell 7 on Windows, Linux, or macOS:

```text
pwsh -File scripts/build-release.ps1
```

Add `-Target <target-triple>` for a cross-target build. The release workflow uses
the same script. It preserves flags from `CARGO_ENCODED_RUSTFLAGS` or `RUSTFLAGS`,
but, as with those Cargo environment variables generally, they take precedence
over rustflags in Cargo configuration files.

Remapping replaces local workspace, Cargo home, and toolchain prefixes in
compiled source locations; panic messages may therefore show remapped paths.
It does not remove all Rust strings or paths already embedded in precompiled
standard libraries. The release profile favors executable size, potentially at
the cost of compile time or runtime performance.

Release archives contain a combined `LICENSE` whose first section is this
project's MIT license, followed by the licenses and copyright notices of all
locked runtime dependencies. The release workflow generates those notices from
Cargo's locked dependency metadata and the legal files distributed with each
resolved crate.

## Commands

```text
unity-package-util pack [sources...] [--output PATH]
unity-package-util inspect package.unitypackage [...]
unity-package-util extract package.unitypackage [...] --output PATH
unity-package-util merge old.unitypackage new.unitypackage [destination-project]
```

Run `unity-package-util <command> --help` for all options. By default, progress
spinners and bars are drawn to stderr while the existing command output remains
on stdout. Add `--silent` before or after the subcommand to disable progress
output (for example, `unity-package-util inspect --silent package.unitypackage`).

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
| Progress output | Enabled by default; disable with `--silent` |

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
pwsh -File scripts/test-build-release.ps1
```

The tests cover gzip/tar round trips, folder records, strict incomplete-entry
handling, safe paths, GUID-based three-way merges, text conflicts, newline
preservation, renames, deletions, dry runs, destination drift, and rollback.

## Dependencies

Rust dependencies are compiled into the executable; users do not need Rust or
.NET installed. Platform system libraries may still be required. The dependency
set is limited to CLI parsing, gzip/tar, glob matching, terminal progress
reporting, sequence diffing, SHA-256 fingerprints, temporary files, and typed
errors.
`flate2` uses its Rust miniz backend rather than a system compression library.
