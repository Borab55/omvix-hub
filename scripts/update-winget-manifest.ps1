[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Version,

    [string]$InstallerSha256,

    [string]$InstallerPath,

    [string]$ManifestDir = "packaging/winget",

    [string]$OutputDir,

    [string]$ReleaseDate = (Get-Date -Format 'yyyy-MM-dd'),

    [switch]$ValidateOnly,

    [switch]$RequireNonZeroHash
)

$ErrorActionPreference = 'Stop'

$cleanVersion = $Version.Trim().TrimStart('v', 'V')
if ($cleanVersion -notmatch '^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$') {
    throw "Invalid SemVer version '$Version' (normalized '$cleanVersion')."
}

$expectedFiles = @(
    'Borab55.OmvixHub.yaml',
    'Borab55.OmvixHub.installer.yaml',
    'Borab55.OmvixHub.locale.en-US.yaml',
    'Borab55.OmvixHub.locale.tr-TR.yaml'
)

if (-not (Test-Path -LiteralPath $ManifestDir)) {
    throw "Manifest directory not found: $ManifestDir"
}

$targetDir = if ($ValidateOnly) {
    $ManifestDir
} elseif (-not [string]::IsNullOrWhiteSpace($OutputDir)) {
    $OutputDir
} else {
    $ManifestDir
}

if (-not $ValidateOnly) {
    if (-not [string]::IsNullOrWhiteSpace($InstallerPath)) {
        if (-not (Test-Path -LiteralPath $InstallerPath)) {
            throw "Installer binary not found: $InstallerPath"
        }
        $InstallerSha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $InstallerPath).Hash.ToUpperInvariant()
    }

    if ([string]::IsNullOrWhiteSpace($InstallerSha256)) {
        throw 'Either -InstallerPath or -InstallerSha256 must be specified when updating manifests.'
    }

    $normalizedHash = $InstallerSha256.Trim().ToUpperInvariant()
    if ($normalizedHash -notmatch '^[A-F0-9]{64}$') {
        throw "InstallerSha256 must be a 64-character hex string; got '$InstallerSha256'."
    }
    if ($RequireNonZeroHash -and $normalizedHash -eq ('0' * 64)) {
        throw 'InstallerSha256 cannot be all zeros when -RequireNonZeroHash is set.'
    }
    if ($ReleaseDate -notmatch '^\d{4}-\d{2}-\d{2}$') {
        throw "ReleaseDate must use YYYY-MM-DD format; got '$ReleaseDate'."
    }

    if (-not (Test-Path -LiteralPath $targetDir)) {
        New-Item -ItemType Directory -Path $targetDir -Force | Out-Null
    }

    $expectedUrl = "https://github.com/Borab55/omvix-hub/releases/download/v$cleanVersion/OmvixHub-v$cleanVersion-Setup.exe"
    $expectedNotesUrl = "https://github.com/Borab55/omvix-hub/releases/tag/v$cleanVersion"
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)

    foreach ($fileName in $expectedFiles) {
        $srcFile = Join-Path $ManifestDir $fileName
        if (-not (Test-Path -LiteralPath $srcFile)) {
            throw "Missing manifest file: $srcFile"
        }
        $content = Get-Content -Raw -LiteralPath $srcFile -Encoding UTF8
        $content = $content -replace "`r`n", "`n"
        $content = [regex]::Replace($content, '(?m)^PackageVersion:\s*.+$', "PackageVersion: $cleanVersion")

        if ($fileName -eq 'Borab55.OmvixHub.installer.yaml') {
            $content = [regex]::Replace($content, '(?m)^ReleaseDate:\s*.+$', "ReleaseDate: $ReleaseDate")
            $content = [regex]::Replace($content, '(?m)^(\s*InstallerUrl:\s*).+$', "`${1}$expectedUrl")
            $content = [regex]::Replace($content, '(?m)^(\s*InstallerSha256:\s*).+$', "`${1}$normalizedHash")
        }

        if ($fileName -like '*.locale.*.yaml') {
            $content = [regex]::Replace($content, '(?m)^ReleaseNotesUrl:\s*.+$', "ReleaseNotesUrl: $expectedNotesUrl")
        }

        $dstFile = Join-Path $targetDir $fileName
        [System.IO.File]::WriteAllText($dstFile, $content, $utf8NoBom)
    }

    Write-Host "Updated WinGet manifests for v$cleanVersion (SHA256=$normalizedHash) in $targetDir"
}

