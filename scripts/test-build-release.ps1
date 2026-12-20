$ErrorActionPreference = 'Stop'
$script = Join-Path $PSScriptRoot 'build-release.ps1'
$cargoHome = Join-Path ([System.IO.Path]::GetTempPath()) 'cargo home'
$toolchain = Join-Path ([System.IO.Path]::GetTempPath()) 'rust toolchain'
$env:CARGO_HOME = $cargoHome

function rustc {
    $global:LASTEXITCODE = 0
    $toolchain
}

function cargo {
    $global:capturedFlags = @($env:CARGO_ENCODED_RUSTFLAGS -split ([char] 0x1f))
    $global:capturedArguments = @($args)
    $global:LASTEXITCODE = 0
}

function Assert($condition, $message) {
    if (-not $condition) {
        throw $message
    }
}

$env:CARGO_ENCODED_RUSTFLAGS = $null
$env:RUSTFLAGS = $null
& $script
Assert ($capturedFlags.Count -eq 3) 'Expected three separate remapping flags.'
Assert ($capturedFlags -ccontains "--remap-path-prefix=$cargoHome=cargo") 'Cargo home with spaces was not remapped.'
Assert ($capturedFlags -ccontains "--remap-path-prefix=$toolchain=toolchain") 'Toolchain with spaces was not remapped.'
Assert (-not $env:CARGO_ENCODED_RUSTFLAGS) 'Encoded flags leaked into the caller.'

$env:RUSTFLAGS = '--cfg=first --cfg=second'
& $script -Target 'example-target'
Assert ($capturedFlags[0] -ceq '--cfg=first' -and $capturedFlags[1] -ceq '--cfg=second') 'RUSTFLAGS were not preserved.'
Assert ($capturedArguments[-2] -ceq '--target' -and $capturedArguments[-1] -ceq 'example-target') 'Target was not forwarded.'

$env:CARGO_ENCODED_RUSTFLAGS = @('--cfg=encoded', '--cfg=other') -join ([char] 0x1f)
$originalFlags = $env:CARGO_ENCODED_RUSTFLAGS
& $script
Assert ($capturedFlags[0] -ceq '--cfg=encoded' -and $capturedFlags[1] -ceq '--cfg=other') 'Encoded flags were not preserved.'
Assert ($capturedFlags -cnotcontains '--cfg=first') 'RUSTFLAGS should not override encoded flags.'
Assert ($env:CARGO_ENCODED_RUSTFLAGS -ceq $originalFlags) 'Encoded flags were not restored.'

function cargo {
    $global:LASTEXITCODE = 17
}
& $script
Assert ($LASTEXITCODE -eq 17) 'Cargo failure was not propagated.'
Assert ($env:CARGO_ENCODED_RUSTFLAGS -ceq $originalFlags) 'Encoded flags were not restored after failure.'

$env:CARGO_HOME = Join-Path ([System.IO.Path]::GetTempPath()) 'cargo=home'
$rejected = $false
try {
    & $script
} catch {
    $rejected = $_.Exception.Message -like "*Cannot remap a source path containing '='*"
}
Assert $rejected 'Paths containing an equals sign must be rejected.'

Write-Output 'Release build script tests passed.'
