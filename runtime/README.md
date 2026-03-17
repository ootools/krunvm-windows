# Bundled Runtime Layout

Place these binaries in `runtime/bin/` when building a distributable package:

- `containerd.exe`
- `ctr.exe`
- `containerd-shim-runhcs-v1.exe`
- `runhcs.exe`

For native HNS/CNI networking, also place Windows CNI plugins in `runtime/cni/bin/`:

- `nat.exe`
- `sdnbridge.exe` (optional)
- `sdnoverlay.exe` (optional)
- `host-local.exe` (optional, only needed for custom IPAM flows)

The `krunvm-windows` binary will automatically prefer `runtime/bin/` over `PATH`.
If present, it will also auto-discover `runtime/cni/bin/` for native CNI networking.
