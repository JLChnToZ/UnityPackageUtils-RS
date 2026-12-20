[CmdletBinding()]
param(
    [string] $OutputPath = 'release-license/LICENSE',
    [string] $Target
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (-not [System.IO.Path]::IsPathRooted($OutputPath)) {
    $OutputPath = Join-Path $root $OutputPath
}

$manifestPath = Join-Path $root 'crates/unity-package-cli/Cargo.toml'
$sourceLicensePath = Join-Path $root 'LICENSE'

$metadataArguments = @(
    'metadata'
    '--locked'
    '--format-version'
    '1'
    '--manifest-path'
    $manifestPath
)
if (-not $Target) {
    $rustcVersion = & rustc -vV
    if ($LASTEXITCODE -ne 0) {
        throw "Rust host discovery failed with exit code $LASTEXITCODE."
    }
    $Target = ($rustcVersion | Where-Object { $_ -like 'host: *' } |
        Select-Object -First 1) -replace '^host:\s*', ''
    if (-not $Target) {
        throw 'Unable to determine the Rust host target.'
    }
}
$metadataArguments += @('--filter-platform', $Target)

$metadataOutput = & cargo @metadataArguments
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
            $dependencyPackage = $packagesById[$dependency.pkg]
            $isProcMacroOnly = @(
                $dependencyPackage.targets |
                    Where-Object { $_.kind -contains 'proc-macro' }
            ).Count -gt 0 -and @(
                $dependencyPackage.targets |
                    Where-Object {
                        $_.kind -contains 'lib' -or
                        $_.kind -contains 'rlib' -or
                        $_.kind -contains 'dylib' -or
                        $_.kind -contains 'cdylib' -or
                        $_.kind -contains 'staticlib'
                    }
            ).Count -eq 0
            if (-not $isProcMacroOnly) {
                $pendingPackageIds.Enqueue([string] $dependency.pkg)
            }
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
    throw "No registry-backed runtime dependencies were found for $Target."
}

$legalNoticeGroups = @{}
foreach ($package in $runtimePackages) {
    $packageRoot = Split-Path -Parent $package.manifest_path
    $declaredLicensePath = $null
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
                ($declaredLicensePath -and $_.FullName -eq $declaredLicensePath) -or
                $_.Name -match '^(LICEN[CS]E|COPYING|AUTHORS?)([.\-_].*)?$'
            }
    )
    if ($legalFiles.Count -eq 0 -or $licenseTexts.Count -eq 0) {
        throw "$($package.name) $($package.version) has no discoverable license text."
    }

    foreach ($legalFile in $legalFiles) {
        $relativePath = [System.IO.Path]::GetRelativePath($packageRoot, $legalFile.FullName)
        $contents = (Get-Content $legalFile.FullName -Raw) `
            -replace "`r`n", "`n" `
            -replace "`r", "`n"
        $contents = $contents.TrimEnd()
        if ([string]::IsNullOrWhiteSpace($contents)) {
            throw "$($package.name) $($package.version) has an empty legal notice at $relativePath."
        }
        if (-not $legalNoticeGroups.ContainsKey($contents)) {
            $legalNoticeGroups[$contents] = [System.Collections.Generic.List[string]]::new()
        }
        $legalNoticeGroups[$contents].Add(
            "- $($package.name) $($package.version): $relativePath"
        )
    }
}

$noticeSections = @(
    $legalNoticeGroups.GetEnumerator() |
        Sort-Object { $_.Value[0] } |
        ForEach-Object -Begin { $noticeIndex = 0 } -Process {
            $noticeIndex++
            $noticeHeading = "Notice $noticeIndex"
            @(
                $noticeHeading
                ('=' * $noticeHeading.Length)
                'Used by:'
                ($_.Value | Sort-Object -Unique)
                ''
                $_.Key
                ''
            ) -join [Environment]::NewLine
        }
)

$licenseExpressions = @(
    $runtimePackages |
        ForEach-Object {
            $licenseExpression = if ($_.license) { $_.license } else { 'unspecified' }
            "- $($_.name) $($_.version): $licenseExpression"
        }
)

$thirdPartyNotices = @(
    'THIRD-PARTY DEPENDENCY NOTICES'
    '============================='
    ''
    "Target: $Target"
    ''
    'This section contains the normal, target-linked dependencies of the released'
    'unity-package-cli binary. Proc-macro and build dependencies are excluded because'
    'they execute during compilation and are not linked into the executable.'
    'Identical legal notices distributed with multiple crates or files are included once.'
    ''
    'Components'
    '----------'
    $licenseExpressions
    ''
    'License and Copyright Notices'
    '-----------------------------'
    ''
    ($noticeSections -join [Environment]::NewLine)
)

$sourceLicense = (Get-Content $sourceLicensePath -Raw).TrimEnd()
$combined = @(
    $sourceLicense
    ''
    '================================================================================'
    'THIRD-PARTY DEPENDENCIES'
    '================================================================================'
    ''
    ($thirdPartyNotices -join [Environment]::NewLine).TrimEnd()
    ''
) -join [Environment]::NewLine

$outputDirectory = Split-Path -Parent $OutputPath
New-Item -ItemType Directory -Force $outputDirectory | Out-Null
Set-Content -Path $OutputPath -Value $combined -Encoding utf8NoBOM -NoNewline
