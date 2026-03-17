use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::model::{NetworkMode, PullPolicy};

#[derive(Debug, Parser)]
#[command(
    name = "krunvm",
    author,
    version,
    about = "Windows krunvm-compatible VM manager backed by containerd and hcsshim"
)]
pub struct Cli {
    #[arg(
        long,
        global = true,
        env = "KRUNVM_NAMESPACE",
        default_value = "krunvm"
    )]
    pub namespace: String,

    #[arg(long, global = true, env = "KRUNVM_CTR", default_value = "ctr")]
    pub ctr: String,

    #[arg(long, global = true, env = "KRUNVM_RUNTIME_ROOT")]
    pub runtime_root: Option<PathBuf>,

    #[arg(
        long,
        global = true,
        env = "KRUNVM_NETWORK_MODE",
        value_enum,
        default_value_t = NetworkMode::Auto
    )]
    pub network_mode: NetworkMode,

    #[arg(long, global = true, env = "KRUNVM_CNI_BIN_DIR")]
    pub cni_bin_dir: Option<PathBuf>,

    #[arg(long, global = true, env = "KRUNVM_CNI_PLUGIN", default_value = "nat")]
    pub cni_plugin: String,

    #[arg(
        long,
        global = true,
        env = "KRUNVM_CNI_NETWORK_NAME",
        default_value = "krunvmnat"
    )]
    pub cni_network_name: String,

    #[arg(
        long,
        global = true,
        env = "KRUNVM_CNI_SUBNET",
        default_value = "192.168.200.0/24"
    )]
    pub cni_subnet: String,

    #[arg(
        long,
        global = true,
        env = "KRUNVM_CNI_GATEWAY",
        default_value = "192.168.200.1"
    )]
    pub cni_gateway: String,

    #[arg(
        long,
        global = true,
        env = "KRUNVM_RUNTIME",
        default_value = "io.containerd.runhcs.v1"
    )]
    pub runtime: String,

    #[arg(
        long,
        global = true,
        env = "KRUNVM_SNAPSHOTTER",
        default_value = "windows"
    )]
    pub snapshotter: String,

    #[arg(long, global = true, env = "KRUNVM_STATE_ROOT")]
    pub state_root: Option<PathBuf>,

    #[arg(
        long,
        global = true,
        env = "KRUNVM_CONTAINERD_SERVICE_NAME",
        default_value = "krunvm-containerd"
    )]
    pub containerd_service_name: String,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand, Clone)]
pub enum Command {
    Create(CreateArgs),
    Start(StartArgs),
    Run(RunArgs),
    Stop(StopArgs),
    #[command(alias = "rm")]
    Delete(DeleteArgs),
    #[command(alias = "ls")]
    List(ListArgs),
    Attach(AttachArgs),
    Exec(ExecArgs),
    Logs(LogsArgs),
    Ps(PsArgs),
    Changevm(ChangeVmArgs),
    Config(ConfigArgs),
    Runtime(RuntimeArgs),
    Inspect(InspectArgs),
    Doctor(DoctorArgs),
    #[command(hide = true)]
    PortForwarder(PortForwarderArgs),
}

#[derive(Debug, Args, Clone)]
pub struct CreateArgs {
    pub image: String,

    #[arg(long)]
    pub name: Option<String>,

    #[arg(long)]
    pub cpus: Option<u32>,

    #[arg(long = "memory-mib", alias = "mem")]
    pub memory_mib: Option<u32>,

    #[arg(short = 'e', long = "env")]
    pub env: Vec<String>,

    #[arg(short = 'v', long = "volume")]
    pub volume: Vec<String>,

    #[arg(short = 'p', long = "port")]
    pub port: Vec<String>,

    #[arg(long)]
    pub workdir: Option<String>,

    #[arg(long)]
    pub entrypoint: Option<String>,

    #[arg(long, value_enum, default_value_t = PullPolicy::Missing)]
    pub pull_policy: PullPolicy,

    #[arg(last = true)]
    pub command: Vec<String>,
}

#[derive(Debug, Args, Clone)]
pub struct RunArgs {
    pub image: String,

    #[arg(long)]
    pub name: Option<String>,

    #[arg(long)]
    pub cpus: Option<u32>,

    #[arg(long = "memory-mib", alias = "mem")]
    pub memory_mib: Option<u32>,

    #[arg(short = 'e', long = "env")]
    pub env: Vec<String>,

    #[arg(short = 'v', long = "volume")]
    pub volume: Vec<String>,

