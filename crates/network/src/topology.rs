use anyhow::Result;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};
use tracing::{debug, info};

/// Network topology between two peers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkTopology {
    /// Same LAN — direct connection, lowest latency.
    SameNetwork,
    /// Different network — needs relay or hole-punching.
    DifferentNetwork,
}

/// Transport strategy chosen based on topology and measured conditions.
#[derive(Debug, Clone)]
pub struct TransportStrategy {
    pub topology: NetworkTopology,
    pub method: TransportMethod,
    pub estimated_rtt_ms: f64,
    pub recommended_codec: crate::VideoCodecHint,
    pub recommended_bitrate_kbps: u32,
    pub recommended_fps: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportMethod {
    /// Direct QUIC — peer to peer on LAN. Lowest latency.
    DirectQuic,
    /// UDP hole-punch then QUIC — for peers behind NAT.
    HolePunchQuic,
    /// Relay via a rendezvous server — fallback when hole-punch fails.
    RelayedQuic,
}

/// Codec recommendation based on network conditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodecHint {
    /// Raw BGRA — zero encode/decode latency, only viable on fast LAN.
    Raw,
    /// H264 — good compression, universal hardware support.
    H264,
    /// H265 — better compression for WAN, slightly higher encode cost.
    H265,
}

/// Detect whether the target address is on the same local network.
pub fn detect_topology(target: SocketAddr) -> NetworkTopology {
    let target_ip = target.ip();

    // Check if target is a private/link-local address
    if is_private_ip(&target_ip) {
        // Check if we share a subnet by looking at our local addresses
        if let Ok(local_ip) = get_local_ip_for(target) {
            if same_subnet(&local_ip, &target_ip) {
                return NetworkTopology::SameNetwork;
            }
        }
    }

    // If target is localhost, it's same network
    if target_ip.is_loopback() {
        return NetworkTopology::SameNetwork;
    }

    NetworkTopology::DifferentNetwork
}

/// Measure RTT to a target using a quick UDP probe.
pub fn measure_rtt(target: SocketAddr) -> Result<Duration> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;

    let probe = b"PING";
    let start = Instant::now();
    socket.send_to(probe, target)?;

    let mut buf = [0u8; 64];
    match socket.recv_from(&mut buf) {
        Ok(_) => Ok(start.elapsed()),
        Err(_) => {
            // No response — estimate based on topology
            Ok(Duration::from_millis(50))
        }
    }
}

/// Choose the optimal transport strategy for a given target.
pub fn choose_strategy(target: SocketAddr) -> TransportStrategy {
    let topology = detect_topology(target);

    // Try to measure actual RTT
    let rtt = measure_rtt(target).unwrap_or(Duration::from_millis(100));
    let rtt_ms = rtt.as_secs_f64() * 1000.0;

    let (method, codec, bitrate, fps) = match topology {
        NetworkTopology::SameNetwork => {
            if rtt_ms < 2.0 {
                // Sub-2ms LAN: raw frames are viable, maximum quality
                (
                    TransportMethod::DirectQuic,
                    VideoCodecHint::Raw,
                    50_000, // 50 Mbps — raw BGRA at 1080p is ~500 MB/s, but with LAN gig we can do reduced
                    60,
                )
            } else if rtt_ms < 10.0 {
                // Fast LAN but not fast enough for raw
                (
                    TransportMethod::DirectQuic,
                    VideoCodecHint::H264,
                    20_000,
                    60,
                )
            } else {
                // Slow LAN or WiFi
                (
                    TransportMethod::DirectQuic,
                    VideoCodecHint::H264,
                    10_000,
                    30,
                )
            }
        }
        NetworkTopology::DifferentNetwork => {
            if rtt_ms < 30.0 {
                // Close WAN — good quality possible
                (
                    TransportMethod::HolePunchQuic,
                    VideoCodecHint::H264,
                    10_000,
                    60,
                )
            } else if rtt_ms < 100.0 {
                // Medium WAN
                (
                    TransportMethod::HolePunchQuic,
                    VideoCodecHint::H265,
                    5_000,
                    30,
                )
            } else {
                // High latency — relay, aggressive compression
                (
                    TransportMethod::RelayedQuic,
                    VideoCodecHint::H265,
                    3_000,
                    30,
                )
            }
        }
    };

    let strategy = TransportStrategy {
        topology,
        method,
        estimated_rtt_ms: rtt_ms,
        recommended_codec: codec,
        recommended_bitrate_kbps: bitrate,
        recommended_fps: fps,
    };

    info!(
        "Network: {:?} | Method: {:?} | RTT: {:.1}ms | Codec: {:?} | {}kbps @{}fps",
        strategy.topology,
        strategy.method,
        strategy.estimated_rtt_ms,
        strategy.recommended_codec,
        strategy.recommended_bitrate_kbps,
        strategy.recommended_fps,
    );

    strategy
}

