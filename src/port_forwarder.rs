use std::collections::HashMap;
use std::fs;
use std::io;
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};

use crate::cli::PortForwarderArgs;
use crate::model::PortMapping;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortForwarderSpec {
    pub vm_name: String,
    pub guest_ip: String,
    pub ports: Vec<PortMapping>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PortForwarderReady {
    pub ok: bool,
    pub error: Option<String>,
}

pub fn run_from_args(args: PortForwarderArgs) -> Result<()> {
    let spec_bytes =
        fs::read(&args.spec).with_context(|| format!("failed to read {}", args.spec.display()))?;
    let spec: PortForwarderSpec = serde_json::from_slice(&spec_bytes)
        .with_context(|| format!("failed to parse {}", args.spec.display()))?;

    let result = run(spec);
    let ready = match &result {
        Ok(()) => PortForwarderReady {
            ok: true,
            error: None,
        },
        Err(err) => PortForwarderReady {
            ok: false,
            error: Some(format!("{err:#}")),
        },
    };
    fs::write(&args.ready_file, serde_json::to_vec_pretty(&ready)?)
        .with_context(|| format!("failed to write {}", args.ready_file.display()))?;
    result
}

fn run(spec: PortForwarderSpec) -> Result<()> {
    let guest_ip = spec
        .guest_ip
        .parse::<Ipv4Addr>()
        .with_context(|| format!("invalid guest IPv4 address '{}'", spec.guest_ip))?;

    let mut handles = Vec::new();
    for mapping in spec.ports {
        match mapping.protocol.as_str() {
            "tcp" => handles.push(start_tcp_forwarder(guest_ip, mapping)?),
            "udp" => handles.push(start_udp_forwarder(guest_ip, mapping)?),
            other => return Err(anyhow!("unsupported port mapping protocol '{other}'")),
        }
    }

    let _handles = handles;
    loop {
        thread::sleep(Duration::from_secs(60));
    }
}

fn start_tcp_forwarder(guest_ip: Ipv4Addr, mapping: PortMapping) -> Result<thread::JoinHandle<()>> {
    let listen_ip = mapping
        .listen_host
        .parse::<Ipv4Addr>()
        .with_context(|| format!("invalid listen host '{}'", mapping.listen_host))?;
    let listen_addr = SocketAddrV4::new(listen_ip, mapping.host);
    let listener = TcpListener::bind(listen_addr).with_context(|| {
        format!(
            "failed to bind tcp {}:{} for guest port {}",
            mapping.listen_host, mapping.host, mapping.guest
        )
    })?;

    Ok(thread::spawn(move || {
        for incoming in listener.incoming() {
            let inbound = match incoming {
                Ok(stream) => stream,
                Err(_) => continue,
            };

            let target = SocketAddrV4::new(guest_ip, mapping.guest);
            thread::spawn(move || {
                if let Ok(outbound) = TcpStream::connect(target) {
                    let _ = proxy_tcp(inbound, outbound);
                }
            });
        }
    }))
}

fn proxy_tcp(mut inbound: TcpStream, mut outbound: TcpStream) -> io::Result<()> {
    inbound.set_nodelay(true)?;
    outbound.set_nodelay(true)?;

    let mut inbound_read = inbound.try_clone()?;
    let mut outbound_write = outbound.try_clone()?;
    let left = thread::spawn(move || {
        let _ = io::copy(&mut inbound_read, &mut outbound_write);
        let _ = outbound_write.shutdown(Shutdown::Write);
    });

    let _ = io::copy(&mut outbound, &mut inbound);
    let _ = inbound.shutdown(Shutdown::Write);
    let _ = left.join();
    Ok(())
}

fn start_udp_forwarder(guest_ip: Ipv4Addr, mapping: PortMapping) -> Result<thread::JoinHandle<()>> {
    let listen_ip = mapping
        .listen_host
        .parse::<Ipv4Addr>()
        .with_context(|| format!("invalid listen host '{}'", mapping.listen_host))?;
    let host_addr = SocketAddrV4::new(listen_ip, mapping.host);
    let host_socket = UdpSocket::bind(host_addr).with_context(|| {
        format!(
            "failed to bind udp {}:{} for guest port {}",
            mapping.listen_host, mapping.host, mapping.guest
        )
    })?;
    host_socket
        .set_nonblocking(false)
        .context("failed to configure UDP host socket")?;

    let guest_addr = SocketAddr::V4(SocketAddrV4::new(guest_ip, mapping.guest));
    let host_socket = Arc::new(host_socket);
    let sessions = Arc::new(Mutex::new(HashMap::<SocketAddr, UdpSocket>::new()));

    Ok(thread::spawn(move || {
        let mut buffer = [0u8; 65535];

        loop {
            let (size, client_addr) = match host_socket.recv_from(&mut buffer) {
                Ok(received) => received,
                Err(_) => continue,
            };

            let backend = {
                let mut sessions = match sessions.lock() {
                    Ok(guard) => guard,
                    Err(_) => continue,
                };

                if let Some(existing) = sessions.get(&client_addr) {
                    existing.try_clone().ok()
                } else {
                    match new_udp_session(Arc::clone(&host_socket), client_addr, guest_addr) {
                        Ok(socket) => {
                            let clone = socket.try_clone().ok();
                            sessions.insert(client_addr, socket);
                            clone
                        }
                        Err(_) => None,
                    }
                }
            };

            if let Some(backend) = backend {
                let _ = backend.send(&buffer[..size]);
            }
        }
    }))
}

fn new_udp_session(
    host_socket: Arc<UdpSocket>,
    client_addr: SocketAddr,
    guest_addr: SocketAddr,
) -> Result<UdpSocket> {
    let backend = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0))
        .context("failed to bind UDP backend socket")?;
    backend
        .connect(guest_addr)
        .context("failed to connect UDP backend socket")?;

    let reader = backend
        .try_clone()
        .context("failed to clone UDP backend socket")?;
    thread::spawn(move || {
        let mut buffer = [0u8; 65535];
        loop {
            let size = match reader.recv(&mut buffer) {
                Ok(size) => size,
                Err(_) => break,
            };
            let _ = host_socket.send_to(&buffer[..size], client_addr);
        }
    });

    Ok(backend)
}

#[cfg(test)]
mod tests {
    use super::start_tcp_forwarder;
    use crate::model::PortMapping;
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
    use std::thread;
    use std::time::Duration;

    #[test]
    fn tcp_forwarder_relays_bytes() {
        let guest_port = reserve_port();
        let host_port = reserve_port();

        let backend =
            TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, guest_port)).unwrap();
        thread::spawn(move || {
            let (mut stream, _) = backend.accept().unwrap();
            let mut request = [0u8; 4];
            stream.read_exact(&mut request).unwrap();
            assert_eq!(&request, b"ping");
            stream.write_all(b"pong").unwrap();
        });

        let mapping = PortMapping {
            listen_host: String::from("127.0.0.1"),
            host: host_port,
            guest: guest_port,
            protocol: String::from("tcp"),
        };
        let _forwarder = start_tcp_forwarder(Ipv4Addr::LOCALHOST, mapping).unwrap();
        thread::sleep(Duration::from_millis(150));

        let mut client =
            TcpStream::connect(SocketAddrV4::new(Ipv4Addr::LOCALHOST, host_port)).unwrap();
        client.write_all(b"ping").unwrap();
        let mut response = [0u8; 4];
        client.read_exact(&mut response).unwrap();
        assert_eq!(&response, b"pong");
    }

    fn reserve_port() -> u16 {
        TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }
}
