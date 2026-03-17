# krunvm-windows

[Winget Guide](docs/WINGET.md) | [中文发布说明](docs/WINGET.CN.md)

[简体中文](README.CN.md)

A Rust-based Windows prototype of a `krunvm`-style virtual machine manager.
The control plane is implemented in Rust, image and task orchestration go through `containerd`,
and the default runtime is `io.containerd.runhcs.v1` from `hcsshim`.

This version focuses on delivering a buildable, extensible MVP with a clear command surface,
so we can keep filling in the remaining Hyper-V isolated container and OCI bundle details.

## Features

- `krunvm`-style CLI: `create`, `start`, `run`, `stop`, `delete`, `list`, `attach`, `exec`, `logs`, `ps`, `changevm`, `config`, `runtime`, `inspect`, `doctor`
- Persistent local VM metadata, stored under `%LOCALAPPDATA%\krunvm-windows` by default
- Pulls OCI images and creates tasks through `ctr`
- Uses `io.containerd.runhcs.v1` as the default runtime
- Supports bundling `containerd`/`ctr`/`runhcs` at packaging time and auto-prefers `runtime/bin`
- Supports bundled Windows CNI plugins under `runtime/cni/bin`
- Supports native HNS/CNI networking through Microsoft's Windows CNI plugins (`nat` by default); in `auto` mode, `--port` prefers CNI and falls back to the legacy user-space forwarder only when plugins are unavailable
- Generates a local `bundles/<name>/config.json` manifest before boot so CPU, memory, process, and runtime details are preserved for future OCI bundle work

## Architecture

```text
Rust CLI
  |- clap: command-line parsing
  |- state: persistent local VM metadata
  |- controller: orchestration for create/start/stop/delete and related commands
  \- engine: invokes ctr/containerd and pins the hcsshim runtime
                          \- io.containerd.runhcs.v1 -> runhcs/hcsshim
```

## Runtime Dependencies

There are two ways to provide the underlying runtime components:

- Recommended: package `containerd.exe`, `ctr.exe`, `runhcs.exe`, and `containerd-shim-runhcs-v1.exe` into `runtime/bin`; the program will auto-prefer the bundled runtime
- For native HNS/CNI networking, also package `nat.exe` into `runtime/cni/bin` or point `--cni-bin-dir` at a Windows CNI plugin directory
- Compatible fallback: put the runtime executables on `PATH`

It is recommended to run this on Windows Server or a Windows host with Hyper-V / Windows Containers enabled.

## Build

```powershell
cargo build
```

## Packaging For Winget

For a `winget` release, the recommended first step is a portable ZIP that bundles `krunvm.exe` and, optionally, `runtime/bin` plus `runtime/cni/bin`.

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-winget-package.ps1 `
  -ContainerdBinDir C:\downloads\containerd\bin `
  -RunhcsBinDir C:\downloads\runhcs `
  -CniBinDir C:\downloads\windows-cni\bin
```

Then generate `winget` manifests from the uploaded release URL:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\generate-winget-manifests.ps1 `
  -PackageIdentifier Jry.krunvm `
  -Publisher Jry `
  -PackageName krunvm `
  -InstallerUrl https://github.com/<owner>/<repo>/releases/download/v0.1.0/krunvm-windows-0.1.0-x64.zip `
  -ArchivePath dist\krunvm-windows-0.1.0-x64.zip
```

Those scripts create the release ZIP, SHA256 metadata, and `winget` YAML files under `dist/`. See [docs/WINGET.md](/c:/Users/Jry/Documents/krunvm-windows/docs/WINGET.md) for the full release flow.

## Command Examples

The examples below use Ubuntu images to illustrate the CLI shape. If `nat.exe` is available, `--port` uses native HNS/CNI publishing; otherwise `auto` mode falls back to the legacy user-space forwarder.

Pull an image and create a VM definition:

```powershell
cargo run -- create docker.io/library/ubuntu:22.04 `
  --name ubuntu-dev `
  --cpus 2 `
  --memory-mib 2048 `
  --env RUST_LOG=debug `
  --entrypoint /bin/sh `
  -lc "echo hello"
```

Start an already saved VM:

```powershell
cargo run -- start ubuntu-dev
```

Temporarily override resources and command on boot:

```powershell
cargo run -- start ubuntu-dev --cpus 4 --mem 4096 -- /bin/sh -lc hostname
```

Create and run in one step:

```powershell
cargo run -- run docker.io/library/ubuntu:22.04 `
  --name ubuntu-once `
  --port 8080:80 `
  --port 127.0.0.1:8443:443 `
  --entrypoint /bin/sh `
  -lc "uname -a"
```

Force native HNS/CNI networking even when no ports are published:

```powershell
cargo run -- --network-mode cni `
  --cni-bin-dir C:\downloads\windows-cni\bin `
  run docker.io/library/ubuntu:22.04 `
  --name ubuntu-cni `
  --entrypoint /bin/sh `
  -lc "hostname -I || ip addr"
