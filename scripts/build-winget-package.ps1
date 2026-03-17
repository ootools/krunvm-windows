param(
    [string]$Version,

    [string]$Target,

    [string]$Configuration = "release",

    [string]$Architecture = "x64",

    [string]$OutDir = "dist",

    [string]$SourceBinaryName = "krunvm-windows.exe",

    [string]$PortableExecutableName = "krunvm.exe",

    [string]$PortableCommandAlias = "krunvm",

    [string]$PackagePrefix = "krunvm-windows",

    [string]$ContainerdBinDir,

    [string]$RunhcsBinDir,

    [string]$CniBinDir,

    [string]$ReleaseBaseUrl,

    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

function Get-CargoVersion {
    param(
        [string]$ManifestPath
    )

    $manifest = Get-Content $ManifestPath -Raw
    $match = [regex]::Match($manifest, '(?m)^\s*version\s*=\s*"(?<value>[^"]+)"\s*$')
    if (-not $match.Success) {
        throw "Failed to read version from $ManifestPath"
    }

    $match.Groups["value"].Value
}

function Ensure-CleanDirectory {
    param(
        [string]$Path
    )

    if (Test-Path $Path) {
        Remove-Item -Recurse -Force $Path
    }
    New-Item -ItemType Directory -Force -Path $Path | Out-Null
}

function Copy-IfExists {
    param(
        [string]$Source,
        [string]$Destination
    )

    if (Test-Path $Source) {
        Copy-Item -Path $Source -Destination $Destination -Force
    }
}

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$manifestPath = Join-Path $repoRoot "Cargo.toml"
if (-not $Version) {
    $Version = Get-CargoVersion -ManifestPath $manifestPath
}

Push-Location $repoRoot
try {
    if (-not $SkipBuild) {
        $cargoArgs = @("build", "--$Configuration")
        if ($Target) {
            $cargoArgs += @("--target", $Target)
        }
        & cargo @cargoArgs
        if ($LASTEXITCODE -ne 0) {
            throw "cargo $($cargoArgs -join ' ') failed"
        }
    }

    $targetRoot = if ($Target) {
        Join-Path $repoRoot "target\$Target\$Configuration"
    } else {
        Join-Path $repoRoot "target\$Configuration"
    }

    $sourceBinary = Join-Path $targetRoot $SourceBinaryName
    if (-not (Test-Path $sourceBinary)) {
        throw "Built binary not found: $sourceBinary"
    }

    $distRoot = Join-Path $repoRoot $OutDir
    New-Item -ItemType Directory -Force -Path $distRoot | Out-Null

    $packageStem = "$PackagePrefix-$Version-$Architecture"
    $packageRoot = Join-Path $distRoot $packageStem
    $archivePath = Join-Path $distRoot "$packageStem.zip"
    $metadataPath = Join-Path $distRoot "$packageStem-winget.txt"

    Ensure-CleanDirectory -Path $packageRoot
    if (Test-Path $archivePath) {
        Remove-Item -Force $archivePath
    }

    Copy-Item -Path $sourceBinary -Destination (Join-Path $packageRoot $PortableExecutableName)
    Copy-IfExists -Source (Join-Path $repoRoot "README.md") -Destination (Join-Path $packageRoot "README.md")
    Copy-IfExists -Source (Join-Path $repoRoot "README.CN.md") -Destination (Join-Path $packageRoot "README.CN.md")
    Copy-IfExists -Source (Join-Path $repoRoot "LICENSE") -Destination (Join-Path $packageRoot "LICENSE")

    $runtimeReadme = Join-Path $repoRoot "runtime\README.md"
    if (Test-Path $runtimeReadme) {
        $runtimeDocDir = Join-Path $packageRoot "runtime"
        New-Item -ItemType Directory -Force -Path $runtimeDocDir | Out-Null
        Copy-Item -Path $runtimeReadme -Destination (Join-Path $runtimeDocDir "README.md") -Force
    }

    $hasBundledRuntimeInput = $ContainerdBinDir -or $RunhcsBinDir -or $CniBinDir
    if ($hasBundledRuntimeInput) {
        if (-not $ContainerdBinDir -or -not $RunhcsBinDir) {
            throw "Bundling runtime requires both -ContainerdBinDir and -RunhcsBinDir"
        }

        $layoutArgs = @{
            ContainerdBinDir = (Resolve-Path $ContainerdBinDir).Path
            RunhcsBinDir     = (Resolve-Path $RunhcsBinDir).Path
        }
        if ($CniBinDir) {
            $layoutArgs.CniBinDir = (Resolve-Path $CniBinDir).Path
        }

        Push-Location $packageRoot
        try {
            & (Join-Path $repoRoot "scripts\layout-bundled-runtime.ps1") @layoutArgs
            if ($LASTEXITCODE -ne 0) {
                throw "layout-bundled-runtime.ps1 failed"
            }
        } finally {
            Pop-Location
        }
    }

    Compress-Archive -Path (Join-Path $packageRoot "*") -DestinationPath $archivePath -Force
    $sha256 = (Get-FileHash -Path $archivePath -Algorithm SHA256).Hash.ToUpperInvariant()
    $releaseUrl = $null
    if ($ReleaseBaseUrl) {
        $releaseUrl = "{0}/{1}" -f $ReleaseBaseUrl.TrimEnd("/"), [IO.Path]::GetFileName($archivePath)
    }

    $metadata = @(
        "Winget release artifact"
        "Version: $Version"
        "Archive: $archivePath"
        "SHA256: $sha256"
        "Portable executable: $PortableExecutableName"
        "Portable command alias: $PortableCommandAlias"
        "Bundled runtime: $hasBundledRuntimeInput"
        ""
        "Recommended manifest shape:"
        "- InstallerType: zip"
        "- NestedInstallerType: portable"
        "- NestedInstallerFiles.RelativeFilePath: $PortableExecutableName"
        "- NestedInstallerFiles.PortableCommandAlias: $PortableCommandAlias"
        ""
        "Post-install note:"
        "- Users still need to run '$PortableCommandAlias runtime install --start' once if you ship bundled containerd."
    )

    if ($releaseUrl) {
        $metadata += ""
        $metadata += "Release URL: $releaseUrl"
        $metadata += "Suggested next step:"
        $metadata += "- Use wingetcreate against the uploaded release URL, or create manifests manually with the official schema."
    }

    Set-Content -Path $metadataPath -Value $metadata

    Write-Host "Created winget archive: $archivePath"
    Write-Host "SHA256: $sha256"
    if ($releaseUrl) {
        Write-Host "Release URL: $releaseUrl"
    }
    Write-Host "Metadata: $metadataPath"
} finally {
    Pop-Location
}
