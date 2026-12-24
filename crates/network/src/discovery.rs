use anyhow::Result;
use ra_protocol::DISCOVERY_PORT;
use serde::{Deserialize, Serialize};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::Duration;
use tracing::{debug, warn};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryAnnounce {
    pub device_name: String,
    pub device_id: String,
    pub port: u16,
    pub capabilities: Vec<String>,
}

/// Broadcast presence on the LAN.
pub fn announce(info: &DiscoveryAnnounce) -> Result<()> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_broadcast(true)?;
    let data = serde_json::to_vec(info)?;
    let broadcast = SocketAddrV4::new(Ipv4Addr::BROADCAST, DISCOVERY_PORT);
    socket.send_to(&data, broadcast)?;
    debug!("Sent discovery announce");
    Ok(())
}

/// Listen for discovery announces on the LAN. Blocking, returns on first found or timeout.
pub fn discover(timeout: Duration) -> Result<Vec<(DiscoveryAnnounce, SocketAddr)>> {
    let socket = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT))?;
    socket.set_read_timeout(Some(timeout))?;
    let mut results = Vec::new();
    let mut buf = [0u8; 4096];
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        match socket.recv_from(&mut buf) {
            Ok((n, addr)) => {
                if let Ok(announce) = serde_json::from_slice::<DiscoveryAnnounce>(&buf[..n]) {
                    debug!("Discovered {} at {}", announce.device_name, addr);
                    results.push((announce, addr));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) => {
                warn!("Discovery recv error: {}", e);
                break;
            }
        }
    }
    Ok(results)
}
