param(
    [Parameter(Mandatory = $true)]
    [string]$PackageIdentifier,

    [Parameter(Mandatory = $true)]
    [string]$Publisher,

    [Parameter(Mandatory = $true)]
    [string]$PackageName,

    [Parameter(Mandatory = $true)]
    [string]$InstallerUrl,

    [string]$PackageVersion,

    [string]$PackageLocale = "en-US",

    [string]$Architecture = "x64",

    [string]$Moniker,

    [string]$PublisherUrl,

    [string]$PublisherSupportUrl,

    [string]$PackageUrl,

    [string]$License,

    [string]$LicenseUrl,

    [string]$ShortDescription,

    [string]$Description,

    [string[]]$Tags,

    [string]$InstallerSha256,

    [string]$ArchivePath,

    [string]$RelativeFilePath = "krunvm.exe",

    [string]$PortableCommandAlias = "krunvm",

    [string]$ManifestVersion = "1.6.0",

    [string]$MinimumOSVersion = "10.0.17763.0",

    [string]$OutputDir = "dist\winget-manifests"
)

$ErrorActionPreference = "Stop"

function Get-CargoField {
    param(
        [string]$ManifestPath,
        [string]$Name
    )

    $manifest = Get-Content $ManifestPath -Raw
    $match = [regex]::Match(
        $manifest,
        "(?m)^\s*" + [regex]::Escape($Name) + '\s*=\s*"(?<value>[^"]*)"\s*$'
    )
    if ($match.Success) {
        return $match.Groups["value"].Value
    }

    $null
}

function Quote-Yaml {
    param(
        [AllowNull()]
        [string]$Value
    )

    if ($null -eq $Value) {
        return '""'
    }

    '"' + ($Value -replace '\\', '\\' -replace '"', '\"') + '"'
}

function Add-OptionalField {
    param(
        [System.Collections.Generic.List[string]]$Lines,
        [string]$Name,
        [string]$Value
    )

    if (-not [string]::IsNullOrWhiteSpace($Value)) {
        $Lines.Add("{0}: {1}" -f $Name, (Quote-Yaml $Value))
    }
}

