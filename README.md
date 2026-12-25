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
project's MIT license, followed by the licenses and copyright notices of the
target-linked runtime dependencies for that archive. The release workflow
generates those notices from Cargo's locked, target-filtered dependency metadata
and the legal files distributed with each resolved crate. Proc-macro and build
dependencies are excluded because they are not linked into the executable, and
identical legal texts are grouped and included only once.

## Commands

```text
unity-package-util pack [sources...] [--output PATH] [--include-directory-guid]
unity-package-util inspect package.unitypackage [...]
unity-package-util extract package.unitypackage [...] [destination-dir] [--output PATH]
unity-package-util merge old.unitypackage new.unitypackage [destination-project]
```

For `extract`, a single positional argument that resolves to a directory is
treated as the destination (passing multiple directories or combining one with
`--output` exits with code `2`). When `--output` / `destination-dir` (for
`extract`) or `destination-project` (for `merge`) is omitted, the command
defaults to the Unity project containing the current working directory. Outside
a Unity project, `extract` falls back to the first package's parent directory
(or lists package contents if empty), while `merge` exits with an error (exit
code `2`).

Run `unity-package-util <command> --help` for all options. By default, progress
spinners and bars are drawn to stderr while the existing command output remains
on stdout. Add `--silent` before or after the subcommand to disable progress
output (for example, `unity-package-util inspect --silent package.unitypackage`).

### Shell completion

Generate and load completion scripts with `unity-package-util completions
[shell]`. When `shell` is omitted, the current shell is auto-detected from the
environment (`SHELL`, or `powershell` on Windows when `SHELL` is unset).
Supported shells are `bash`, `elvish`, `fish`, `powershell`, and `zsh`. For
example:

```powershell
unity-package-util completions powershell | Out-String | Invoke-Expression
```

```bash
source <(unity-package-util completions bash)
```

Add the corresponding command to your shell profile to enable completion in
future sessions. For Fish, redirect the generated script to
`~/.config/fish/completions/unity-package-util.fish`. The generated scripts
complete subcommands, options, option values, and filesystem arguments.

The CLI intentionally uses Rust-native help and option spelling. Core workflows
remain compatible with the original implementation:

| Capability | Rust options |
| --- | --- |
| Output and dry run | `--output`, `--dry-run` |
| Glob filtering | `--filter` (repeatable) |
| Collision policy | `--replace`, `--keep` |
| Package icon/compression | `--icon`, `--compression-level 0..9` |
| Directory GUID records while packing | `--include-directory-guid` |
| Duplicate GUID discovery | `--skip-guid-probing` |
| Merge policy | `--keep-local`, `--keep-upstream` |
| Unity YAML merge | `--unity-yaml-merge PATH` |
| Progress output | Enabled by default; disable with `--silent` |

The familiar `pack` (`p`), `extract` (`e`/`unpack`), and `merge` (`m`) aliases remain
available. The Unity package format, GUID-based merge semantics, conflict safety,
dry-run guarantees, and exit categories are the compatibility contract.

### Directory-aware extraction and merge

Packing excludes directory assets by default, including directory records read
from an input `.unitypackage`. Pass `--include-directory-guid` to include
directories that have valid `.meta` GUIDs. File assets and their metadata are
unaffected.

When a package contains directory records, extract and merge use those directory
GUIDs to follow folders moved within the destination project. Resolution happens
at each directory depth:

1. An existing directory at the expected name wins, even if a matching GUID
   exists elsewhere.
2. Otherwise, a unique destination directory with the ancestor's GUID is used.
3. If neither match is available, the original package path is retained.

This lets newly added children follow a locally moved folder even when the
children themselves have never existed in the destination. Existing compatible
asset GUIDs retain the normal duplicate and three-way merge policies. Packages
without directory records continue to work with literal paths and asset-level
GUID matching.

`Library/PackageCache` is treated as Unity Package Manager-owned storage.
It may be scanned for existing GUIDs, but extract and merge never write, replace,
delete, or reroute content into it. Extraction skips package paths targeting that
tree; merge rejects planned operations beneath it.

### Extract GUID collisions

Before writing, extract compares a package asset's identity with the destination
object that owns the same GUID. The comparison uses folder/file kind, extension,
Unity importer metadata, and available text-serialized class/script anchors.
Compatible assets retain the existing moved-asset behavior.

For an incompatible collision, the default and interactive modes warn and assign
the incoming package asset a deterministic, unused GUID. The tool then updates
the asset's `.meta` and complete 32-character GUID references across selected
textual package metadata, YAML, and JSON-like content before extraction. Filtering
and dry-run behavior are preserved.

The explicit collision flags retain these meanings:

- `--keep` skips the incompatible incoming object and preserves the destination
  object.
- `--replace` preserves the previous overwrite behavior and does not remap.
- `--skip-guid-probing` disables destination collision discovery, so automatic
  remapping is not available.

Binary serialized assets are not byte-rewritten. When remapping occurs, extract
warns for binary package content that cannot be safely inspected or updated, so
binary references may still require repair in Unity.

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
preservation, renames, deletions, moved-directory routing, name/GUID priority,
package-wide text GUID remapping, binary warnings, collision policies, dry runs,
destination drift, and rollback.

## Dependencies

Rust dependencies are compiled into the executable; users do not need Rust or
.NET installed. Platform system libraries may still be required. The dependency
set is limited to CLI parsing, gzip/tar, glob matching, terminal progress
reporting, sequence diffing, SHA-256 fingerprints, temporary files, and typed
errors.
`flate2` uses its Rust miniz backend rather than a system compression library.
