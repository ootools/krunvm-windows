use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::Ipv4Addr;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde::Serialize;

use crate::cli::{ExecArgs, RuntimeInstallArgs, RuntimeUninstallArgs};
use crate::cni::{
    CniCommand, NativeNetworkConfig, guest_ip_from_result, invoke_plugin_with_namespace,
    is_benign_del_error, wait_for_hns_namespace,
};
use crate::model::{NetworkMode, PortMapping, PullPolicy, VmRecord, VmSpec, now_timestamp};
use crate::port_forwarder::{PortForwarderReady, PortForwarderSpec};
use crate::runtime::{ResolvedRuntime, RuntimeSource};

const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct ContainerdEngine {
    runtime_paths: ResolvedRuntime,
    namespace: String,
    runtime: String,
    snapshotter: String,
    containerd_service_name: String,
    native_network: NativeNetworkConfig,
    state_root: PathBuf,
}

impl ContainerdEngine {
    pub fn new(
        runtime_paths: ResolvedRuntime,
        namespace: String,
        runtime: String,
        snapshotter: String,
        containerd_service_name: String,
        native_network: NativeNetworkConfig,
        state_root: PathBuf,
    ) -> Self {
        Self {
            runtime_paths,
            namespace,
            runtime,
            snapshotter,
            containerd_service_name,
            native_network,
            state_root,
        }
    }

    pub fn ensure_image(&self, image: &str, pull_policy: PullPolicy) -> Result<()> {
        match pull_policy {
            PullPolicy::Always => self.pull_image(image),
            PullPolicy::Missing => {
                if !self.has_image(image)? {
                    self.pull_image(image)?;
                }
                Ok(())
            }
            PullPolicy::Never => Ok(()),
        }
    }

    pub fn start_vm(&self, spec: &VmSpec) -> Result<()> {
        self.write_bundle_manifest(spec)?;
        let log_uri = self.prepare_vm_log(spec.name.as_str())?;

        let mut args = vec![
            OsString::from("-n"),
            OsString::from(&self.namespace),
            OsString::from("run"),
            OsString::from("--detach"),
            OsString::from("--runtime"),
            OsString::from(&self.runtime),
            OsString::from("--snapshotter"),
            OsString::from(&self.snapshotter),
            OsString::from("--log-uri"),
            OsString::from(log_uri),
        ];

        for env in &spec.env {
            args.push(OsString::from("--env"));
            args.push(OsString::from(env));
        }

        for mount in &spec.volumes {
            args.push(OsString::from("--mount"));
            args.push(OsString::from(mount.to_ctr_mount_arg()));
        }

        if let Some(workdir) = &spec.workdir {
            args.push(OsString::from("--cwd"));
            args.push(OsString::from(workdir));
        }

        for (key, value) in runtime_labels(spec) {
            args.push(OsString::from("--label"));
            args.push(OsString::from(format!("{key}={value}")));
        }

        args.push(OsString::from(&spec.image));
        args.push(OsString::from(&spec.name));
        args.extend(spec.runtime_command().into_iter().map(OsString::from));

        self.run_ctr(&args)
            .with_context(|| format!("failed to start VM '{}'", spec.name))
    }

    pub fn stop_vm(&self, name: &str, timeout_secs: u64, force: bool) -> Result<()> {
        let signal = if force { "KILL" } else { "TERM" };
        let kill_args = [
            OsString::from("-n"),
            OsString::from(&self.namespace),
            OsString::from("tasks"),
            OsString::from("kill"),
            OsString::from("--signal"),
            OsString::from(signal),
            OsString::from(name),
        ];
        let _ = self.run_ctr(&kill_args);

        if !force && timeout_secs > 0 {
            thread::sleep(Duration::from_secs(timeout_secs));
        }

        let delete_task_args = [
            OsString::from("-n"),
            OsString::from(&self.namespace),
            OsString::from("tasks"),
            OsString::from("delete"),
            OsString::from(name),
        ];
        let _ = self.run_ctr(&delete_task_args);

        let delete_container_args = [
            OsString::from("-n"),
            OsString::from(&self.namespace),
            OsString::from("containers"),
            OsString::from("delete"),
            OsString::from(name),
        ];
        let _ = self.run_ctr(&delete_container_args);
        Ok(())
    }

