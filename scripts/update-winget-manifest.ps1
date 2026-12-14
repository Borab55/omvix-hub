[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Version,

    [string]$InstallerSha256,

    [string]$InstallerPath,

    [string]$ManifestDir = "packaging/winget",

    [string]$OutputDir,

    [string]$ReleaseDate = (Get-Date).ToUniversalTime().ToString('yyyy-MM-dd'),

    [switch]$ValidateOnly,

    [switch]$RequireNonZeroHash
)

$ErrorActionPreference = 'Stop'

$cleanVersion = $Version.Trim() -replace '^[vV]', ''
if ($cleanVersion -notmatch '^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*))*)?$') {
    throw "Invalid SemVer 2.0.0 version '$Version' (normalized '$cleanVersion')."
}

$expectedFiles = @(
    'Borab55.OmvixHub.yaml',
    'Borab55.OmvixHub.installer.yaml',
    'Borab55.OmvixHub.locale.en-US.yaml',
    'Borab55.OmvixHub.locale.tr-TR.yaml'
)

$resolvedManifestDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($ManifestDir)
if (-not (Test-Path -LiteralPath $resolvedManifestDir)) {
    throw "Manifest directory not found: $resolvedManifestDir"
}

$targetDir = if ($ValidateOnly) {
    $resolvedManifestDir
} elseif (-not [string]::IsNullOrWhiteSpace($OutputDir)) {
    $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDir)
} else {
    $resolvedManifestDir
}

function Set-YamlField {
    param(
        [string]$Text,
        [string]$Pattern,
        [string]$Replacement,
        [string]$FileName,
        [string]$FieldName
    )
    $rx = [regex]::new($Pattern)
    if (-not $rx.IsMatch($Text)) {
        throw "Failed updating ${FileName}: expected field matching '$FieldName' was not found."
    }
    $safeReplacement = $Replacement.Replace('$', '$$')
    return $rx.Replace($Text, $safeReplacement)
}

if (-not $ValidateOnly) {
    if (-not [string]::IsNullOrWhiteSpace($InstallerPath)) {
        $resolvedInstallerPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($InstallerPath)
        if (-not (Test-Path -LiteralPath $resolvedInstallerPath)) {
            throw "Installer binary not found: $resolvedInstallerPath"
        }
        $InstallerSha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $resolvedInstallerPath).Hash.ToUpperInvariant()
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
    $parsedDate = [datetime]::MinValue
    if (-not [datetime]::TryParseExact($ReleaseDate, 'yyyy-MM-dd', [System.Globalization.CultureInfo]::InvariantCulture, [System.Globalization.DateTimeStyles]::None, [ref]$parsedDate)) {
        throw "ReleaseDate must be a valid calendar date in YYYY-MM-DD format; got '$ReleaseDate'."
    }

    $expectedUrl = "https://github.com/Borab55/omvix-hub/releases/download/v$cleanVersion/OmvixHub-v$cleanVersion-Setup.exe"
    $expectedNotesUrl = "https://github.com/Borab55/omvix-hub/releases/tag/v$cleanVersion"
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    $renderedManifests = [ordered]@{}

    foreach ($fileName in $expectedFiles) {
        $srcFile = Join-Path $resolvedManifestDir $fileName
        if (-not (Test-Path -LiteralPath $srcFile)) {
            throw "Missing manifest file: $srcFile"
        }
        $content = Get-Content -Raw -LiteralPath $srcFile -Encoding UTF8
        $content = $content -replace "`r`n", "`n"
        $content = Set-YamlField -Text $content -Pattern '(?m)^PackageVersion:\s*.+$' -Replacement "PackageVersion: $cleanVersion" -FileName $fileName -FieldName 'PackageVersion'

        if ($fileName -eq 'Borab55.OmvixHub.installer.yaml') {
            $content = Set-YamlField -Text $content -Pattern '(?m)^ReleaseDate:\s*.+$' -Replacement "ReleaseDate: $ReleaseDate" -FileName $fileName -FieldName 'ReleaseDate'
            $content = Set-YamlField -Text $content -Pattern '(?m)^(\s*InstallerUrl:\s*).+$' -Replacement "`${1}$expectedUrl" -FileName $fileName -FieldName 'InstallerUrl'
            $content = Set-YamlField -Text $content -Pattern '(?m)^(\s*InstallerSha256:\s*).+$' -Replacement "`${1}$normalizedHash" -FileName $fileName -FieldName 'InstallerSha256'
        }

        if ($fileName -like '*.locale.*.yaml') {
            $content = Set-YamlField -Text $content -Pattern '(?m)^ReleaseNotesUrl:\s*.+$' -Replacement "ReleaseNotesUrl: $expectedNotesUrl" -FileName $fileName -FieldName 'ReleaseNotesUrl'
        }

        $renderedManifests[$fileName] = $content
    }

    if (-not (Test-Path -LiteralPath $targetDir)) {
        New-Item -ItemType Directory -Path $targetDir -Force | Out-Null
    }

    foreach ($fileName in $expectedFiles) {
        $dstFile = Join-Path $targetDir $fileName
        $tmpFile = "$dstFile.$([System.Guid]::NewGuid().ToString('N')).tmp"
        try {
            [System.IO.File]::WriteAllText($tmpFile, $renderedManifests[$fileName], $utf8NoBom)
            Move-Item -LiteralPath $tmpFile -Destination $dstFile -Force
        } finally {
            if (Test-Path -LiteralPath $tmpFile) {
                Remove-Item -LiteralPath $tmpFile -Force -ErrorAction SilentlyContinue
            }
        }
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
        if ($text -notmatch '(?m)^ElevationRequirement:\s*elevationRequired\r?$') {
            throw "Validation failed in ${fileName}: missing ElevationRequirement: elevationRequired"
        }
        if ($text -notmatch '(?m)^\s*Silent:\s*/VERYSILENT\b') {
            throw "Validation failed in ${fileName}: missing /VERYSILENT silent switch"
        }
        $dm = [regex]::Match($text, '(?m)^ReleaseDate:\s*(\d{4}-\d{2}-\d{2})\r?$')
        $foundDate = [datetime]::MinValue
        if (-not $dm.Success -or -not [datetime]::TryParseExact($dm.Groups[1].Value, 'yyyy-MM-dd', [System.Globalization.CultureInfo]::InvariantCulture, [System.Globalization.DateTimeStyles]::None, [ref]$foundDate)) {
            throw "Validation failed in ${fileName}: ReleaseDate missing or invalid YYYY-MM-DD calendar date"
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
