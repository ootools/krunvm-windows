# krunvm-windows

[Winget Guide](docs/WINGET.md) | [中文发布说明](docs/WINGET.CN.md)

[English](README.md)

一个用 Rust 实现、面向 Windows 的 `krunvm` 风格虚拟机管理程序原型。  
控制层使用 Rust，镜像与任务编排走 `containerd`，运行时默认使用 `hcsshim` 提供的 `io.containerd.runhcs.v1`。

这版实现的目标是先把一个可编译、可扩展、命令面清晰的 MVP 搭起来，方便后续继续补全对 Hyper-V 隔离容器和 OCI bundle 的细节支持。

## 特性

- `krunvm` 风格 CLI：`create`、`start`、`run`、`stop`、`delete`、`list`、`attach`、`exec`、`logs`、`ps`、`changevm`、`config`、`runtime`、`inspect`、`doctor`
- 本地持久化 VM 元数据，状态默认保存在 `%LOCALAPPDATA%\krunvm-windows`
- 通过 `ctr` 拉取 OCI 镜像并创建任务
- 默认运行时为 `io.containerd.runhcs.v1`
- 支持打包时内置 `containerd/ctr/runhcs`，程序会自动优先发现 `runtime/bin`
- 支持把 Windows CNI 插件打包到 `runtime/cni/bin`
- 支持通过微软 Windows CNI 插件走原生 HNS/CNI 网络（默认插件 `nat`）；在 `auto` 模式下，`--port` 会优先走 CNI，只有缺少插件时才回退到旧的用户态端口转发
- 启动前会在本地生成一个 `bundles/<name>/config.json` 清单，保留 CPU、内存、进程和运行时信息，方便继续往 OCI bundle 方向演进

## 当前架构

```text
Rust CLI
  ├─ clap: 命令行解析
  ├─ state: 本地 VM 元数据持久化
  ├─ controller: create/start/stop/delete 等命令编排
  └─ engine: 调用 ctr/containerd，并约定 hcsshim runtime
                           └─ io.containerd.runhcs.v1 -> runhcs/hcsshim
```

## 依赖

运行时有两种方式准备底层组件：

- 推荐方式：把 `containerd.exe`、`ctr.exe`、`runhcs.exe`、`containerd-shim-runhcs-v1.exe` 打包到 `runtime/bin`，程序会自动优先使用内置 runtime
- 如果要启用原生 HNS/CNI 网络，再把 `nat.exe` 放到 `runtime/cni/bin`，或者通过 `--cni-bin-dir` 指向 Windows CNI 插件目录
- 兼容方式：把这些运行时组件放到 `PATH` 中

建议在 Windows Server 或带 Hyper-V / Windows Containers 能力的 Windows 环境中使用。

## 构建

```powershell
cargo build
```

## 命令示例

下面的示例改成了 Ubuntu 镜像来展示 CLI 形态。如果系统上能找到 `nat.exe`，`--port` 会直接走原生 HNS/CNI 发布；否则 `auto` 模式会回退到旧的用户态转发。

拉取并创建一个 VM 定义：

```powershell
cargo run -- create docker.io/library/ubuntu:22.04 `
  --name ubuntu-dev `
  --cpus 2 `
  --memory-mib 2048 `
  --env RUST_LOG=debug `
  --entrypoint /bin/sh `
  -lc "echo hello"
```

启动一个已经保存的 VM：

```powershell
cargo run -- start ubuntu-dev
```

临时覆盖启动资源和命令：

```powershell
cargo run -- start ubuntu-dev --cpus 4 --mem 4096 -- /bin/sh -lc hostname
```

一步创建并运行：

```powershell
cargo run -- run docker.io/library/ubuntu:22.04 `
  --name ubuntu-once `
  --port 8080:80 `
  --port 127.0.0.1:8443:443 `
  --entrypoint /bin/sh `
  -lc "uname -a"
```

即使没有发布端口，也强制走原生 HNS/CNI 网络：

```powershell
cargo run -- --network-mode cni `
  --cni-bin-dir C:\downloads\windows-cni\bin `
  run docker.io/library/ubuntu:22.04 `
  --name ubuntu-cni `
  --entrypoint /bin/sh `
  -lc "hostname -I || ip addr"
```

停止与删除：

```powershell
cargo run -- stop ubuntu-dev
cargo run -- delete ubuntu-dev
```

查看状态：

```powershell
cargo run -- list
cargo run -- inspect ubuntu-dev --json
cargo run -- ps ubuntu-dev
cargo run -- doctor
```

附着到正在运行的主进程控制台：

```powershell
cargo run -- attach ubuntu-dev
```

在已运行的 VM 里执行命令：

```powershell
cargo run -- exec ubuntu-dev -- /bin/sh -lc env
```

查看主任务日志：

```powershell
cargo run -- logs ubuntu-dev
cargo run -- logs ubuntu-dev --tail 100
cargo run -- logs -f ubuntu-dev
```

调整下次启动时生效的资源配置：

```powershell
cargo run -- changevm ubuntu-dev --cpus 4 --memory-mib 4096 --port 8080:80 --volume C:\data:/data
```

设置全局默认资源：

```powershell
cargo run -- config --cpus 4 --mem 4096
```

安装并启动随包内置的 containerd 服务：

```powershell
cargo run -- runtime install --start
cargo run -- runtime status
```

