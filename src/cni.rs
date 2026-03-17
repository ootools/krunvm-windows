use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::model::{NetworkMode, PortMapping, VmSpec};
use crate::runtime::ResolvedRuntime;

#[derive(Debug, Clone)]
pub struct NativeNetworkConfig {
    pub mode: NetworkMode,
    pub cni_bin_dir: Option<PathBuf>,
    pub plugin: String,
    pub network_name: String,
    pub subnet: String,
    pub gateway: String,
}

impl NativeNetworkConfig {
    pub fn new(
        mode: NetworkMode,
        cni_bin_dir: Option<PathBuf>,
        plugin: String,
        network_name: String,
        subnet: String,
        gateway: String,
    ) -> Self {
        Self {
            mode,
            cni_bin_dir,
            plugin,
            network_name,
            subnet,
            gateway,
        }
    }

    pub fn wants_native_network(&self, spec: &VmSpec) -> bool {
        match self.mode {
            NetworkMode::Cni => true,
            NetworkMode::User => false,
            NetworkMode::Auto => !spec.ports.is_empty(),
        }
    }

    pub fn resolve_plugin_path(&self, runtime_paths: &ResolvedRuntime) -> Option<PathBuf> {
        for dir in candidate_cni_bin_dirs(self.cni_bin_dir.as_deref(), runtime_paths) {
            let candidate = dir.join(exe_name(&self.plugin));
            if candidate.exists() {
                return Some(candidate);
            }
        }

        resolve_from_path(&self.plugin)
    }

    pub fn build_config(&self, spec: &VmSpec) -> Result<Vec<u8>> {
        let port_mappings = spec
            .ports
            .iter()
            .map(CniPortMapping::from_port_mapping)
            .collect::<Vec<_>>();

        let config = CniNetworkConfig {
            cni_version: "1.0.0",
            name: &self.network_name,
            plugin_type: &self.plugin,
            capabilities: CniCapabilities {
                port_mappings: !port_mappings.is_empty(),
            },
            ipam: CniIpamConfig {
                subnet: &self.subnet,
                routes: vec![CniRoute {
                    gateway: &self.gateway,
                }],
            },
            optional_flags: CniOptionalFlags {
                allow_acl_port_mapping: !port_mappings.is_empty(),
            },
            runtime_config: CniRuntimeConfig { port_mappings },
        };

        serde_json::to_vec(&config).context("failed to serialize CNI network config")
    }
}

pub fn is_benign_del_error(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    let patterns = [
        "not found",
        "does not exist",
        "cannot find",
        "failed 1168",
        "element not found",
        "no such",
        "endpoint not found",
        "namespace does not exist",
        "network namespace not found",
    ];

    patterns.iter().any(|pattern| message.contains(pattern))
}

pub fn wait_for_hns_namespace(container_id: &str, timeout: Duration) -> Result<String> {
    let deadline = Instant::now() + timeout;
    let mut last_error = None;

    while Instant::now() < deadline {
        match resolve_hns_namespace(container_id) {
            Ok(Some(namespace_id)) => return Ok(namespace_id),
            Ok(None) => {}
            Err(err) => last_error = Some(err),
        }
        std::thread::sleep(Duration::from_millis(500));
    }

    Err(last_error.unwrap_or_else(|| {
        anyhow!("timed out waiting for HNS namespace for container '{container_id}'")
    }))
}

pub fn invoke_plugin_with_namespace(
    plugin_path: &Path,
    command: CniCommand,
    container_id: &str,
    namespace_id: Option<&str>,
    config: &[u8],
) -> Result<String> {
    let plugin_dir = plugin_path.parent().ok_or_else(|| {
        anyhow!(
            "plugin path '{}' has no parent directory",
            plugin_path.display()
        )
    })?;
    let mut command_builder = Command::new(plugin_path);
    command_builder
        .env("CNI_COMMAND", command.as_str())
        .env("CNI_CONTAINERID", container_id)
        .env("CNI_IFNAME", "eth0")
        .env("CNI_PATH", plugin_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(namespace_id) = namespace_id {
        command_builder.env("CNI_NETNS", namespace_id);
    }

    let mut child = command_builder
        .spawn()
        .with_context(|| format!("failed to start CNI plugin {}", plugin_path.display()))?;

    child
        .stdin
        .as_mut()
        .ok_or_else(|| anyhow!("failed to open stdin for CNI plugin"))?
        .write_all(config)
        .context("failed to write CNI config to plugin stdin")?;
    drop(child.stdin.take());

    let output = child
        .wait_with_output()
        .with_context(|| format!("failed waiting for CNI plugin {}", plugin_path.display()))?;

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if output.status.success() {
        return Ok(stdout);
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    bail!(
        "CNI plugin '{}' {} failed\nstdout: {}\nstderr: {}",
        plugin_path.display(),
        command.as_str(),
        stdout,
        stderr
    )
}

pub fn guest_ip_from_result(output: &str) -> Result<String> {
    let result: CniAddResult =
        serde_json::from_str(output).context("failed to parse CNI ADD result as JSON")?;

    for ip in result.ips {
        let address = ip.address.split('/').next().unwrap_or_default();
        let parsed = address
            .parse::<IpAddr>()
            .with_context(|| format!("invalid IP address '{address}' in CNI result"))?;
        if parsed.is_ipv4() {
            return Ok(parsed.to_string());
        }
    }

    bail!("CNI result did not include a usable IPv4 address")
}

#[derive(Debug, Clone, Copy)]
pub enum CniCommand {
    Add,
    Del,
}

impl CniCommand {
    fn as_str(self) -> &'static str {
        match self {
            Self::Add => "ADD",
            Self::Del => "DEL",
        }
    }
}

#[derive(Debug, Serialize)]
struct CniNetworkConfig<'a> {
    #[serde(rename = "cniVersion")]
    cni_version: &'static str,
    name: &'a str,
    #[serde(rename = "type")]
    plugin_type: &'a str,
    capabilities: CniCapabilities,
    ipam: CniIpamConfig<'a>,
    #[serde(rename = "optionalFlags")]
    optional_flags: CniOptionalFlags,
    #[serde(rename = "runtimeConfig")]
    runtime_config: CniRuntimeConfig<'a>,
}