    #[arg(short = 'p', long = "port")]
    pub port: Vec<String>,

    #[arg(long)]
    pub workdir: Option<String>,

    #[arg(long)]
    pub entrypoint: Option<String>,

    #[arg(long, value_enum, default_value_t = PullPolicy::Missing)]
    pub pull_policy: PullPolicy,

    #[arg(last = true)]
    pub command: Vec<String>,
}

#[derive(Debug, Args, Clone)]
pub struct StartArgs {
    pub name: String,

    #[arg(long)]
    pub cpus: Option<u32>,

    #[arg(long = "memory-mib", alias = "mem")]
    pub memory_mib: Option<u32>,

    #[arg(short = 'e', long = "env")]
    pub env: Vec<String>,

    #[arg(long)]
    pub entrypoint: Option<String>,

    #[arg(long)]
    pub workdir: Option<String>,

    #[arg(last = true)]
    pub command: Vec<String>,
}

#[derive(Debug, Args, Clone)]
pub struct StopArgs {
    pub name: String,

    #[arg(long, default_value_t = 10)]
    pub timeout_secs: u64,

    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args, Clone)]
pub struct ExecArgs {
    pub name: String,

    #[arg(long = "exec-id")]
    pub exec_id: Option<String>,

    #[arg(long)]
    pub cwd: Option<String>,

    #[arg(short = 't', long)]
    pub tty: bool,

    #[arg(short = 'd', long)]
    pub detach: bool,

    #[arg(short = 'e', long = "env")]
    pub env: Vec<String>,

    #[arg(long)]
    pub user: Option<String>,

    #[arg(last = true, required = true)]
    pub command: Vec<String>,
}

#[derive(Debug, Args, Clone)]
pub struct AttachArgs {
    pub name: String,
}

#[derive(Debug, Args, Clone)]
pub struct LogsArgs {
    pub name: String,

    #[arg(short = 'f', long)]
    pub follow: bool,

    #[arg(long)]
    pub tail: Option<usize>,
}

#[derive(Debug, Args, Clone)]
pub struct PsArgs {
    pub name: String,
}

#[derive(Debug, Args, Clone)]
pub struct DeleteArgs {
    pub name: String,

    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args, Clone)]
pub struct ListArgs {
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args, Clone)]
pub struct ChangeVmArgs {
    pub name: String,

    #[arg(long)]
    pub cpus: Option<u32>,

    #[arg(long = "memory-mib", alias = "mem")]
    pub memory_mib: Option<u32>,

    #[arg(short = 'e', long = "env")]
    pub env: Vec<String>,

    #[arg(long = "clear-env")]
    pub clear_env: bool,

    #[arg(long)]
    pub workdir: Option<String>,

    #[arg(long)]
    pub entrypoint: Option<String>,

    #[arg(long = "name")]
    pub new_name: Option<String>,

    #[arg(short = 'v', long = "volume")]
    pub volume: Vec<String>,

    #[arg(long = "remove-volumes")]
    pub clear_volumes: bool,

    #[arg(short = 'p', long = "port")]
    pub port: Vec<String>,

    #[arg(long = "remove-ports")]
    pub clear_ports: bool,

    #[arg(long = "clear-command")]
    pub clear_command: bool,

    #[arg(last = true)]
    pub command: Vec<String>,
}

#[derive(Debug, Args, Clone)]
pub struct ConfigArgs {
    #[arg(long)]
    pub cpus: Option<u32>,

    #[arg(long = "memory-mib", alias = "mem")]
    pub memory_mib: Option<u32>,

    #[arg(long)]
    pub reset: bool,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args, Clone)]
pub struct RuntimeArgs {
    #[command(subcommand)]
    pub command: RuntimeCommand,
}

#[derive(Debug, Subcommand, Clone)]
pub enum RuntimeCommand {
    Show,
    Install(RuntimeInstallArgs),
    Start,
    Stop,
    Status,
    Uninstall(RuntimeUninstallArgs),
}

#[derive(Debug, Args, Clone)]
pub struct RuntimeInstallArgs {
    #[arg(long)]
    pub start: bool,
}

#[derive(Debug, Args, Clone)]
pub struct RuntimeUninstallArgs {
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args, Clone)]
pub struct InspectArgs {
    pub name: String,

    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args, Clone)]
pub struct DoctorArgs {
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args, Clone)]
pub struct PortForwarderArgs {
    #[arg(long)]
    pub spec: PathBuf,

    #[arg(long)]
    pub ready_file: PathBuf,
}
