use std::str::FromStr;

use anyhow::{Result, anyhow, bail};

use crate::cli::{
    AttachArgs, ChangeVmArgs, Command, ConfigArgs, CreateArgs, DeleteArgs, DoctorArgs, ExecArgs,
    InspectArgs, ListArgs, LogsArgs, PsArgs, RunArgs, RuntimeArgs, RuntimeCommand, StartArgs,
    StopArgs,
};
use crate::engine::ContainerdEngine;
use crate::model::{
    AppConfig, PortMapping, VmRecord, VmSpec, VmStatus, VolumeMount, default_name_from_image,
};
use crate::state::StateStore;

pub struct Controller {
    state: StateStore,
    engine: ContainerdEngine,
}

impl Controller {
    pub fn new(state: StateStore, engine: ContainerdEngine) -> Self {
        Self { state, engine }
    }

    pub fn dispatch(self, command: Command) -> Result<()> {
        match command {
            Command::Create(args) => self.create(args),
            Command::Start(args) => self.start(args),
            Command::Run(args) => self.run(args),
            Command::Stop(args) => self.stop(args),
            Command::Delete(args) => self.delete(args),
            Command::List(args) => self.list(args),
            Command::Attach(args) => self.attach(args),
            Command::Exec(args) => self.exec(args),
            Command::Logs(args) => self.logs(args),
            Command::Ps(args) => self.ps(args),
            Command::Changevm(args) => self.changevm(args),
            Command::Config(args) => self.config(args),
            Command::Runtime(args) => self.runtime(args),
            Command::Inspect(args) => self.inspect(args),
            Command::Doctor(args) => self.doctor(args),
            Command::PortForwarder(_) => {
                bail!("internal command cannot be dispatched via controller")
            }
        }
    }

    fn create(&self, args: CreateArgs) -> Result<()> {
        let record = self.record_from_create(args)?;
        if self.state.exists(&record.spec.name) {
            bail!("vm '{}' already exists", record.spec.name);
        }

        self.engine
            .ensure_image(&record.spec.image, record.spec.pull_policy)?;
        self.state.save(&record)?;
        println!("created {} from {}", record.spec.name, record.spec.image);
        Ok(())
    }

    fn start(&self, args: StartArgs) -> Result<()> {
        let mut record = self.state.load(&args.name)?;
        if record.status == VmStatus::Running {
            bail!("vm '{}' is already running", record.spec.name);
        }

        let spec = self.apply_start_overrides(record.spec.clone(), &args)?;
        self.engine.teardown_networking(&record)?;
        self.engine.ensure_image(&spec.image, spec.pull_policy)?;
        self.engine.start_vm(&spec)?;
        if let Err(err) = self.configure_ports(&spec, &mut record) {
            let _ = self.engine.stop_vm(&record.spec.name, 0, true);
            let _ = self.engine.teardown_networking_for_spec(&spec);
            return Err(err);
        }
        record.mark_running();
        self.state.save(&record)?;
        println!("started {}", record.spec.name);
        Ok(())
    }

    fn run(&self, args: RunArgs) -> Result<()> {
        let create_args = CreateArgs {
            image: args.image,
            name: args.name,
            cpus: args.cpus,
            memory_mib: args.memory_mib,
            env: args.env,
            volume: args.volume,
            port: args.port,
            workdir: args.workdir,
            entrypoint: args.entrypoint,
            pull_policy: args.pull_policy,
            command: args.command,
        };

        let mut record = self.record_from_create(create_args)?;
        if self.state.exists(&record.spec.name) {
            bail!("vm '{}' already exists", record.spec.name);
        }

        self.engine
            .ensure_image(&record.spec.image, record.spec.pull_policy)?;
        self.engine.start_vm(&record.spec)?;
        let spec = record.spec.clone();
        if let Err(err) = self.configure_ports(&spec, &mut record) {
            let _ = self.engine.stop_vm(&record.spec.name, 0, true);
            let _ = self.engine.teardown_networking_for_spec(&spec);
            return Err(err);
        }
        record.mark_running();
        self.state.save(&record)?;
        println!("running {}", record.spec.name);
        Ok(())
    }

    fn stop(&self, args: StopArgs) -> Result<()> {
        let mut record = self.state.load(&args.name)?;
        self.engine
            .stop_vm(&record.spec.name, args.timeout_secs, args.force)?;
        self.engine.teardown_networking(&record)?;
        record.mark_stopped();
        self.state.save(&record)?;
        println!("stopped {}", record.spec.name);
        Ok(())
    }

    fn delete(&self, args: DeleteArgs) -> Result<()> {
        let record = self.state.load(&args.name)?;
        if record.status == VmStatus::Running || args.force {
            self.engine.delete_vm(&record.spec.name, args.force)?;
        }
        self.engine.teardown_networking(&record)?;
        self.state.delete(&record.spec.name)?;
        println!("deleted {}", record.spec.name);
        Ok(())
    }