把已解压的官方二进制收进 `runtime/bin`：

```powershell
powershell -ExecutionPolicy Bypass -File scripts\layout-bundled-runtime.ps1 `
  -ContainerdBinDir C:\downloads\containerd\bin `
  -RunhcsBinDir C:\downloads\runhcs `
  -CniBinDir C:\downloads\windows-cni\bin
```

## 全局参数

- `--namespace`：containerd namespace，默认 `krunvm`
- `--ctr`：`ctr` 可执行文件路径，默认 `ctr`
- `--network-mode`：`auto`、`user` 或 `cni`，默认 `auto`
  `auto` 会在存在 `--port` 且找到插件时优先使用原生 CNI，`user` 会强制使用旧的用户态转发器，`cni` 则总是尝试挂载原生 HNS/CNI endpoint
- `--cni-bin-dir`：覆盖 Windows CNI 插件目录
- `--cni-plugin`：要执行的原生网络插件，默认 `nat`
- `--cni-network-name`：HNS/CNI 网络名，默认 `krunvmnat`
- `--cni-subnet`：创建原生 CNI 网络时使用的子网，默认 `192.168.200.0/24`
- `--cni-gateway`：原生 CNI 网络使用的网关，默认 `192.168.200.1`
- `--runtime`：containerd runtime，默认 `io.containerd.runhcs.v1`
- `--snapshotter`：默认 `windows`
- `--state-root`：自定义状态目录
- `--runtime-root`：自定义 bundled runtime 查找目录
- `--containerd-service-name`：内置 containerd 服务名，默认 `krunvm-containerd`

也可以通过环境变量配置：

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

## 已实现的兼容策略

- 命令语义尽量贴近 `krunvm` 的 VM 生命周期管理方式
- `create` 只写入本地定义并确保镜像可用，不立即启动
- `start` 根据本地定义调用 `ctr run`，并支持临时覆盖 `--cpus`、`--mem` 和启动命令
- 如果能找到原生 CNI 插件，`start/run` 可以给容器 namespace 挂上 HNS endpoint，并通过 CNI 发布 `--port`；否则 `auto` 模式会回退到旧的本地端口转发子进程
- `stop` 会清理 containerd task 和 container
- `stop/delete` 也会一起清理原生 CNI endpoint 或旧的端口转发子进程
- `delete` 会删除本地状态和 bundle 清单
- `attach` 通过 `ctr tasks attach` 连接到正在运行的主进程
- `exec` 通过 `ctr tasks exec` 在运行中的 VM 里执行额外进程
- `logs` 通过 `ctr run --log-uri` 把主任务标准输出和标准错误落盘到 `bundles/<name>/console.log`，支持 `--tail` 和 `-f/--follow`
- `ps` 通过 `ctr tasks ps` 查看运行中的 VM 进程
- `changevm` 支持修改 CPU / 内存 / 环境变量 / 命令 / 卷 / 端口，也支持在停机状态下重命名 VM
- `config` 支持设置新建 VM 的默认 CPU / 内存
- `runtime install/start/stop/status/uninstall` 支持把打包内置的 containerd 注册成 Windows 服务并管理生命周期

## 当前限制

- 这版通过 `ctr` 命令编排运行时，而不是直接绑定 containerd gRPC 或 hcsshim Go API
- `bundles/<name>/config.json` 目前是清单用途，还没有直接作为 `runhcs create --bundle` 的输入
- 当前原生 HNS/CNI 方案是在 `ctr run` 之后，给容器现有 namespace 追加一个 endpoint；如果想彻底替换默认网络路径，还需要继续往直接走 OCI bundle / `runhcs` 启动推进
- 当 `auto` 模式回退到旧的用户态转发时，guest IP 仍然依赖 `ctr tasks exec ... ipconfig` 自动探测，因此要求镜像里可执行 `ipconfig` 或 `cmd.exe /c ipconfig`
- 目前还没有补上上游 `krunvm` 的 DNS 配置语义和 image inspect/buildah 相关工作流
- `attach`、`exec` 和 `ps` 目前是对 `ctr tasks attach/exec/ps` 的直接包装，还没有更高层的 shell 语义
- `logs` 目前只覆盖 VM 主任务的标准输出/标准错误，不包含 `exec` 子进程单独会话日志
- 内置 runtime 仍然依赖 Windows Containers / Hyper-V 等宿主能力，减少的是用户手工安装 runtime 的步骤，不是绕过系统前置条件
- `--volume` 当前按 `host:guest[:ro|rw]` 解析，更适合 Linux 风格 guest 路径；如果 guest 也使用 Windows 路径，需要进一步扩展解析规则
- 尚未实现 TTY attach、快照导出、自动回收等高级能力

## 后续建议

如果要把这个项目继续做成更完整的 Windows `krunvm` 替代品，建议按下面顺序推进：

1. 接入 containerd gRPC，替换对 `ctr` 的 shell 调用
2. 把本地 `config.json` 扩展成完整 OCI bundle，并支持直接走 `runhcs create/start`
3. 增加 HNS / CNI 网络编排，补齐 `--port`
4. 增加 `exec`、串口/控制台 attach、事件流和日志采集
5. 增加集成测试，在装有 Hyper-V / Containers 的 Windows 环境里验证真实镜像启动链路