    pub fn delete_vm(&self, name: &str, force: bool) -> Result<()> {
        self.stop_vm(name, 0, force)
    }

    pub fn configure_networking(&self, spec: &VmSpec) -> Result<Option<(String, Option<u32>)>> {
        if self.native_network.wants_native_network(spec) {
            if let Some(plugin_path) = self.native_network.resolve_plugin_path(&self.runtime_paths)
            {
                let guest_ip = self.attach_native_network(spec, &plugin_path)?;
                return Ok(Some((guest_ip, None)));
            }

            if matches!(self.native_network.mode, NetworkMode::Cni) {
                bail!(
                    "native CNI networking requested but plugin '{}' was not found",
                    self.native_network.plugin
                );
            }
        }

        if spec.ports.is_empty() {
            return Ok(None);
        }

        let guest_ip = self.wait_for_guest_ip(&spec.name, Duration::from_secs(20))?;
        let pid = self.spawn_port_forwarder(&spec.name, &guest_ip, &spec.ports)?;
        Ok(Some((guest_ip, Some(pid))))
    }

    pub fn teardown_networking(&self, record: &VmRecord) -> Result<()> {
        self.stop_port_forwarder(record)?;
        self.teardown_native_network(&record.spec)
    }

    pub fn teardown_networking_for_spec(&self, spec: &VmSpec) -> Result<()> {
        self.teardown_native_network(spec)
    }

    pub fn stop_port_forwarder(&self, record: &VmRecord) -> Result<()> {
        if let Some(pid) = record.port_forwarder_pid {
            let output = Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .output()
                .context("failed to execute taskkill for port forwarder")?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                let combined = format!("{} {}", stdout.trim(), stderr.trim()).to_ascii_lowercase();
                let missing = combined.contains("not found")
                    || combined.contains("no running instance")
                    || combined.contains("cannot find the process")
                    || combined.contains("failed 128");
                if !missing {
                    bail!("failed to stop port forwarder {pid}: {}", combined.trim());
                }
            }
        }

