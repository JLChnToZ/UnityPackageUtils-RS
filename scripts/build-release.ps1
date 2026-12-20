[CmdletBinding()]
param(
    [string] $Target
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
$cargoHome = [System.IO.Path]::GetFullPath($cargoHome, (Get-Location).Path)
$sysroot = & rustc --print sysroot
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

$flags = @(if ($env:CARGO_ENCODED_RUSTFLAGS) {
    $env:CARGO_ENCODED_RUSTFLAGS -split ([char] 0x1f)
} elseif ($env:RUSTFLAGS) {
    $env:RUSTFLAGS -split '\s+' | Where-Object { $_ }
})

foreach ($mapping in (@(
    @{ Path = $cargoHome; Name = 'cargo' }
    @{ Path = $sysroot; Name = 'toolchain' }
    @{ Path = $root; Name = 'workspace' }
) | Sort-Object { $_.Path.Length })) {
    if ($mapping.Path.Contains('=')) {
        throw "Cannot remap a source path containing '=': $($mapping.Path)"
    }
    $flags += "--remap-path-prefix=$($mapping.Path)=$($mapping.Name)"
}

$arguments = @('build', '--release', '--manifest-path', (Join-Path $root 'Cargo.toml'), '-p', 'unity-package-cli')
if ($Target) {
    $arguments += @('--target', $Target)
}

$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
try {
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join ([char] 0x1f)
    & cargo @arguments
    $result = $LASTEXITCODE
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
}
exit $result
