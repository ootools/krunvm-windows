mod cli;
mod cni;
mod controller;
mod engine;
mod model;
mod port_forwarder;
mod runtime;
mod state;

use anyhow::Result;
use clap::Parser;

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = cli::Cli::parse();
    if let cli::Command::PortForwarder(args) = cli.command.clone() {
        return port_forwarder::run_from_args(args);
    }

    let state = state::StateStore::new(cli.state_root.clone())?;
    let resolved_runtime = runtime::ResolvedRuntime::resolve(&cli.ctr, cli.runtime_root.clone())?;
    let engine = engine::ContainerdEngine::new(
        resolved_runtime,
        cli.namespace.clone(),
        cli.runtime.clone(),
        cli.snapshotter.clone(),
        cli.containerd_service_name.clone(),
        cni::NativeNetworkConfig::new(
            cli.network_mode,
            cli.cni_bin_dir.clone(),
            cli.cni_plugin.clone(),
            cli.cni_network_name.clone(),
            cli.cni_subnet.clone(),
            cli.cni_gateway.clone(),
        ),
        state.root().to_path_buf(),
    );

    controller::Controller::new(state, engine).dispatch(cli.command)
}