        Ok(())
    }

    pub fn doctor(&self) -> DoctorReport {
        let cni_plugin_path = self.native_network.resolve_plugin_path(&self.runtime_paths);
        DoctorReport {
            ctr: Some(self.runtime_paths.ctr_path.display().to_string()),
            containerd: self
                .runtime_paths
                .containerd_path
                .as_ref()
                .map(|path| path.display().to_string()),
            runhcs: self
                .runtime_paths
                .runhcs_path
                .as_ref()
                .map(|path| path.display().to_string()),
            shim: self
                .runtime_paths
                .shim_path
                .as_ref()
                .map(|path| path.display().to_string()),
            bundled_bin_dir: self
                .runtime_paths
                .bundled_bin_dir
                .as_ref()
                .map(|path| path.display().to_string()),
            runtime_source: self.runtime_paths.source,
            runtime: self.runtime.clone(),
            snapshotter: self.snapshotter.clone(),
            namespace: self.namespace.clone(),
            service_name: self.containerd_service_name.clone(),
            service_status: self.service_status().ok(),
            network_mode: self.native_network.mode,
            cni_plugin: self.native_network.plugin.clone(),
            cni_plugin_path: cni_plugin_path.map(|path| path.display().to_string()),
        }
    }

    pub fn attach_to_vm(&self, name: &str) -> Result<()> {
        let args = [
            OsString::from("-n"),
            OsString::from(&self.namespace),
            OsString::from("tasks"),
            OsString::from("attach"),
            OsString::from(name),
        ];

        self.run_ctr_interactive(&args)
            .with_context(|| format!("failed to attach to VM '{name}'"))
    }

    pub fn exec_in_vm(&self, name: &str, args: ExecArgs) -> Result<()> {
        let exec_id = args
            .exec_id
            .unwrap_or_else(|| format!("krunvm-exec-{}", now_timestamp()));
        let mut ctr_args = vec![
            OsString::from("-n"),
            OsString::from(&self.namespace),
            OsString::from("tasks"),
            OsString::from("exec"),
            OsString::from("--exec-id"),
            OsString::from(exec_id),
        ];

        if args.tty {
            ctr_args.push(OsString::from("--tty"));
        }
        if args.detach {
            ctr_args.push(OsString::from("--detach"));
        }
        if let Some(cwd) = args.cwd {
            ctr_args.push(OsString::from("--cwd"));
            ctr_args.push(OsString::from(cwd));
        }
        if let Some(user) = args.user {
            ctr_args.push(OsString::from("--user"));
            ctr_args.push(OsString::from(user));
        }
        for env in args.env {
            ctr_args.push(OsString::from("--env"));
            ctr_args.push(OsString::from(env));
        }

        ctr_args.push(OsString::from(name));
        ctr_args.extend(args.command.into_iter().map(OsString::from));

        self.run_ctr_interactive(&ctr_args)
            .with_context(|| format!("failed to exec inside VM '{name}'"))
    }

    pub fn ps_in_vm(&self, name: &str) -> Result<()> {
        let args = [
            OsString::from("-n"),
            OsString::from(&self.namespace),
            OsString::from("tasks"),
            OsString::from("ps"),
            OsString::from(name),
        ];

        self.run_ctr_interactive(&args)
            .with_context(|| format!("failed to list processes for VM '{name}'"))
    }

    pub fn show_logs(&self, name: &str, follow: bool, tail: Option<usize>) -> Result<()> {
        let path = self.vm_log_path(name);
        if !path.exists() {
            bail!(
                "no logs found for VM '{}'; expected {}",
                name,
                path.display()
            );
        }

        let contents =
            fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
        let rendered = render_log_output(&contents, tail);
        if !rendered.is_empty() {
            print!("{rendered}");
            io::stdout().flush().context("failed to flush stdout")?;
        }

        if follow {
            self.follow_log_file(&path, contents.len() as u64)?;
        }

        Ok(())
    }

    pub fn runtime_show(&self) -> Result<()> {
        println!("{}", serde_json::to_string_pretty(&self.doctor())?);
        Ok(())
    }

    pub fn runtime_install(&self, args: RuntimeInstallArgs) -> Result<()> {
        let containerd = self.containerd_binary()?;
        let config_path = self.write_managed_containerd_config()?;
        let log_path = self.managed_runtime_dir().join("containerd.log");

        let output = Command::new(containerd)
            .arg("--register-service")
            .arg("--service-name")
            .arg(&self.containerd_service_name)
            .arg("--config")
            .arg(&config_path)
            .arg("--log-file")
            .arg(&log_path)
            .output()
            .context("failed to register containerd service")?;

        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let combined = format!("{} {}", stdout.trim(), stderr.trim()).to_ascii_lowercase();
        if !output.status.success() && !combined.contains("already exists") {
            bail!("failed to register containerd service: {}", combined.trim());
        }

        if args.start {
            self.runtime_start()?;
        }
        Ok(())
    }

    pub fn runtime_start(&self) -> Result<()> {
        self.run_sc(["start", &self.containerd_service_name])
            .with_context(|| format!("failed to start service '{}'", self.containerd_service_name))
    }

    pub fn runtime_stop(&self) -> Result<()> {
        self.run_sc(["stop", &self.containerd_service_name])
            .with_context(|| format!("failed to stop service '{}'", self.containerd_service_name))
    }

    pub fn runtime_status(&self) -> Result<()> {
        println!("{}", self.service_status()?);
        Ok(())
    }

    pub fn runtime_uninstall(&self, args: RuntimeUninstallArgs) -> Result<()> {
        if args.force {
            let _ = self.runtime_stop();
        }

        let containerd = self.containerd_binary()?;
        let output = Command::new(containerd)
            .arg("--unregister-service")
            .arg("--service-name")
            .arg(&self.containerd_service_name)
            .output()
            .context("failed to unregister containerd service")?;

        if output.status.success() {
            return Ok(());
        }

        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let combined = format!("{} {}", stdout.trim(), stderr.trim()).to_ascii_lowercase();
        if combined.contains("does not exist") || combined.contains("not installed") {
            return Ok(());
        }

        bail!(
            "failed to unregister containerd service: {}",
            combined.trim()
        )
    }

    fn has_image(&self, image: &str) -> Result<bool> {
        let output = Command::new(&self.runtime_paths.ctr_path)
            .arg("-n")
            .arg(&self.namespace)
            .arg("images")
            .arg("ls")
            .arg("--quiet")
            .output()
            .with_context(|| {
                format!(
                    "failed to execute {}",
                    self.runtime_paths.ctr_path.display()
                )
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("ctr images ls failed: {}", stderr.trim());
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout.lines().any(|line| line.trim() == image))
    }

    fn pull_image(&self, image: &str) -> Result<()> {
        let args = [
            OsString::from("-n"),
            OsString::from(&self.namespace),
            OsString::from("images"),
            OsString::from("pull"),
            OsString::from(image),
        ];
        self.run_ctr(&args)
            .with_context(|| format!("failed to pull image '{image}'"))
    }

    fn run_ctr(&self, args: &[OsString]) -> Result<()> {
        self.run_ctr_output(args).map(|_| ())
    }

    fn run_ctr_interactive(&self, args: &[OsString]) -> Result<()> {
        let status = Command::new(&self.runtime_paths.ctr_path)
            .args(args)
            .stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit())
            .status()
            .with_context(|| {
                format!(
                    "failed to execute {}",
                    self.runtime_paths.ctr_path.display()
                )
            })?;

        if status.success() {
            return Ok(());
        }

        Err(anyhow!(
            "command failed with status {}: {} {}",
            status,
            self.runtime_paths.ctr_path.display(),
            join_args(args)
        ))
    }

    fn run_ctr_output(&self, args: &[OsString]) -> Result<String> {
        let output = Command::new(&self.runtime_paths.ctr_path)
            .args(args)
            .output()
            .with_context(|| {
                format!(
                    "failed to execute {}",
                    self.runtime_paths.ctr_path.display()
                )
            })?;

        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }

        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        Err(anyhow!(
            "command failed: {} {}\nstdout: {}\nstderr: {}",
            self.runtime_paths.ctr_path.display(),
            join_args(args),
            stdout.trim(),
            stderr.trim()
        ))
    }

    fn write_bundle_manifest(&self, spec: &VmSpec) -> Result<()> {
        let bundle_dir = self.state_root.join("bundles").join(&spec.name);
        fs::create_dir_all(&bundle_dir)
            .with_context(|| format!("failed to create {}", bundle_dir.display()))?;

        let manifest = BundleManifest::from_spec(spec, &self.runtime, &self.snapshotter);
        let path = bundle_dir.join("config.json");
        let contents = serde_json::to_vec_pretty(&manifest)?;
        fs::write(&path, contents).with_context(|| format!("failed to write {}", path.display()))
    }

    fn vm_log_path(&self, name: &str) -> PathBuf {
        self.state_root
            .join("bundles")
            .join(name)
            .join("console.log")
    }

    fn prepare_vm_log(&self, name: &str) -> Result<String> {
        let path = self.vm_log_path(name);
        let parent = path
            .parent()
            .ok_or_else(|| anyhow!("log path '{}' has no parent directory", path.display()))?;
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
        fs::write(&path, []).with_context(|| format!("failed to initialize {}", path.display()))?;
        Ok(path_to_file_uri(&absolute_path(&path)?))
    }

    fn follow_log_file(&self, path: &Path, mut offset: u64) -> Result<()> {
        loop {
            if path.exists() {
                let metadata = fs::metadata(path)
                    .with_context(|| format!("failed to stat {}", path.display()))?;
                if metadata.len() < offset {
                    offset = 0;
                }

                if metadata.len() > offset {
                    let mut file = fs::File::open(path)
                        .with_context(|| format!("failed to open {}", path.display()))?;
                    file.seek(SeekFrom::Start(offset))
                        .with_context(|| format!("failed to seek {}", path.display()))?;

                    let mut delta = Vec::new();
                    file.read_to_end(&mut delta)
                        .with_context(|| format!("failed to read {}", path.display()))?;
                    offset = file
                        .stream_position()
                        .with_context(|| format!("failed to query {}", path.display()))?;

                    if !delta.is_empty() {
                        print!("{}", String::from_utf8_lossy(&delta));
                        io::stdout().flush().context("failed to flush stdout")?;
                    }
                }
            }

            thread::sleep(Duration::from_millis(500));
        }
    }

    fn attach_native_network(&self, spec: &VmSpec, plugin_path: &Path) -> Result<String> {
        let config = self.native_network.build_config(spec)?;
        let namespace_id = wait_for_hns_namespace(&spec.name, Duration::from_secs(20))?;
        let output = invoke_plugin_with_namespace(
            plugin_path,
            CniCommand::Add,
            &spec.name,
            Some(&namespace_id),
            &config,
        )
        .with_context(|| {
            format!(
                "failed to attach native '{}' CNI network '{}'",
                self.native_network.plugin, self.native_network.network_name
            )
        })?;

        guest_ip_from_result(&output).with_context(|| {
            format!(
                "failed to read guest IP from CNI result for '{}'",
                spec.name
            )
        })
    }

    fn teardown_native_network(&self, spec: &VmSpec) -> Result<()> {
        if !self.native_network.wants_native_network(spec) {
            return Ok(());
        }

        let Some(plugin_path) = self.native_network.resolve_plugin_path(&self.runtime_paths) else {
            return Ok(());
        };

        let config = self.native_network.build_config(spec)?;
        if let Err(err) =
            invoke_plugin_with_namespace(&plugin_path, CniCommand::Del, &spec.name, None, &config)
        {
            if !is_benign_del_error(&format!("{err:#}")) {
                return Err(err).with_context(|| {
                    format!(
                        "failed to detach native '{}' CNI network '{}'",
                        self.native_network.plugin, self.native_network.network_name
                    )
                });
            }
        }
        Ok(())
    }

    fn wait_for_guest_ip(&self, name: &str, timeout: Duration) -> Result<String> {
        let deadline = Instant::now() + timeout;
        let mut last_error = None;

        while Instant::now() < deadline {
            match self.detect_guest_ip(name) {
                Ok(ip) => return Ok(ip),
                Err(err) => last_error = Some(err),
            }
            thread::sleep(Duration::from_millis(500));
        }

        Err(last_error.unwrap_or_else(|| anyhow!("timed out waiting for guest IP for '{name}'")))
    }

    fn detect_guest_ip(&self, name: &str) -> Result<String> {
        let exec_id = format!("krunvm-ip-{}", now_timestamp());
        let attempts = [
            vec![
                OsString::from("-n"),
                OsString::from(&self.namespace),
                OsString::from("tasks"),
                OsString::from("exec"),
                OsString::from("--exec-id"),
                OsString::from(&exec_id),
                OsString::from(name),
                OsString::from("ipconfig"),
            ],
            vec![
                OsString::from("-n"),
                OsString::from(&self.namespace),
                OsString::from("tasks"),
                OsString::from("exec"),
                OsString::from("--exec-id"),
                OsString::from(&exec_id),
                OsString::from(name),
                OsString::from("cmd.exe"),
                OsString::from("/c"),
                OsString::from("ipconfig"),
            ],
        ];

        let mut last_error = None;
        for args in attempts {
            match self.run_ctr_output(&args) {
                Ok(output) => {
                    if let Some(ip) = extract_guest_ip(&output) {
                        return Ok(ip.to_string());
                    }
                    last_error = Some(anyhow!(
                        "guest network output did not contain a usable IPv4 address"
                    ));
                }
                Err(err) => last_error = Some(err),
            }
        }

        Err(last_error.unwrap_or_else(|| anyhow!("failed to detect guest IP for '{name}'")))
    }

    fn spawn_port_forwarder(
        &self,
        name: &str,
        guest_ip: &str,
        ports: &[PortMapping],
    ) -> Result<u32> {
        let bundle_dir = self.state_root.join("bundles").join(name);
        fs::create_dir_all(&bundle_dir)
            .with_context(|| format!("failed to create {}", bundle_dir.display()))?;

        let spec_path = bundle_dir.join("port-forwarder.json");
        let ready_path = bundle_dir.join("port-forwarder.ready.json");
        if ready_path.exists() {
            let _ = fs::remove_file(&ready_path);
        }

        let spec = PortForwarderSpec {
            vm_name: name.to_string(),
            guest_ip: guest_ip.to_string(),
            ports: ports.to_vec(),
        };
        let contents = serde_json::to_vec_pretty(&spec)?;
        fs::write(&spec_path, contents)
            .with_context(|| format!("failed to write {}", spec_path.display()))?;

        let exe = std::env::current_exe().context("failed to locate current executable")?;
        let mut child = Command::new(exe);
        child
            .arg("--state-root")
            .arg(&self.state_root)
            .arg("--runtime-root")
            .arg(
                self.runtime_paths
                    .bundled_bin_dir
                    .clone()
                    .unwrap_or_else(|| self.state_root.join("runtime").join("bin")),
            )
            .arg("port-forwarder")
            .arg("--spec")
            .arg(&spec_path)
            .arg("--ready-file")
            .arg(&ready_path)
            .creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());

        let mut child = child.spawn().context("failed to spawn port forwarder")?;
        let pid = child.id();
        let deadline = Instant::now() + Duration::from_secs(10);

        while Instant::now() < deadline {
            if ready_path.exists() {
                let contents = fs::read(&ready_path)
                    .with_context(|| format!("failed to read {}", ready_path.display()))?;
                let ready: PortForwarderReady = serde_json::from_slice(&contents)
                    .with_context(|| format!("failed to parse {}", ready_path.display()))?;

                if ready.ok {
                    return Ok(pid);
                }

                let _ = child.kill();
                bail!(
                    "failed to bind requested host ports for '{}': {}",
                    name,
                    ready.error.unwrap_or_else(|| String::from(
                        "port forwarder exited before initialization"
                    ))
                );
            }

            if let Some(status) = child
                .try_wait()
                .context("failed waiting for port forwarder")?
            {
                bail!(
                    "port forwarder for '{}' exited early with status {}",
                    name,
                    status
                );
            }

            thread::sleep(Duration::from_millis(100));
        }

        let _ = child.kill();
        bail!("timed out waiting for port forwarder for '{name}' to become ready")
    }

    fn service_status(&self) -> Result<ServiceStatus> {
        let output = Command::new("sc.exe")
            .arg("query")
            .arg(&self.containerd_service_name)
            .output()
            .context("failed to execute sc.exe query")?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let combined = format!("{} {}", stdout.trim(), stderr.trim()).to_ascii_lowercase();

        if combined.contains("failed 1060") || combined.contains("does not exist") {
            return Ok(ServiceStatus::NotInstalled);
        }
        if combined.contains("running") {
            return Ok(ServiceStatus::Running);
        }
        if combined.contains("stopped") {
            return Ok(ServiceStatus::Stopped);
        }

        Ok(ServiceStatus::Unknown)
    }

    fn run_sc<const N: usize>(&self, args: [&str; N]) -> Result<()> {
        let output = Command::new("sc.exe")
            .args(args)
            .output()
            .context("failed to execute sc.exe")?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let combined = format!("{} {}", stdout.trim(), stderr.trim()).to_ascii_lowercase();
        let acceptable = combined.contains("running")
            || combined.contains("stop_pending")
            || combined.contains("start_pending")
            || combined.contains("service has not been started")
            || combined.contains("already running");
        if output.status.success() || acceptable {
            return Ok(());
        }

        Err(anyhow!("sc.exe failed: {}", combined.trim()))
    }

    fn managed_runtime_dir(&self) -> PathBuf {
        self.state_root.join("managed-runtime")
    }

    fn write_managed_containerd_config(&self) -> Result<PathBuf> {
        let dir = self.managed_runtime_dir();
        fs::create_dir_all(dir.join("root"))
            .with_context(|| format!("failed to create {}", dir.join("root").display()))?;
        fs::create_dir_all(dir.join("state"))
            .with_context(|| format!("failed to create {}", dir.join("state").display()))?;

        let config = format!(
            "version = 2\nroot = \"{}\"\nstate = \"{}\"\n",
            toml_path(&dir.join("root")),
            toml_path(&dir.join("state"))
        );
        let path = dir.join("config.toml");
        fs::write(&path, config).with_context(|| format!("failed to write {}", path.display()))?;
        Ok(path)
    }

    fn containerd_binary(&self) -> Result<&PathBuf> {
        self.runtime_paths.containerd_path.as_ref().ok_or_else(|| {
            anyhow!("containerd executable not found; package runtime/bin or install containerd")
        })
    }
}

