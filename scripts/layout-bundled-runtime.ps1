param(
    [Parameter(Mandatory = $true)]
    [string]$ContainerdBinDir,

    [Parameter(Mandatory = $true)]
    [string]$RunhcsBinDir,

    [string]$CniBinDir,

    [string]$OutputDir = "runtime\bin",

    [string]$CniOutputDir = "runtime\cni\bin"
)

$ErrorActionPreference = "Stop"

function Copy-RequiredBinary {
    param(
        [string]$SourceDir,
        [string]$FileName,
        [string]$DestinationDir
    )

    $source = Join-Path $SourceDir $FileName
    if (-not (Test-Path $source)) {
        throw "Missing required binary: $source"
    }

    Copy-Item -Path $source -Destination (Join-Path $DestinationDir $FileName) -Force
}

function Copy-OptionalBinary {
    param(
        [string]$SourceDir,
        [string]$FileName,
        [string]$DestinationDir
    )

    $source = Join-Path $SourceDir $FileName
    if (Test-Path $source) {
        Copy-Item -Path $source -Destination (Join-Path $DestinationDir $FileName) -Force
    }
}

$destination = Resolve-Path "." | ForEach-Object { Join-Path $_ $OutputDir }
New-Item -ItemType Directory -Force -Path $destination | Out-Null

Copy-RequiredBinary -SourceDir $ContainerdBinDir -FileName "containerd.exe" -DestinationDir $destination
Copy-RequiredBinary -SourceDir $ContainerdBinDir -FileName "ctr.exe" -DestinationDir $destination
Copy-RequiredBinary -SourceDir $ContainerdBinDir -FileName "containerd-shim-runhcs-v1.exe" -DestinationDir $destination
Copy-RequiredBinary -SourceDir $RunhcsBinDir -FileName "runhcs.exe" -DestinationDir $destination

Write-Host "Bundled runtime staged at $destination"

if ($CniBinDir) {
    $cniDestination = Resolve-Path "." | ForEach-Object { Join-Path $_ $CniOutputDir }
    New-Item -ItemType Directory -Force -Path $cniDestination | Out-Null

    Copy-RequiredBinary -SourceDir $CniBinDir -FileName "nat.exe" -DestinationDir $cniDestination
    Copy-OptionalBinary -SourceDir $CniBinDir -FileName "sdnbridge.exe" -DestinationDir $cniDestination
    Copy-OptionalBinary -SourceDir $CniBinDir -FileName "sdnoverlay.exe" -DestinationDir $cniDestination
    Copy-OptionalBinary -SourceDir $CniBinDir -FileName "host-local.exe" -DestinationDir $cniDestination

    Write-Host "Bundled CNI plugins staged at $cniDestination"
}