$expectedUrl = "https://github.com/Borab55/omvix-hub/releases/download/v$cleanVersion/OmvixHub-v$cleanVersion-Setup.exe"
$expectedNotesUrl = "https://github.com/Borab55/omvix-hub/releases/tag/v$cleanVersion"

foreach ($fileName in $expectedFiles) {
    $filePath = Join-Path $targetDir $fileName
    if (-not (Test-Path -LiteralPath $filePath)) {
        throw "Validation failed: missing $filePath"
    }
    $text = Get-Content -Raw -LiteralPath $filePath -Encoding UTF8

    if ($text -notmatch '(?m)^# yaml-language-server: \$schema=https://aka\.ms/winget-manifest\.[^.]+\.1\.6\.0\.schema\.json') {
        throw "Validation failed in ${fileName}: missing 1.6.0 schema header comment"
    }
    if ($text -notmatch '(?m)^PackageIdentifier:\s*Borab55\.OmvixHub\r?$') {
        throw "Validation failed in ${fileName}: unexpected PackageIdentifier"
    }
    if ($text -notmatch "(?m)^PackageVersion:\s*$([regex]::Escape($cleanVersion))\r?$") {
        throw "Validation failed in ${fileName}: PackageVersion mismatch (expected $cleanVersion)"
    }
    if ($text -notmatch '(?m)^ManifestVersion:\s*1\.6\.0\r?$') {
        throw "Validation failed in ${fileName}: ManifestVersion must be 1.6.0"
    }

    if ($fileName -eq 'Borab55.OmvixHub.installer.yaml') {
        if ($text -notmatch '(?m)^InstallerType:\s*inno\r?$') {
            throw "Validation failed in ${fileName}: InstallerType must be inno"
        }
        if ($text -notmatch '(?m)^\s*Silent:\s*/VERYSILENT\b') {
            throw "Validation failed in ${fileName}: missing /VERYSILENT silent switch"
        }
        if ($text -notmatch "(?m)^\s*InstallerUrl:\s*$([regex]::Escape($expectedUrl))\r?$") {
            throw "Validation failed in ${fileName}: InstallerUrl mismatch (expected $expectedUrl)"
        }
        $hm = [regex]::Match($text, '(?m)^\s*InstallerSha256:\s*([A-Fa-f0-9]{64})\r?$')
        if (-not $hm.Success) {
            throw "Validation failed in ${fileName}: InstallerSha256 missing or not 64-char hex"
        }
        $foundHash = $hm.Groups[1].Value
        if ($foundHash -cne $foundHash.ToUpperInvariant()) {
            throw "Validation failed in ${fileName}: InstallerSha256 must be uppercase hex"
        }
        if ($RequireNonZeroHash -and $foundHash -eq ('0' * 64)) {
            throw "Validation failed in ${fileName}: InstallerSha256 is still zero placeholder"
        }
    }

    if ($fileName -like '*.locale.*.yaml') {
        if ($text -notmatch "(?m)^ReleaseNotesUrl:\s*$([regex]::Escape($expectedNotesUrl))\r?$") {
            throw "Validation failed in ${fileName}: ReleaseNotesUrl mismatch (expected $expectedNotesUrl)"
        }
    }
}

Write-Host "Validated WinGet 1.6.0 manifests cleanly for v$cleanVersion in $targetDir"
