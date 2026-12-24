# remote-access-rs

Cross-platform device-to-device remote access in Rust. Two modes: game streaming (low latency, high FPS) and remote desktop (RustDesk-style control with clipboard/file transfer).

## Architecture

```
crates/
  protocol/   Wire format, message types, stats tracking
  network/    QUIC transport (quinn), LAN discovery, TLS, topology detection
  capture/    Screen capture via scrap (cross-platform)
  codec/      Video encode/decode (raw passthrough; H264/H265 stubs)
  input/      OS-level input injection (mouse, keyboard, touch → mouse)
  auth/       Device identity, pairing, HMAC challenge-response
  relay/      Rendezvous/relay server for internet connections
  desktop/    Clipboard sync via arboard
  host/       Host-side session manager (capture → encode → send)
  client/     Client-side session manager (recv → decode → display)
  cli/        CLI binary tying everything together
```

### Network auto-detection

On connect, the client probes the target to determine:

- **Same network** (private IP, same /24 subnet): direct QUIC, raw frames if RTT < 2ms, H264 otherwise. Maximum quality, minimum latency.
- **Different network**: UDP hole-punching first, relay fallback. H264/H265 encoding, adaptive bitrate, lower FPS ceiling.

Use `remote-access probe <host:port>` to see what the client would choose.

### Transport

QUIC (via quinn) over UDP with TLS 1.3. Self-signed certs for transport encryption; app-level HMAC auth for device identity. ALPN protocol `ra/1`.

### Auth flow

1. First connection: auto-pair on LAN — host generates shared secret, sends to client
2. Subsequent connections: challenge-response with HMAC-SHA256

## Build

### Prerequisites

- Rust 1.83+ (`rustup update`)
- macOS: Xcode command line tools (`xcode-select --install`)
- Windows: Visual Studio build tools
- Linux: `libx11-dev libxcb1-dev libxrandr-dev` (for scrap)

### Compile

```bash
cargo build --release
```

Binary at `target/release/remote-access`.

### Cross-compile for Windows (from macOS)

```bash
rustup target add x86_64-pc-windows-msvc
cargo build --release --target x86_64-pc-windows-msvc
```

## Usage

### Host (share your screen)

```bash
# Start hosting on default port 9876
remote-access host

# Custom settings
remote-access host --bind 0.0.0.0:9876 --display 0 --fps 60 --name "My PC"

# Disable input injection (view only)
remote-access host --no-input
```

### Client (connect to a host)

```bash
# Remote desktop mode (auto-detects network, adapts settings)
remote-access connect 192.168.1.100:9876

# Game streaming mode (prefers 60fps, low latency)
remote-access connect 192.168.1.100:9876 --mode game

# Manual settings (disables auto-detect)
remote-access connect 192.168.1.100:9876 --fps 30 --width 1280 --height 720
```

### Discover hosts on LAN

```bash
remote-access discover
remote-access discover --timeout 5
```

### Probe network path

```bash
remote-access probe 192.168.1.100:9876
```

Output:
```
Network topology : SameNetwork
Transport method : DirectQuic
Estimated RTT    : 0.4 ms
Recommended codec: Raw
Recommended rate : 50000 kbps
Recommended FPS  : 60
```

### Device management

```bash
remote-access pair list
remote-access pair remove <device-id>
remote-access displays
```

### Relay server

```bash
remote-access relay --port 9877
```

## Manual test steps

### LAN streaming
1. Start host: `remote-access host` on machine A
2. Discover: `remote-access discover` on machine B
3. Connect: `remote-access connect <A-ip>:9876 --mode game`
4. Verify: stats print every 60 frames showing FPS, latency, bitrate

### Internet connection
1. Run relay: `remote-access relay` on a reachable server
2. Start host: `remote-access host` on machine A
3. Connect: `remote-access connect <public-ip>:9876`
4. Verify: topology shows DifferentNetwork, codec adapts to H264/H265

### Desktop control
1. Host with input: `remote-access host`
2. Connect desktop: `remote-access connect <ip>:9876 --mode desktop`
3. Input events are forwarded (mouse, keyboard)

### Reconnect
1. Establish connection, then kill host
2. Restart host
3. Client auto-paired on first connect; re-auth uses stored secret

### Security
1. `remote-access pair list` — verify device IDs
2. Remove a device: `remote-access pair remove <id>`
3. Reconnect — should auto-pair again on LAN

## Platform support matrix

| Host \ Client | Windows | macOS | Linux | Android | iOS |
|---------------|---------|-------|-------|---------|-----|
| **Windows**   | Yes     | Yes   | Yes   | Planned | Planned |
| **macOS**     | Yes     | Yes   | Yes   | Planned | Planned |
| **Linux**     | Yes     | Yes   | Yes   | Planned | Planned |
| **Android**   | —       | —     | —     | —       | — |
| **iOS**       | —       | —     | —     | —       | — |

**Notes:**
- Android/iOS as hosts: not feasible due to OS restrictions on screen capture and input injection without root/jailbreak
- Android/iOS as clients: planned, requires native UI (not terminal). The protocol and auth layers are platform-agnostic
- Windows host input injection: implemented via SendInput API
- macOS host input injection: implemented via Core Graphics events (requires Accessibility permission)
- macOS host capture: requires Screen Recording permission in System Settings

## Known limitations

1. **Video codec**: v0.1 uses raw BGRA frames — works well on gigabit LAN, too bandwidth-heavy for WiFi/WAN. H264/H265 encoding stubs are in place; integrate `ffmpeg-next` or platform hardware encoders (VideoToolbox, NVENC, AMF) for production use.
2. **No GUI**: CLI only. A proper viewer needs a window with GPU-accelerated frame display (wgpu/vulkan surface). The `FrameReceiver` trait is the integration point.
3. **Audio**: protocol defined but not captured/forwarded yet. Add via cpal + opus.
4. **File transfer**: protocol defined, not wired into session loop yet.
5. **Gamepad**: protocol defined, needs gilrs integration on client side.
6. **Hole-punching**: basic implementation, needs a proper STUN/TURN integration for reliable NAT traversal.
7. **Relay**: registers devices but doesn't forward traffic yet — needs bidirectional proxying.
8. **Adaptive bitrate**: topology detection sets initial parameters; real-time adaptation (measuring packet loss, adjusting mid-stream) is stubbed.

## Next steps

- [ ] Integrate ffmpeg-next for H264/H265 hardware encoding
- [ ] GPU-accelerated frame display (wgpu viewer)
- [ ] Audio capture and forwarding (cpal + opus)
- [ ] File transfer session
- [ ] Gamepad passthrough (gilrs)
- [ ] Proper STUN/TURN for reliable NAT traversal
- [ ] Android/iOS client apps
- [ ] Persistent config file
- [ ] Connection quality monitoring with mid-stream bitrate adaptation