#[derive(Debug, Serialize)]
struct BundleManifest<'a> {
    oci_version: &'static str,
    process: BundleProcess<'a>,
    windows: BundleWindows,
    annotations: Vec<(&'static str, String)>,
}

impl<'a> BundleManifest<'a> {
    fn from_spec(spec: &'a VmSpec, runtime: &'a str, snapshotter: &'a str) -> Self {
        Self {
            oci_version: "1.1.0",
            process: BundleProcess {
                env: &spec.env,
                cwd: spec.workdir.as_deref().unwrap_or("C:\\"),
                command: spec.runtime_command(),
            },
            windows: BundleWindows {
                cpu_count: spec.cpus,
                memory_mib: spec.memory_mib,
            },
            annotations: vec![
                ("io.containerd.runtime.v1", runtime.to_string()),
                ("io.containerd.snapshotter.v1", snapshotter.to_string()),
            ],
        }
    }
}

#[derive(Debug, Serialize)]
struct BundleProcess<'a> {
    env: &'a [String],
    cwd: &'a str,
    command: Vec<String>,
}

#[derive(Debug, Serialize)]
struct BundleWindows {
    cpu_count: u32,
    memory_mib: u32,
}

#[derive(Debug, Serialize)]
pub struct DoctorReport {
    pub ctr: Option<String>,
    pub containerd: Option<String>,
    pub runhcs: Option<String>,
    pub shim: Option<String>,
    pub bundled_bin_dir: Option<String>,
    pub runtime_source: RuntimeSource,
    pub runtime: String,
    pub snapshotter: String,
    pub namespace: String,
    pub service_name: String,
    pub service_status: Option<ServiceStatus>,
    pub network_mode: NetworkMode,
    pub cni_plugin: String,
    pub cni_plugin_path: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStatus {
    Running,
    Stopped,
    NotInstalled,
    Unknown,
}

impl std::fmt::Display for ServiceStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Running => f.write_str("running"),
            Self::Stopped => f.write_str("stopped"),
            Self::NotInstalled => f.write_str("not_installed"),
            Self::Unknown => f.write_str("unknown"),
        }
    }
}