    fn list(&self, args: ListArgs) -> Result<()> {
        let records = self.state.list()?;
        if args.json {
            println!("{}", serde_json::to_string_pretty(&records)?);
            return Ok(());
        }

        if records.is_empty() {
            println!("no VMs found");
            return Ok(());
        }

        println!(
            "{:<24} {:<10} {:<8} {:<8} IMAGE",
            "NAME", "STATUS", "VCPU", "MEM(MiB)"
        );
        for record in records {
            println!(
                "{:<24} {:<10} {:<8} {:<8} {}",
                record.spec.name,
                record.status,
                record.spec.cpus,
                record.spec.memory_mib,
                record.spec.image
            );
        }
        Ok(())
    }

    fn changevm(&self, args: ChangeVmArgs) -> Result<()> {
        let mut record = self.state.load(&args.name)?;
        if record.status == VmStatus::Running {
            bail!("changevm only supports stopped VMs");
        }
        let old_name = record.spec.name.clone();

        if let Some(cpus) = args.cpus {
            record.spec.cpus = cpus;
        }
        if let Some(memory_mib) = args.memory_mib {
            record.spec.memory_mib = memory_mib;
        }
        if args.clear_env {
            record.spec.env.clear();
        }
        if !args.env.is_empty() {
            record.spec.env = args.env;
        }
        if let Some(workdir) = args.workdir {
            record.spec.workdir = Some(workdir);
        }
        if let Some(entrypoint) = args.entrypoint {
            record.spec.entrypoint = Some(entrypoint);
        }
        if let Some(new_name) = args.new_name {
            record.spec.name = new_name;
        }
        if args.clear_volumes {
            record.spec.volumes.clear();
        }
        if !args.volume.is_empty() {
            record.spec.volumes = args
                .volume
                .into_iter()
                .map(|value| VolumeMount::from_str(&value))
                .collect::<Result<Vec<_>>>()?;
        }
        if args.clear_ports {
            record.spec.ports.clear();
        }
        if !args.port.is_empty() {
            record.spec.ports = args
                .port
                .into_iter()
                .map(|value| PortMapping::from_str(&value))
                .collect::<Result<Vec<_>>>()?;
        }
        if args.clear_command {
            record.spec.command.clear();
        }
        if !args.command.is_empty() {
            record.spec.command = args.command;
        }

        if record.spec.runtime_command().is_empty() {
            bail!("updated VM would have no process to start");
        }

        record.touch();
        self.state.rename(&old_name, &record.spec.name, &record)?;
        println!("updated {} (changes apply on next start)", record.spec.name);
        Ok(())
    }

    fn exec(&self, args: ExecArgs) -> Result<()> {
        let record = self.state.load(&args.name)?;
        if record.status != VmStatus::Running {
            bail!("vm '{}' is not running", record.spec.name);
        }

        self.engine.exec_in_vm(&record.spec.name, args)
    }

    fn attach(&self, args: AttachArgs) -> Result<()> {
        let record = self.state.load(&args.name)?;
        if record.status != VmStatus::Running {
            bail!("vm '{}' is not running", record.spec.name);
        }

        self.engine.attach_to_vm(&record.spec.name)
    }

    fn ps(&self, args: PsArgs) -> Result<()> {
        let record = self.state.load(&args.name)?;
        if record.status != VmStatus::Running {
            bail!("vm '{}' is not running", record.spec.name);
        }

        self.engine.ps_in_vm(&record.spec.name)
    }

    fn logs(&self, args: LogsArgs) -> Result<()> {
        let record = self.state.load(&args.name)?;
        self.engine
            .show_logs(&record.spec.name, args.follow, args.tail)
    }

    fn config(&self, args: ConfigArgs) -> Result<()> {
        let mut config = if args.reset {
            AppConfig::default()
        } else {
            self.state.load_config()?
        };

        let mut changed = args.reset;
        if let Some(cpus) = args.cpus {
            config.default_cpus = cpus;
            changed = true;
        }
        if let Some(memory_mib) = args.memory_mib {
            config.default_memory_mib = memory_mib;
            changed = true;
        }

        if changed {
            self.state.save_config(&config)?;
        }

        if args.json {
            println!("{}", serde_json::to_string_pretty(&config)?);
        } else {
            println!("default_cpus: {}", config.default_cpus);
            println!("default_memory_mib: {}", config.default_memory_mib);
        }

        Ok(())
    }

    fn runtime(&self, args: RuntimeArgs) -> Result<()> {
        match args.command {
            RuntimeCommand::Show => self.engine.runtime_show(),
            RuntimeCommand::Install(args) => self.engine.runtime_install(args),
            RuntimeCommand::Start => self.engine.runtime_start(),
            RuntimeCommand::Stop => self.engine.runtime_stop(),
            RuntimeCommand::Status => self.engine.runtime_status(),
            RuntimeCommand::Uninstall(args) => self.engine.runtime_uninstall(args),
        }
    }

