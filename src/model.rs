use std::fmt::{Display, Formatter};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ValueEnum, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PullPolicy {
    Always,
    Missing,
    Never,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ValueEnum, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    Auto,
    User,
    Cni,
}

impl Display for NetworkMode {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Auto => f.write_str("auto"),
            Self::User => f.write_str("user"),
            Self::Cni => f.write_str("cni"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub default_cpus: u32,
    pub default_memory_mib: u32,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            default_cpus: 2,
            default_memory_mib: 2048,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VmStatus {
    Created,
    Running,
    Stopped,
}

impl Display for VmStatus {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Created => f.write_str("created"),
            Self::Running => f.write_str("running"),
            Self::Stopped => f.write_str("stopped"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VolumeMount {
    pub source: PathBuf,
    pub destination: String,
    pub read_only: bool,
}

impl VolumeMount {
    pub fn to_ctr_mount_arg(&self) -> String {
        let options = if self.read_only {
            "rbind:ro"
        } else {
            "rbind:rw"
        };
        format!(
            "type=bind,src={},dst={},options={options}",
            self.source.display(),
            self.destination
        )
    }
}

impl FromStr for VolumeMount {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        let (mount, read_only) = if let Some(rest) = value.strip_suffix(":ro") {
            (rest, true)
        } else if let Some(rest) = value.strip_suffix(":rw") {
            (rest, false)
        } else {
            (value, false)
        };

        let separator = split_mount_separator(mount)
            .ok_or_else(|| anyhow!("volume must look like host:guest[:ro|:rw]"))?;
        let source = PathBuf::from(&mount[..separator]);
        let destination = mount[separator + 1..].to_string();

        if destination.is_empty() {
            bail!("volume destination cannot be empty");
        }

        Ok(Self {
            source,
            destination,
            read_only,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PortMapping {
    #[serde(default = "default_listen_host")]
    pub listen_host: String,
    pub host: u16,
    pub guest: u16,
    pub protocol: String,
}

impl Display for PortMapping {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        if self.listen_host == default_listen_host() {
            write!(f, "{}:{}/{}", self.host, self.guest, self.protocol)
        } else {
            write!(
                f,
                "{}:{}:{}/{}",
                self.listen_host, self.host, self.guest, self.protocol
            )
        }
    }
}

impl FromStr for PortMapping {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        let (ports, protocol) = if let Some((ports, protocol)) = value.rsplit_once('/') {
            (ports, protocol.to_ascii_lowercase())
        } else {
            (value, String::from("tcp"))
        };

        let segments = ports.split(':').collect::<Vec<_>>();
        let (listen_host, host, guest) = match segments.as_slice() {
            [host, guest] => (default_listen_host(), *host, *guest),
            [listen_host, host, guest] => (String::from(*listen_host), *host, *guest),
            _ => bail!(
                "port must look like host:guest[/tcp|udp] or listen_host:host:guest[/tcp|udp]"
            ),
        };

        let host = host.parse::<u16>()?;
        let guest = guest.parse::<u16>()?;
        let _ = listen_host
            .parse::<Ipv4Addr>()
            .with_context(|| format!("listen host '{listen_host}' must be an IPv4 address"))?;

        if protocol != "tcp" && protocol != "udp" {
            bail!("port protocol must be tcp or udp");
        }

        Ok(Self {
            listen_host,
            host,
            guest,
            protocol,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmSpec {
    pub name: String,
    pub image: String,
    pub cpus: u32,
    pub memory_mib: u32,
    pub env: Vec<String>,
    pub volumes: Vec<VolumeMount>,
    pub ports: Vec<PortMapping>,
    pub workdir: Option<String>,
    pub entrypoint: Option<String>,
    pub command: Vec<String>,
    pub pull_policy: PullPolicy,
}

impl VmSpec {
    pub fn runtime_command(&self) -> Vec<String> {
        let mut command = Vec::new();
        if let Some(entrypoint) = &self.entrypoint {
            command.push(entrypoint.clone());
        }
        command.extend(self.command.clone());
        command
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmRecord {
    pub spec: VmSpec,
    pub status: VmStatus,
    pub created_at: u64,
    pub updated_at: u64,
    pub last_started_at: Option<u64>,
    #[serde(default)]
    pub guest_ip: Option<String>,
    #[serde(default)]
    pub port_forwarder_pid: Option<u32>,
}

impl VmRecord {
    pub fn new(spec: VmSpec) -> Self {
        let now = now_timestamp();
        Self {
            spec,
            status: VmStatus::Created,
            created_at: now,
            updated_at: now,
            last_started_at: None,
            guest_ip: None,
            port_forwarder_pid: None,
        }
    }

    pub fn mark_running(&mut self) {
        let now = now_timestamp();
        self.status = VmStatus::Running;
        self.updated_at = now;
        self.last_started_at = Some(now);
    }

    pub fn mark_stopped(&mut self) {
        self.status = VmStatus::Stopped;
        self.updated_at = now_timestamp();
        self.guest_ip = None;
        self.port_forwarder_pid = None;
    }

    pub fn touch(&mut self) {
        self.updated_at = now_timestamp();
    }

    pub fn set_network_runtime(
        &mut self,
        guest_ip: Option<String>,
        port_forwarder_pid: Option<u32>,
    ) {
        self.guest_ip = guest_ip;
        self.port_forwarder_pid = port_forwarder_pid;
        self.updated_at = now_timestamp();
    }
}

pub fn now_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn default_name_from_image(image: &str) -> String {
    let mut name = image
        .chars()
        .map(|ch| match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' => ch.to_ascii_lowercase(),
            _ => '-',
        })
        .collect::<String>();

    while name.contains("--") {
        name = name.replace("--", "-");
    }

    name.trim_matches('-').to_string()
}

fn default_listen_host() -> String {
    String::from("0.0.0.0")
}

fn split_mount_separator(value: &str) -> Option<usize> {
    let start = if value.as_bytes().get(1) == Some(&b':') {
        2
    } else {
        0
    };

    value[start..].find(':').map(|index| index + start)
}

#[cfg(test)]
mod tests {
    use super::{PortMapping, VolumeMount, default_name_from_image};
    use std::path::PathBuf;
    use std::str::FromStr;

    #[test]
    fn parses_windows_volume_with_drive_letter() {
        let mount = VolumeMount::from_str(r"C:\data:/app/data:ro").unwrap();
        assert_eq!(mount.source, PathBuf::from(r"C:\data"));
        assert_eq!(mount.destination, "/app/data");
        assert!(mount.read_only);
    }

    #[test]
    fn parses_port_mapping() {
        let mapping = PortMapping::from_str("8080:80/udp").unwrap();
        assert_eq!(mapping.listen_host, "0.0.0.0");
        assert_eq!(mapping.host, 8080);
        assert_eq!(mapping.guest, 80);
        assert_eq!(mapping.protocol, "udp");
    }

    #[test]
    fn parses_port_mapping_with_explicit_listen_host() {
        let mapping = PortMapping::from_str("127.0.0.1:8080:80").unwrap();
        assert_eq!(mapping.listen_host, "127.0.0.1");
        assert_eq!(mapping.host, 8080);
        assert_eq!(mapping.guest, 80);
        assert_eq!(mapping.protocol, "tcp");
    }

    #[test]
    fn deserializes_legacy_port_mapping_without_listen_host() {
        let mapping: PortMapping =
            serde_json::from_str(r#"{"host":8080,"guest":80,"protocol":"tcp"}"#).unwrap();
        assert_eq!(mapping.listen_host, "0.0.0.0");
        assert_eq!(mapping.host, 8080);
        assert_eq!(mapping.guest, 80);
    }

    #[test]
    fn sanitizes_image_name() {
        assert_eq!(
            default_name_from_image("ghcr.io/example/my-image:latest"),
            "ghcr-io-example-my-image-latest"
        );
    }
}
