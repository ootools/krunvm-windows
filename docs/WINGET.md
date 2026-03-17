# Winget Packaging

The smoothest path for this project is a portable ZIP release that contains:

- `krunvm.exe`
- `runtime/bin/*` for bundled `containerd`, `ctr`, `runhcs`, and the shim
- `runtime/cni/bin/*` for optional Windows CNI plugins

That layout matches the runtime auto-discovery already implemented in the binary, so `krunvm.exe` can find the bundled tools next to itself after `winget` installs the package.

## Recommended Release Shape

Use a portable archive for the first `winget` submission:

- archive type: `zip`
- nested installer type: `portable`
- portable alias: `krunvm`
- nested installer path inside the archive: `krunvm.exe`

This is the least invasive option because the current project does not yet ship an MSI or EXE installer that registers the bundled `containerd` service automatically.

## Build The Release Archive

Build a release ZIP with the main binary only:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-winget-package.ps1
```

Build a self-contained ZIP with bundled runtime and CNI plugins:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-winget-package.ps1 `
  -ContainerdBinDir C:\downloads\containerd\bin `
  -RunhcsBinDir C:\downloads\runhcs `
  -CniBinDir C:\downloads\windows-cni\bin `
  -ReleaseBaseUrl https://github.com/<owner>/<repo>/releases/download/v0.1.0
```

The script writes:

- `dist/<name>.zip`
- a SHA256 hash
- `dist/<name>-winget.txt` with the key values you will need for the manifest

## Generate The Winget Manifests

After you upload the ZIP to GitHub Releases, generate the three manifest files locally:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\generate-winget-manifests.ps1 `
  -PackageIdentifier Jry.krunvm `
  -Publisher Jry `
  -PackageName krunvm `
  -InstallerUrl https://github.com/<owner>/<repo>/releases/download/v0.1.0/krunvm-windows-0.1.0-x64.zip `
  -ArchivePath dist\krunvm-windows-0.1.0-x64.zip `
  -PublisherUrl https://github.com/<owner>/<repo> `
  -PackageUrl https://github.com/<owner>/<repo> `
  -LicenseUrl https://github.com/<owner>/<repo>/blob/main/LICENSE `
  -Moniker krunvm `
  -Tags krunvm,containerd,hcsshim,hyper-v
```

The script creates:

- `<PackageIdentifier>.yaml`
- `<PackageIdentifier>.locale.en-US.yaml`
- `<PackageIdentifier>.installer.yaml`

They are placed under a `winget-pkgs`-compatible path such as:

- `dist/winget-manifests/k/Jry/krunvm/0.1.0/`

## Publish To GitHub Releases

1. Tag a release such as `v0.1.0`.
2. Upload the generated ZIP to the GitHub release assets.
3. Keep the URL stable, because the `winget` manifest points at that exact file.

## Create And Submit The Manifest

Use one of these two approaches:

1. Use `wingetcreate` against the uploaded release URL.
2. Write the manifests manually with the official `winget` schema and submit them to `microsoft/winget-pkgs`.

For this project, the important installer fields are:

- `InstallerType: zip`
- `NestedInstallerType: portable`
- `NestedInstallerFiles[].RelativeFilePath: krunvm.exe`
- `NestedInstallerFiles[].PortableCommandAlias: krunvm`

Before opening the PR, run a local validation pass if you have the client tools installed:

```powershell
winget validate dist\winget-manifests\k\Jry\krunvm\0.1.0
```

## Post-Install Behavior

If the package includes bundled `containerd`, users still need a one-time setup step after `winget install`:

```powershell
krunvm runtime install --start
```

If you want `winget install` to also register and start the service automatically, the next step is to build a real installer package, usually MSI or an EXE bootstrapper, and publish that installer instead of a portable ZIP.

## Things To Verify Before Submission

- The ZIP is downloadable over HTTPS from a stable publisher-controlled URL.
- The SHA256 in the manifest matches the uploaded asset.
- The bundled third-party binaries are redistributable under their licenses.
- The package works on a clean Windows host with Windows Containers / Hyper-V prerequisites enabled.
- `krunvm doctor` shows the bundled runtime paths after installation.

## References

- Windows Package Manager manifest docs: https://learn.microsoft.com/windows/package-manager/package/manifest
- Windows Package Manager submission repo: https://github.com/microsoft/winget-pkgs
- WingetCreate: https://github.com/microsoft/winget-create