    fn inspect(&self, args: InspectArgs) -> Result<()> {
        let record = self.state.load(&args.name)?;
        if args.json {
            println!("{}", serde_json::to_string_pretty(&record)?);
            return Ok(());
        }

        println!("name: {}", record.spec.name);
        println!("image: {}", record.spec.image);
        println!("status: {}", record.status);
        println!("cpus: {}", record.spec.cpus);
        println!("memory_mib: {}", record.spec.memory_mib);
        println!("guest_ip: {}", record.guest_ip.as_deref().unwrap_or("-"));
        println!(
            "port_forwarder_pid: {}",
            record
                .port_forwarder_pid
                .map(|pid| pid.to_string())
                .unwrap_or_else(|| String::from("-"))
        );
        println!(
            "ports: {}",
            if record.spec.ports.is_empty() {
                String::from("-")
            } else {
                record
                    .spec
                    .ports
                    .iter()
                    .map(|mapping| mapping.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
        println!("workdir: {}", record.spec.workdir.as_deref().unwrap_or("-"));
        println!(
            "entrypoint: {}",
            record.spec.entrypoint.as_deref().unwrap_or("-")
        );
        println!(
            "command: {}",
            if record.spec.command.is_empty() {
                String::from("-")
            } else {
                record.spec.command.join(" ")
            }
        );
        Ok(())
    }

    fn doctor(&self, args: DoctorArgs) -> Result<()> {
        let report = self.engine.doctor();
        if args.json {
            println!("{}", serde_json::to_string_pretty(&report)?);
            return Ok(());
        }

        println!("ctr: {}", report.ctr.as_deref().unwrap_or("missing"));
        println!(
            "containerd: {}",
            report.containerd.as_deref().unwrap_or("missing")
        );
        println!("runhcs: {}", report.runhcs.as_deref().unwrap_or("missing"));
        println!("shim: {}", report.shim.as_deref().unwrap_or("missing"));
        println!(
            "bundled_bin_dir: {}",
            report.bundled_bin_dir.as_deref().unwrap_or("-")
        );
        println!("runtime_source: {}", report.runtime_source);
        println!("runtime: {}", report.runtime);
        println!("snapshotter: {}", report.snapshotter);
        println!("namespace: {}", report.namespace);
        println!("service_name: {}", report.service_name);
        println!(
            "service_status: {}",
            report
                .service_status
                .map(|status| status.to_string())
                .unwrap_or_else(|| String::from("unknown"))
        );
        println!("network_mode: {}", report.network_mode);
        println!("cni_plugin: {}", report.cni_plugin);
        println!(
            "cni_plugin_path: {}",
            report.cni_plugin_path.as_deref().unwrap_or("missing")
        );
        Ok(())
    }

    fn record_from_create(&self, args: CreateArgs) -> Result<VmRecord> {
        let config = self.state.load_config()?;
        let name = args
            .name
            .unwrap_or_else(|| default_name_from_image(&args.image));
        if name.is_empty() {
            bail!("unable to derive a VM name from image '{}'", args.image);
        }

        let volumes = args
            .volume
            .into_iter()
            .map(|value| VolumeMount::from_str(&value))
            .collect::<Result<Vec<_>>>()?;
        let ports = args
            .port
            .into_iter()
            .map(|value| PortMapping::from_str(&value))
            .collect::<Result<Vec<_>>>()?;

        let spec = VmSpec {
            name,
            image: args.image,
            cpus: args.cpus.unwrap_or(config.default_cpus),
            memory_mib: args.memory_mib.unwrap_or(config.default_memory_mib),
            env: args.env,
            volumes,
            ports,
            workdir: args.workdir,
            entrypoint: args.entrypoint,
            command: args.command,
            pull_policy: args.pull_policy,
        };

        if spec.runtime_command().is_empty() {
            return Err(anyhow!(
                "a command or --entrypoint is required so the OCI task has a process to start"
            ));
        }

        Ok(VmRecord::new(spec))
    }

    fn configure_ports(&self, spec: &VmSpec, record: &mut VmRecord) -> Result<()> {
        if let Some((guest_ip, pid)) = self.engine.configure_networking(spec)? {
            record.set_network_runtime(Some(guest_ip), pid);
        } else {
            record.set_network_runtime(None, None);
        }
        Ok(())
    }

    fn apply_start_overrides(&self, mut spec: VmSpec, args: &StartArgs) -> Result<VmSpec> {
        if let Some(cpus) = args.cpus {
            spec.cpus = cpus;
        }
        if let Some(memory_mib) = args.memory_mib {
            spec.memory_mib = memory_mib;
        }
        if !args.env.is_empty() {
            spec.env = args.env.clone();
        }
        if let Some(entrypoint) = &args.entrypoint {
            spec.entrypoint = Some(entrypoint.clone());
        }
        if let Some(workdir) = &args.workdir {
            spec.workdir = Some(workdir.clone());
        }
        if !args.command.is_empty() {
            spec.command = args.command.clone();
        }

        if spec.runtime_command().is_empty() {
            bail!("start would launch a VM with no process to run");
        }

        Ok(spec)
    }
}