/// Attempt UDP hole-punching between two peers via a rendezvous point.
pub async fn hole_punch(
    local_port: u16,
    remote_public: SocketAddr,
    stun_responses: &[SocketAddr],
) -> Result<UdpSocket> {
    let socket = UdpSocket::bind(format!("0.0.0.0:{}", local_port))?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;

    // Send punching packets to remote's public address
    let punch = b"PUNCH";
    for _ in 0..10 {
        socket.send_to(punch, remote_public)?;
        std::thread::sleep(Duration::from_millis(100));
    }

    // Wait for a response
    let mut buf = [0u8; 64];
    match socket.recv_from(&mut buf) {
        Ok((n, addr)) => {
            info!("Hole punch succeeded: {} responded", addr);
            Ok(socket)
        }
        Err(e) => {
            debug!("Hole punch failed: {}, falling back to relay", e);
            Err(anyhow::anyhow!("hole punch failed"))
        }
    }
}

fn is_private_ip(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private() || v4.is_link_local() || v4.is_loopback()
        }
        IpAddr::V6(v6) => {
            // fe80::/10 link-local, fc00::/7 unique local
            let segments = v6.segments();
            (segments[0] & 0xffc0) == 0xfe80 || (segments[0] & 0xfe00) == 0xfc00 || v6.is_loopback()
        }
    }
}

fn same_subnet(a: &IpAddr, b: &IpAddr) -> bool {
    match (a, b) {
        (IpAddr::V4(a4), IpAddr::V4(b4)) => {
            let a_oct = a4.octets();
            let b_oct = b4.octets();
            // /24 subnet check — covers most home/office networks
            a_oct[0] == b_oct[0] && a_oct[1] == b_oct[1] && a_oct[2] == b_oct[2]
        }
        (IpAddr::V6(a6), IpAddr::V6(b6)) => {
            // /64 prefix match
            let a_seg = a6.segments();
            let b_seg = b6.segments();
            a_seg[..4] == b_seg[..4]
        }
        _ => false,
    }
}

/// Get the local IP that would be used to reach a target.
fn get_local_ip_for(target: SocketAddr) -> Result<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.connect(target)?;
    Ok(socket.local_addr()?.ip())
}

/// Get all local network interfaces' IPs.
pub fn get_local_ips() -> Vec<IpAddr> {
    // ponytail: use the UDP connect trick for the primary IP.
    // Full interface enumeration needs if_addrs crate — add when multi-NIC matters.
    let mut ips = Vec::new();
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
        // Connect to a public address (doesn't send anything) to get default route IP
        if socket.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = socket.local_addr() {
                if !addr.ip().is_unspecified() {
                    ips.push(addr.ip());
                }
            }
        }
    }
    ips
}

/// STUN-like: discover our public IP by sending to a known server.
/// Returns the reflexive address the server saw.
pub async fn discover_public_address(stun_server: SocketAddr) -> Result<SocketAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;

    // Minimal STUN binding request (RFC 5389)
    // ponytail: proper STUN client when NAT traversal is production-ready.
    // For now, a simple echo protocol with a rendezvous server.
    let request = b"STUN_DISCOVER";
    socket.send_to(request, stun_server)?;

    let mut buf = [0u8; 256];
    let (n, _) = socket.recv_from(&mut buf)?;
    let response = std::str::from_utf8(&buf[..n])?;

    // Expected response: "REFLECTED:<ip>:<port>"
    if let Some(addr_str) = response.strip_prefix("REFLECTED:") {
        let addr: SocketAddr = addr_str.parse()?;
        Ok(addr)
    } else {
        Err(anyhow::anyhow!("unexpected STUN response"))
    }
}