function Add-OptionalArray {
    param(
        [System.Collections.Generic.List[string]]$Lines,
        [string]$Name,
        [string[]]$Values
    )

    $filtered = @($Values | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    if ($filtered.Count -eq 0) {
        return
    }

    $Lines.Add("${Name}:")
    foreach ($value in $filtered) {
        $Lines.Add("- " + (Quote-Yaml $value))
    }
}

function Get-ManifestOutputPath {
    param(
        [string]$BaseDir,
        [string]$Identifier,
        [string]$Version
    )

    $segments = $Identifier.Split(".")
    $first = $Identifier.Substring(0, 1).ToLowerInvariant()
    $path = Join-Path $BaseDir $first
    foreach ($segment in $segments) {
        $path = Join-Path $path $segment
    }
    Join-Path $path $Version
}

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$cargoManifest = Join-Path $repoRoot "Cargo.toml"

if (-not $PackageVersion) {
    $PackageVersion = Get-CargoField -ManifestPath $cargoManifest -Name "version"
}

if (-not $License) {
    $License = Get-CargoField -ManifestPath $cargoManifest -Name "license"
}

if (-not $ShortDescription) {
    $ShortDescription = Get-CargoField -ManifestPath $cargoManifest -Name "description"
}

if (-not $PackageVersion) {
    throw "PackageVersion is required and could not be inferred from Cargo.toml"
}

if (-not $License) {
    $License = "Proprietary"
}

if (-not $ShortDescription) {
    $ShortDescription = $PackageName
}

$resolvedArchivePath = $null
if ($ArchivePath) {
    $resolvedArchivePath = (Resolve-Path $ArchivePath).Path
}

if (-not $InstallerSha256) {
    if (-not $resolvedArchivePath) {
        throw "InstallerSha256 or ArchivePath is required"
    }
    $InstallerSha256 = (Get-FileHash -Path $resolvedArchivePath -Algorithm SHA256).Hash.ToUpperInvariant()
}

$manifestRoot = Get-ManifestOutputPath -BaseDir (Join-Path $repoRoot $OutputDir) -Identifier $PackageIdentifier -Version $PackageVersion
New-Item -ItemType Directory -Force -Path $manifestRoot | Out-Null

$versionFile = Join-Path $manifestRoot "$PackageIdentifier.yaml"
$defaultLocaleFile = Join-Path $manifestRoot "$PackageIdentifier.locale.$PackageLocale.yaml"
$installerFile = Join-Path $manifestRoot "$PackageIdentifier.installer.yaml"

$versionLines = [System.Collections.Generic.List[string]]::new()
$versionLines.Add("# yaml-language-server: `$schema=https://aka.ms/winget-manifest.version.$ManifestVersion.schema.json")
$versionLines.Add("")
$versionLines.Add("PackageIdentifier: " + (Quote-Yaml $PackageIdentifier))
$versionLines.Add("PackageVersion: " + (Quote-Yaml $PackageVersion))
$versionLines.Add("DefaultLocale: " + (Quote-Yaml $PackageLocale))
$versionLines.Add("ManifestType: " + (Quote-Yaml "version"))
$versionLines.Add("ManifestVersion: " + (Quote-Yaml $ManifestVersion))

$localeLines = [System.Collections.Generic.List[string]]::new()
$localeLines.Add("# yaml-language-server: `$schema=https://aka.ms/winget-manifest.defaultLocale.$ManifestVersion.schema.json")
$localeLines.Add("")
$localeLines.Add("PackageIdentifier: " + (Quote-Yaml $PackageIdentifier))
$localeLines.Add("PackageVersion: " + (Quote-Yaml $PackageVersion))
$localeLines.Add("PackageLocale: " + (Quote-Yaml $PackageLocale))
$localeLines.Add("Publisher: " + (Quote-Yaml $Publisher))
$localeLines.Add("PackageName: " + (Quote-Yaml $PackageName))
$localeLines.Add("License: " + (Quote-Yaml $License))
$localeLines.Add("ShortDescription: " + (Quote-Yaml $ShortDescription))
Add-OptionalField -Lines $localeLines -Name "PublisherUrl" -Value $PublisherUrl
Add-OptionalField -Lines $localeLines -Name "PublisherSupportUrl" -Value $PublisherSupportUrl
Add-OptionalField -Lines $localeLines -Name "PackageUrl" -Value $PackageUrl
Add-OptionalField -Lines $localeLines -Name "LicenseUrl" -Value $LicenseUrl
Add-OptionalField -Lines $localeLines -Name "Moniker" -Value $Moniker
Add-OptionalField -Lines $localeLines -Name "Description" -Value $Description
Add-OptionalArray -Lines $localeLines -Name "Tags" -Values $Tags
$localeLines.Add("ManifestType: " + (Quote-Yaml "defaultLocale"))
$localeLines.Add("ManifestVersion: " + (Quote-Yaml $ManifestVersion))

$installerLines = [System.Collections.Generic.List[string]]::new()
$installerLines.Add("# yaml-language-server: `$schema=https://aka.ms/winget-manifest.installer.$ManifestVersion.schema.json")
$installerLines.Add("")
$installerLines.Add("PackageIdentifier: " + (Quote-Yaml $PackageIdentifier))
$installerLines.Add("PackageVersion: " + (Quote-Yaml $PackageVersion))
$installerLines.Add("MinimumOSVersion: " + (Quote-Yaml $MinimumOSVersion))
$installerLines.Add("InstallerType: " + (Quote-Yaml "zip"))
$installerLines.Add("NestedInstallerType: " + (Quote-Yaml "portable"))
$installerLines.Add("NestedInstallerFiles:")
$installerLines.Add("- RelativeFilePath: " + (Quote-Yaml $RelativeFilePath))
$installerLines.Add("  PortableCommandAlias: " + (Quote-Yaml $PortableCommandAlias))
$installerLines.Add("Installers:")
$installerLines.Add("- Architecture: " + (Quote-Yaml $Architecture))
$installerLines.Add("  InstallerUrl: " + (Quote-Yaml $InstallerUrl))
$installerLines.Add("  InstallerSha256: " + $InstallerSha256)
$installerLines.Add("ManifestType: " + (Quote-Yaml "installer"))
$installerLines.Add("ManifestVersion: " + (Quote-Yaml $ManifestVersion))

Set-Content -Path $versionFile -Value $versionLines -Encoding utf8
Set-Content -Path $defaultLocaleFile -Value $localeLines -Encoding utf8
Set-Content -Path $installerFile -Value $installerLines -Encoding utf8

Write-Host "Generated manifests under $manifestRoot"
Write-Host "- $versionFile"
Write-Host "- $defaultLocaleFile"
Write-Host "- $installerFile"