```

Stop and delete:

```powershell
cargo run -- stop ubuntu-dev
cargo run -- delete ubuntu-dev
```

Inspect state:

```powershell
cargo run -- list
cargo run -- inspect ubuntu-dev --json
cargo run -- ps ubuntu-dev
cargo run -- doctor
```

Attach to the main process console of a running VM:

```powershell
cargo run -- attach ubuntu-dev
```

Run a command inside a running VM:

```powershell
cargo run -- exec ubuntu-dev -- /bin/sh -lc env
```

Read main task logs:

```powershell
cargo run -- logs ubuntu-dev
cargo run -- logs ubuntu-dev --tail 100
cargo run -- logs -f ubuntu-dev
```

Change resources that take effect on the next boot:

```powershell
cargo run -- changevm ubuntu-dev --cpus 4 --memory-mib 4096 --port 8080:80 --volume C:\data:/data
```

Set global default resources:

```powershell
cargo run -- config --cpus 4 --mem 4096
```

Install and start the bundled containerd service:

```powershell
cargo run -- runtime install --start
cargo run -- runtime status
```

Stage extracted upstream binaries into `runtime/bin`:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\layout-bundled-runtime.ps1 `
  -ContainerdBinDir C:\downloads\containerd\bin `
  -RunhcsBinDir C:\downloads\runhcs `
  -CniBinDir C:\downloads\windows-cni\bin
```

## Global Flags

- `--namespace`: containerd namespace, default `krunvm`
- `--ctr`: path to the `ctr` executable, default `ctr`
- `--network-mode`: `auto`, `user`, or `cni`; default `auto`
  `auto` uses native CNI when `--port` is present and a plugin is available, `user` forces the legacy user-space forwarder, and `cni` always attaches the native HNS/CNI endpoint
- `--cni-bin-dir`: override the Windows CNI plugin directory
- `--cni-plugin`: native network plugin to execute, default `nat`
- `--cni-network-name`: HNS/CNI network name, default `krunvmnat`
- `--cni-subnet`: subnet used when creating the native CNI network, default `192.168.200.0/24`
- `--cni-gateway`: gateway used for the native CNI network, default `192.168.200.1`
- `--runtime`: containerd runtime, default `io.containerd.runhcs.v1`
- `--snapshotter`: default `windows`
- `--state-root`: override the state directory
- `--runtime-root`: override the bundled runtime lookup directory
- `--containerd-service-name`: name for the bundled containerd Windows service, default `krunvm-containerd`

You can also configure them through environment variables:

- `KRUNVM_NAMESPACE`
- `KRUNVM_CTR`
- `KRUNVM_NETWORK_MODE`
- `KRUNVM_CNI_BIN_DIR`
- `KRUNVM_CNI_PLUGIN`
- `KRUNVM_CNI_NETWORK_NAME`
- `KRUNVM_CNI_SUBNET`
- `KRUNVM_CNI_GATEWAY`
- `KRUNVM_RUNTIME`
- `KRUNVM_SNAPSHOTTER`
- `KRUNVM_STATE_ROOT`
- `KRUNVM_HOME`

## Compatibility Notes

- Command semantics are kept as close as practical to `krunvm`'s VM lifecycle model
- `create` only writes the local definition and ensures the image is available; it does not boot immediately
- `start` uses `ctr run` from the stored definition and supports temporary overrides for `--cpus`, `--mem`, and the boot command
- If native CNI plugins are available, `start`/`run` can attach an HNS endpoint and publish `--port` through CNI; otherwise `auto` mode falls back to the legacy port-forwarding subprocess
- `stop` cleans up both the containerd task and the container
- `stop`/`delete` also clean up native CNI endpoints or the legacy port-forwarding subprocess
- `delete` removes both local state and the generated bundle manifest
- `attach` connects to the running main process via `ctr tasks attach`
- `exec` runs extra processes inside a running VM via `ctr tasks exec`
- `logs` uses `ctr run --log-uri` to capture the main task stdout and stderr into `bundles/<name>/console.log`, with support for `--tail` and `-f`/`--follow`
- `ps` lists processes inside a running VM via `ctr tasks ps`
- `changevm` can modify CPU / memory / environment / command / volumes / ports, and can also rename a stopped VM
- `config` sets the default CPU / memory used for newly created VMs
- `runtime install/start/stop/status/uninstall` can register the bundled `containerd` as a Windows service and manage its lifecycle

## Current Limitations

- This version orchestrates runtime behavior through the `ctr` CLI instead of binding directly to containerd gRPC or the hcsshim Go API
- `bundles/<name>/config.json` is currently a manifest artifact and is not yet passed directly into `runhcs create --bundle`
- Native HNS/CNI currently attaches an additional endpoint to the container namespace after `ctr run`; fully replacing the default runtime network path will require direct OCI bundle / `runhcs` startup integration
- When `auto` mode falls back to the legacy user-space forwarder, guest IP detection still depends on `ctr tasks exec ... ipconfig`, so the image must be able to run `ipconfig` or `cmd.exe /c ipconfig`
- Upstream `krunvm` DNS semantics and image inspect/buildah-related workflows are not implemented yet
- `attach`, `exec`, and `ps` are still thin wrappers around `ctr tasks attach/exec/ps` and do not yet provide a higher-level shell UX
- `logs` currently only covers the main task stdout/stderr and does not include separate session logs for `exec`
- Bundled runtime still depends on host support for Windows Containers / Hyper-V; it removes the manual runtime installation step, not the host prerequisites
- `--volume` currently parses `host:guest[:ro|rw]`, which fits Linux-style guest paths better; if the guest also uses Windows paths, parsing needs to be extended further
- TTY attach, snapshot export, and automatic garbage collection are not implemented yet

## Suggested Next Steps

If we want to evolve this into a more complete Windows replacement for `krunvm`, the next steps are:

1. Switch from shelling out to `ctr` to using containerd gRPC directly
2. Expand the local `config.json` into a full OCI bundle and support direct `runhcs create/start`
3. Add HNS / CNI network orchestration to close the remaining gap around `--port`
4. Add richer `exec`, serial/console attach, event streaming, and log collection
5. Add integration tests on Windows environments with Hyper-V / Containers enabled to validate the full image boot path