fn runtime_labels(spec: &VmSpec) -> Vec<(&'static str, String)> {
    let mut labels = vec![
        ("io.krunvm.name", spec.name.clone()),
        ("io.krunvm.image", spec.image.clone()),
        ("io.krunvm.requested-cpus", spec.cpus.to_string()),
        (
            "io.krunvm.requested-memory-mib",
            spec.memory_mib.to_string(),
        ),
    ];

    if !spec.ports.is_empty() {
        labels.push((
            "io.krunvm.ports",
            spec.ports
                .iter()
                .map(|mapping| mapping.to_string())
                .collect::<Vec<_>>()
                .join(","),
        ));
    }

    labels
}

fn join_args(args: &[OsString]) -> String {
    args.iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

fn render_log_output(contents: &[u8], tail: Option<usize>) -> String {
    let text = String::from_utf8_lossy(contents);
    match tail {
        Some(lines) => {
            let start = tail_start(text.as_ref(), lines);
            text[start..].to_string()
        }
        None => text.into_owned(),
    }
}

fn tail_start(text: &str, line_count: usize) -> usize {
    if line_count == 0 || text.is_empty() {
        return text.len();
    }

    let mut line_starts = vec![0usize];
    for (index, ch) in text.char_indices() {
        if ch == '\n' {
            let next = index + 1;
            if next < text.len() {
                line_starts.push(next);
            }
        }
    }

    let start_index = line_starts.len().saturating_sub(line_count);
    line_starts[start_index]
}

fn absolute_path(path: &Path) -> Result<PathBuf> {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .context("failed to resolve current directory")?
            .join(path)
    };

    Ok(path.canonicalize().unwrap_or(path))
}

