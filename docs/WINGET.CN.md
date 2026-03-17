# Winget 打包发布

这个项目当前最合适的 `winget` 发布形态，是一个便携式 ZIP 包，里面放：

- `krunvm.exe`
- `runtime/bin/*`，内置 `containerd`、`ctr`、`runhcs` 和 shim
- `runtime/cni/bin/*`，可选内置 Windows CNI 插件

这样做的原因很直接：程序本身已经支持按相对路径自动发现这些运行时文件，所以 `winget` 安装后只要目录结构保留下来，`krunvm.exe` 就能直接找到内置 runtime。

## 推荐的发布方式

第一版建议先走 portable ZIP：

- 压缩包类型：`zip`
- 嵌套安装器类型：`portable`
- 命令别名：`krunvm`
- 压缩包内的可执行文件路径：`krunvm.exe`

这是当前最省事的方式，因为项目还没有单独做 MSI 或 EXE 安装器，暂时不会在安装阶段自动注册 `containerd` Windows 服务。

## 生成发布包

只打主程序：

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-winget-package.ps1
```

把 runtime 和 CNI 也一起内置进去：

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-winget-package.ps1 `
  -ContainerdBinDir C:\downloads\containerd\bin `
  -RunhcsBinDir C:\downloads\runhcs `
  -CniBinDir C:\downloads\windows-cni\bin `
  -ReleaseBaseUrl https://github.com/<owner>/<repo>/releases/download/v0.1.0
```

脚本会生成：

- `dist/<name>.zip`
- ZIP 的 SHA256
- `dist/<name>-winget.txt`，里面有提交 manifest 时需要的关键信息

## 生成 Winget Manifest

把 ZIP 上传到 GitHub Release 之后，可以直接在本地生成三份 manifest：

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

脚本会生成：

- `<PackageIdentifier>.yaml`
- `<PackageIdentifier>.locale.en-US.yaml`
- `<PackageIdentifier>.installer.yaml`

输出目录会按 `winget-pkgs` 的提交结构组织，比如：

- `dist/winget-manifests/k/Jry/krunvm/0.1.0/`

## 发布到 GitHub Release

1. 打一个版本标签，比如 `v0.1.0`。
2. 把生成的 ZIP 上传到 GitHub Release 附件。
3. 保持下载地址稳定，因为 `winget` manifest 会直接引用这个地址。

## 生成并提交 Manifest

有两种常见方式：

1. 用 `wingetcreate` 基于发布 URL 生成 manifest。
2. 按官方 schema 手写 manifest，然后提交到 `microsoft/winget-pkgs`。

对这个项目来说，最关键的安装器字段是：

- `InstallerType: zip`
- `NestedInstallerType: portable`
- `NestedInstallerFiles[].RelativeFilePath: krunvm.exe`
- `NestedInstallerFiles[].PortableCommandAlias: krunvm`

如果本机装了对应工具，提交前可以先做一次本地校验：

```powershell
winget validate dist\winget-manifests\k\Jry\krunvm\0.1.0
```

## 安装后的额外一步

如果 ZIP 里已经内置了 `containerd`，用户在 `winget install` 之后仍然需要执行一次：

```powershell
krunvm runtime install --start
```

如果你希望用户安装完就自动注册并启动服务，那下一步就该做真正的安装器，比如 MSI 或自定义 EXE 安装包，再把那个安装器提交到 `winget`。

## 提交前建议检查

- ZIP 能通过稳定的 HTTPS 地址下载。
- Manifest 里的 SHA256 和上传后的文件一致。
- 随包分发的第三方二进制满足各自许可证要求。
- 在干净的 Windows 主机上能完成安装和启动，宿主机前提仍然是已启用 Windows Containers / Hyper-V。
- 安装后执行 `krunvm doctor` 能看到内置 runtime 路径。

## 参考链接

- Windows Package Manager manifest 文档: https://learn.microsoft.com/windows/package-manager/package/manifest
- Windows Package Manager 提交仓库: https://github.com/microsoft/winget-pkgs
- WingetCreate: https://github.com/microsoft/winget-create