#[derive(Debug, Serialize)]
struct CniCapabilities {
    #[serde(rename = "portMappings")]
    port_mappings: bool,
}

#[derive(Debug, Serialize)]
struct CniIpamConfig<'a> {
    subnet: &'a str,
    routes: Vec<CniRoute<'a>>,
}

#[derive(Debug, Serialize)]
struct CniRoute<'a> {
    #[serde(rename = "GW")]
    gateway: &'a str,
}

#[derive(Debug, Serialize)]
struct CniOptionalFlags {
    #[serde(rename = "allowAclPortMapping")]
    allow_acl_port_mapping: bool,
}

#[derive(Debug, Serialize)]
struct CniRuntimeConfig<'a> {
    #[serde(rename = "portMappings")]
    port_mappings: Vec<CniPortMapping<'a>>,
}

#[derive(Debug, Serialize)]
struct CniPortMapping<'a> {
    #[serde(rename = "hostPort")]
    host_port: u16,
    #[serde(rename = "containerPort")]
    container_port: u16,
    protocol: &'a str,
    #[serde(rename = "hostIP", skip_serializing_if = "Option::is_none")]
    host_ip: Option<&'a str>,
}

impl<'a> CniPortMapping<'a> {
    fn from_port_mapping(mapping: &'a PortMapping) -> Self {
        let host_ip = if mapping.listen_host == "0.0.0.0" {
            None
        } else {
            Some(mapping.listen_host.as_str())
        };

        Self {
            host_port: mapping.host,
            container_port: mapping.guest,
            protocol: mapping.protocol.as_str(),
            host_ip,
        }
    }
}

#[derive(Debug, Deserialize)]
struct CniAddResult {
    #[serde(default)]
    ips: Vec<CniAddResultIp>,
}

#[derive(Debug, Deserialize)]
struct CniAddResultIp {
    address: String,
}

fn candidate_cni_bin_dirs(
    explicit_dir: Option<&Path>,
    runtime_paths: &ResolvedRuntime,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    if let Some(explicit_dir) = explicit_dir {
        candidates.push(explicit_dir.to_path_buf());
    }

    if let Some(bundled_bin_dir) = &runtime_paths.bundled_bin_dir {
        if let Some(runtime_dir) = bundled_bin_dir.parent() {
            candidates.push(runtime_dir.join("cni").join("bin"));
            candidates.push(runtime_dir.join("cni"));
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.join("runtime").join("cni").join("bin"));
            candidates.push(parent.join("cni").join("bin"));
            candidates.push(parent.join("cni"));
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("runtime").join("cni").join("bin"));
        candidates.push(cwd.join("cni").join("bin"));
        candidates.push(cwd.join("cni"));
    }

    candidates.push(PathBuf::from(r"C:\Program Files\containerd\cni\bin"));

    dedupe_paths(candidates)
}

fn dedupe_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut deduped = Vec::new();
    for path in paths {
        if !deduped.iter().any(|existing| existing == &path) {
            deduped.push(path);
        }
    }
    deduped
}

