[CmdletBinding()]
param(
    [string] $OutputPath = 'release-license/LICENSE'
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (-not [System.IO.Path]::IsPathRooted($OutputPath)) {
    $OutputPath = Join-Path $root $OutputPath
}

$manifestPath = Join-Path $root 'crates/unity-package-cli/Cargo.toml'
$sourceLicensePath = Join-Path $root 'LICENSE'

$metadataOutput = & cargo metadata `
    --locked `
    --format-version 1 `
    --manifest-path $manifestPath
if ($LASTEXITCODE -ne 0) {
    throw "Cargo metadata generation failed with exit code $LASTEXITCODE."
}

$metadata = ($metadataOutput -join [Environment]::NewLine) | ConvertFrom-Json
$packagesById = @{}
foreach ($package in $metadata.packages) {
    $packagesById[$package.id] = $package
}
$nodesById = @{}
foreach ($node in $metadata.resolve.nodes) {
    $nodesById[$node.id] = $node
}

$workspaceCli = @($metadata.packages | Where-Object {
    $_.name -eq 'unity-package-cli' -and $_.source -eq $null
})
if ($workspaceCli.Count -ne 1) {
    throw 'Expected exactly one workspace unity-package-cli package in Cargo metadata.'
}

$runtimePackageIds = [System.Collections.Generic.HashSet[string]]::new(
    [System.StringComparer]::Ordinal
)
$pendingPackageIds = [System.Collections.Generic.Queue[string]]::new()
$pendingPackageIds.Enqueue([string] $workspaceCli[0].id)
while ($pendingPackageIds.Count -gt 0) {
    $packageId = $pendingPackageIds.Dequeue()
    if (-not $runtimePackageIds.Add($packageId)) {
        continue
    }
    $node = $nodesById[$packageId]
    if ($null -eq $node) {
        throw "Cargo metadata is missing resolve information for $packageId."
    }
    foreach ($dependency in $node.deps) {
        $isNormalDependency = $dependency.dep_kinds |
            Where-Object { $_.kind -eq $null -or $_.kind -eq 'normal' } |
            Select-Object -First 1
        if ($null -ne $isNormalDependency) {
            $pendingPackageIds.Enqueue([string] $dependency.pkg)
        }
    }
}

$runtimePackages = @(
    $runtimePackageIds |
        ForEach-Object { $packagesById[$_] } |
        Where-Object { $_.source -ne $null } |
        Sort-Object name, version, id
)
if ($runtimePackages.Count -eq 0) {
    throw 'No registry-backed runtime dependencies were found.'
}

$thirdPartySections = foreach ($package in $runtimePackages) {
    $packageRoot = Split-Path -Parent $package.manifest_path
    $legalFiles = @(
        Get-ChildItem -LiteralPath $packageRoot -Recurse -File |
            Where-Object {
                $_.Name -match '^(LICEN[CS]E|COPYING|NOTICE|COPYRIGHT|PATENTS|AUTHORS?)([.\-_].*)?$'
            }
    )
    if ($package.license_file) {
        $declaredLicensePath = Join-Path $packageRoot $package.license_file
        if (-not (Test-Path -LiteralPath $declaredLicensePath -PathType Leaf)) {
            throw "$($package.name) $($package.version) declares a missing license_file."
        }
        $legalFiles += Get-Item -LiteralPath $declaredLicensePath
    }
    $legalFiles = @(
        $legalFiles |
            Sort-Object FullName |
            Group-Object FullName |
            ForEach-Object { $_.Group[0] }
    )
    $licenseTexts = @(
        $legalFiles |
            Where-Object {
                $_.Name -match '^(LICEN[CS]E|COPYING|AUTHORS?)([.\-_].*)?$'
            }
    )
    if ($legalFiles.Count -eq 0 -or $licenseTexts.Count -eq 0) {
        throw "$($package.name) $($package.version) has no discoverable license text."
    }

    $fileSections = foreach ($legalFile in $legalFiles) {
        $relativePath = [System.IO.Path]::GetRelativePath($packageRoot, $legalFile.FullName)
        $contents = (Get-Content $legalFile.FullName -Raw).TrimEnd()
        if ([string]::IsNullOrWhiteSpace($contents)) {
            throw "$($package.name) $($package.version) has an empty legal notice at $relativePath."
        }
        @(
            $relativePath
            ('-' * $relativePath.Length)
            $contents
            ''
        ) -join [Environment]::NewLine
    }

    $licenseExpression = if ($package.license) { $package.license } else { 'unspecified' }
    $packageHeading = "$($package.name) $($package.version)"
    @(
        $packageHeading
        ('=' * $packageHeading.Length)
        "License expression: $licenseExpression"
        ''
        ($fileSections -join [Environment]::NewLine)
    ) -join [Environment]::NewLine
}

$thirdPartyNotices = @(
    'THIRD-PARTY DEPENDENCY NOTICES'
    '============================='
    ''
    'This section contains every normal dependency reachable from the released'
    'unity-package-cli binary, along with all license, copyright, notice, and patent'
    'files distributed with each resolved crate.'
    ''
    'Components'
    '----------'
    ''
    @(
        $runtimePackages |
            ForEach-Object {
                $licenseExpression = if ($_.license) { $_.license } else { 'unspecified' }
                "- $($_.name) $($_.version) ($licenseExpression)"
            }
    )
    ''
    ($thirdPartySections -join [Environment]::NewLine)
) -join [Environment]::NewLine

$sourceLicense = (Get-Content $sourceLicensePath -Raw).TrimEnd()
$combined = @(
    $sourceLicense
    ''
    '================================================================================'
    'THIRD-PARTY DEPENDENCIES'
    '================================================================================'
    ''
    $thirdPartyNotices.TrimEnd()
    ''
) -join [Environment]::NewLine

$outputDirectory = Split-Path -Parent $OutputPath
New-Item -ItemType Directory -Force $outputDirectory | Out-Null
Set-Content -Path $OutputPath -Value $combined -Encoding utf8NoBOM -NoNewline