fn path_to_file_uri(path: &Path) -> String {
    let path = path.display().to_string().replace('\\', "/");
    let mut encoded = String::with_capacity(path.len());

    for byte in path.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '/' | ':' | '-' | '_' | '.' | '~') {
            encoded.push(ch);
        } else {
            encoded.push('%');
            encoded.push(nibble_to_hex((byte >> 4) & 0x0f));
            encoded.push(nibble_to_hex(byte & 0x0f));
        }
    }

    format!("file:///{encoded}")
}

fn nibble_to_hex(value: u8) -> char {
    match value {
        0..=9 => (b'0' + value) as char,
        10..=15 => (b'A' + (value - 10)) as char,
        _ => unreachable!("nibble must be between 0 and 15"),
    }
}

fn toml_path(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

fn extract_guest_ip(output: &str) -> Option<Ipv4Addr> {
    let mut fallback = None;

    for token in output.split(|ch: char| !ch.is_ascii_digit() && ch != '.') {
        let Ok(ip) = token.parse::<Ipv4Addr>() else {
            continue;
        };
        if ip.is_loopback() || ip.is_link_local() || ip.octets()[0] == 0 {
            continue;
        }
        if ip.is_private() {
            return Some(ip);
        }
        fallback.get_or_insert(ip);
    }

    fallback
}

#[cfg(test)]
mod tests {
    use super::{extract_guest_ip, path_to_file_uri, render_log_output, tail_start};
    use std::net::Ipv4Addr;
    use std::path::Path;

    #[test]
    fn extracts_private_ip_from_ipconfig_output() {
        let output = r"
Windows IP Configuration

Ethernet adapter Ethernet:

   IPv4 Address. . . . . . . . . . . : 172.29.112.10
   Subnet Mask . . . . . . . . . . . : 255.255.240.0
";
        assert_eq!(
            extract_guest_ip(output),
            Some(Ipv4Addr::new(172, 29, 112, 10))
        );
    }

    #[test]
    fn tail_start_tracks_last_lines() {
        let text = "line1\r\nline2\r\nline3\r\n";
        let start = tail_start(text, 2);
        assert_eq!(&text[start..], "line2\r\nline3\r\n");
    }

    #[test]
    fn render_log_output_respects_zero_tail() {
        assert_eq!(render_log_output(b"line1\nline2\n", Some(0)), "");
    }

    #[test]
    fn file_uri_escapes_spaces() {
        assert_eq!(
            path_to_file_uri(Path::new(r"C:\Program Files\krunvm\console.log")),
            "file:///C:/Program%20Files/krunvm/console.log"
        );
    }
}