fn resolve_hns_namespace(container_id: &str) -> Result<Option<String>> {
    let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$cid = $env:KRUNVM_CONTAINER_ID
$namespace = Get-HnsNamespace | Where-Object {
    @($_.Resources | Where-Object { $_.Type -eq 'Container' } | ForEach-Object { $_.Data.ID }) -contains $cid
} | Select-Object -First 1 -ExpandProperty ID
if ($namespace) {
    Write-Output $namespace
}
"#;

    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command", script])
        .env("KRUNVM_CONTAINER_ID", container_id)
        .output()
        .context("failed to execute Get-HnsNamespace")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(anyhow!(
            "Get-HnsNamespace failed\nstdout: {}\nstderr: {}",
            stdout.trim(),
            stderr.trim()
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if stdout.is_empty() {
        Ok(None)
    } else {
        Ok(Some(stdout))
    }
}

fn resolve_from_path(command: &str) -> Option<PathBuf> {
    let output = Command::new("where").arg(exe_name(command)).output().ok()?;
    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout.lines().next().map(PathBuf::from)
}

fn exe_name(base: &str) -> String {
    if base.to_ascii_lowercase().ends_with(".exe") {
        base.to_string()
    } else {
        format!("{base}.exe")
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{
        NativeNetworkConfig, candidate_cni_bin_dirs, guest_ip_from_result, is_benign_del_error,
    };
    use crate::model::{NetworkMode, PortMapping, PullPolicy, VmSpec};
    use crate::runtime::{ResolvedRuntime, RuntimeSource};

    #[test]
    fn serializes_port_mappings_into_runtime_config() {
        let config = NativeNetworkConfig::new(
            NetworkMode::Cni,
            None,
            String::from("nat"),
            String::from("krunvmnat"),
            String::from("192.168.200.0/24"),
            String::from("192.168.200.1"),
        );
        let spec = VmSpec {
            name: String::from("demo"),
            image: String::from("example"),
            cpus: 2,
            memory_mib: 2048,
            env: Vec::new(),
            volumes: Vec::new(),
            ports: vec![PortMapping {
                listen_host: String::from("127.0.0.1"),
                host: 8080,
                guest: 80,
                protocol: String::from("tcp"),
            }],
            workdir: None,
            entrypoint: Some(String::from("/bin/sh")),
            command: vec![String::from("-lc"), String::from("echo hello")],
            pull_policy: PullPolicy::Never,
        };

        let rendered = String::from_utf8(config.build_config(&spec).unwrap()).unwrap();
        assert!(rendered.contains("\"type\":\"nat\""));
        assert!(rendered.contains("\"name\":\"krunvmnat\""));
        assert!(rendered.contains("\"hostPort\":8080"));
        assert!(rendered.contains("\"containerPort\":80"));
        assert!(rendered.contains("\"hostIP\":\"127.0.0.1\""));
    }

    #[test]
    fn extracts_guest_ip_from_cni_add_result() {
        let result = r#"{"ips":[{"address":"192.168.200.10/24","gateway":"192.168.200.1"}]}"#;
        assert_eq!(guest_ip_from_result(result).unwrap(), "192.168.200.10");
    }

    #[test]
    fn includes_bundled_cni_bin_dir_candidates() {
        let runtime_paths = ResolvedRuntime {
            ctr_path: PathBuf::from("ctr.exe"),
            containerd_path: None,
            runhcs_path: None,
            shim_path: None,
            bundled_bin_dir: Some(PathBuf::from(r"C:\krunvm\runtime\bin")),
            source: RuntimeSource::Bundled,
        };

        let candidates = candidate_cni_bin_dirs(None, &runtime_paths);
        assert!(candidates.contains(&PathBuf::from(r"C:\krunvm\runtime\cni\bin")));
    }

    #[test]
    fn auto_mode_only_prefers_native_network_when_ports_exist() {
        let config = NativeNetworkConfig::new(
            NetworkMode::Auto,
            None,
            String::from("nat"),
            String::from("krunvmnat"),
            String::from("192.168.200.0/24"),
            String::from("192.168.200.1"),
        );
        let mut spec = sample_spec();
        spec.ports.clear();
        assert!(!config.wants_native_network(&spec));

        spec.ports.push(PortMapping {
            listen_host: String::from("0.0.0.0"),
            host: 8080,
            guest: 80,
            protocol: String::from("tcp"),
        });
        assert!(config.wants_native_network(&spec));
    }

    #[test]
    fn serializes_empty_port_mappings_when_no_ports_are_defined() {
        let config = NativeNetworkConfig::new(
            NetworkMode::Cni,
            None,
            String::from("nat"),
            String::from("krunvmnat"),
            String::from("192.168.200.0/24"),
            String::from("192.168.200.1"),
        );
        let mut spec = sample_spec();
        spec.ports.clear();

        let rendered = String::from_utf8(config.build_config(&spec).unwrap()).unwrap();
        assert!(rendered.contains("\"type\":\"nat\""));
        assert!(rendered.contains("\"portMappings\":false"));
        assert!(rendered.contains("\"portMappings\":[]"));
    }

    #[test]
    fn detects_benign_del_failures() {
        assert!(is_benign_del_error("endpoint not found"));
        assert!(is_benign_del_error(
            "The system cannot find the file specified."
        ));
        assert!(!is_benign_del_error("access denied"));
    }

    fn sample_spec() -> VmSpec {
        VmSpec {
            name: String::from("demo"),
            image: String::from("example"),
            cpus: 2,
            memory_mib: 2048,
            env: Vec::new(),
            volumes: Vec::new(),
            ports: vec![PortMapping {
                listen_host: String::from("127.0.0.1"),
                host: 8080,
                guest: 80,
                protocol: String::from("tcp"),
            }],
            workdir: None,
            entrypoint: Some(String::from("/bin/sh")),
            command: vec![String::from("-lc"), String::from("echo hello")],
            pull_policy: PullPolicy::Never,
        }
    }
}
