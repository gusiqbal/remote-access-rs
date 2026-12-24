use anyhow::Result;
use ra_auth::AuthStore;
use ra_codec::Decoder;
use ra_protocol::*;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::{info, warn};

pub struct ClientConfig {
    pub host_addr: SocketAddr,
    pub device_name: String,
    pub auth_store_path: std::path::PathBuf,
    pub mode: SessionMode,
    pub video: VideoConfig,
    /// Auto-detect network topology and adapt transport.
    pub auto_detect: bool,
}

impl ClientConfig {
    pub fn game_streaming(host_addr: SocketAddr) -> Self {
        Self {
            host_addr,
            device_name: client_hostname(),
            auth_store_path: default_auth_path(),
            mode: SessionMode::GameStreaming,
            auto_detect: true,
            video: VideoConfig {
                width: 1920,
                height: 1080,
                max_fps: 60,
                codec: VideoCodec::Raw,
                bitrate_kbps: 20000,
                adaptive_bitrate: true,
            },
        }
    }

    pub fn remote_desktop(host_addr: SocketAddr) -> Self {
        Self {
            host_addr,
            device_name: client_hostname(),
            auth_store_path: default_auth_path(),
            mode: SessionMode::RemoteDesktop,
            auto_detect: true,
            video: VideoConfig {
                width: 1920,
                height: 1080,
                max_fps: 30,
                codec: VideoCodec::Raw,
                bitrate_kbps: 5000,
                adaptive_bitrate: true,
            },
        }
    }

    /// Auto-detect network conditions and adapt video config for optimal latency.
    pub fn apply_auto_detect(&mut self) {
        if !self.auto_detect {
            return;
        }
        let strategy = ra_network::choose_strategy(self.host_addr);
        info!(
            "Auto-detected: {:?} via {:?} (RTT ~{:.0}ms)",
            strategy.topology, strategy.method, strategy.estimated_rtt_ms
        );

        self.video.codec = match strategy.recommended_codec {
            ra_network::VideoCodecHint::Raw => VideoCodec::Raw,
            ra_network::VideoCodecHint::H264 => VideoCodec::H264,
            ra_network::VideoCodecHint::H265 => VideoCodec::H265,
        };
        self.video.bitrate_kbps = strategy.recommended_bitrate_kbps;
        self.video.max_fps = strategy.recommended_fps;
    }
}

/// Frame receiver callback — implement this to display frames.
pub trait FrameReceiver: Send + Sync {
    fn on_frame(&self, width: u32, height: u32, bgra: &[u8], stats: &FrameStats);
    fn on_display_info(&self, displays: &[DisplayDesc]);
    fn on_clipboard(&self, data: &ClipboardData);
    fn on_disconnect(&self, reason: &str);
}

#[derive(Debug, Clone)]
pub struct FrameStats {
    pub fps: f64,
    pub latency_ms: f64,
    pub bitrate_kbps: u32,
    pub frame_number: u64,
}

pub async fn run_client(
    config: ClientConfig,
    receiver: Arc<dyn FrameReceiver>,
) -> Result<()> {
    run_client_with_input(config, receiver, None).await
}

pub async fn run_client_with_input(
    mut config: ClientConfig,
    receiver: Arc<dyn FrameReceiver>,
    input_rx: Option<tokio::sync::mpsc::Receiver<InputEvent>>,
) -> Result<()> {
    // Auto-detect network topology and adapt
    config.apply_auto_detect();

    let auth_store = AuthStore::load_or_create(config.auth_store_path, &config.device_name)?;
    let auth_store = Arc::new(Mutex::new(auth_store));

    info!("Connecting to host at {}...", config.host_addr);
    let conn = ra_network::connect(config.host_addr).await?;
    let mut transport = ra_network::Transport::from_connection(conn).await?;
    info!("Connected to {}", config.host_addr);

    // 1. Hello
    let store = auth_store.lock().await;
    let hello = Hello {
        version: PROTOCOL_VERSION,
        device_name: config.device_name.clone(),
        device_id: store.identity.device_id.clone(),
        capabilities: vec![Capability::GameStreaming, Capability::RemoteDesktop],
    };
    drop(store);
    transport.send(&Message::Hello(hello.clone())).await?;

    // 2. Receive HelloAck
    let host_info = match transport.recv().await? {
        Some(Message::HelloAck(ack)) => {
            info!("Host: {} ({})", ack.device_name, ack.device_id);
            ack
        }
        other => anyhow::bail!("expected HelloAck, got {:?}", other),
    };

    // 3. Auth
    match transport.recv().await? {
        Some(Message::AuthResult(result)) => {
            if result.success {
                // Auto-paired, save the secret
                if let Some(reason) = &result.reason {
                    if let Some(secret) = reason.strip_prefix("paired:") {
                        let mut store = auth_store.lock().await;
                        let paired = ra_auth::PairedDevice {
                            device_id: host_info.device_id.clone(),
                            device_name: host_info.device_name.clone(),
                            shared_secret: secret.to_string(),
                        };
                        store
                            .paired_devices
                            .insert(host_info.device_id.clone(), paired);
                        store.save()?;
                        info!("Paired with host");
                    }
                }
            } else {
                anyhow::bail!("auth rejected: {:?}", result.reason);
            }
        }
        Some(Message::AuthChallenge(challenge)) => {
            let store = auth_store.lock().await;
            let proof =
                store.create_challenge_response(&host_info.device_id, &challenge.nonce)?;
            drop(store);
            transport
                .send(&Message::AuthResponse(AuthResponse { proof }))
                .await?;
            match transport.recv().await? {
                Some(Message::AuthResult(r)) if r.success => {
                    info!("Authenticated with host");
                }
                Some(Message::AuthResult(r)) => {
                    anyhow::bail!("auth failed: {:?}", r.reason);
                }
                other => anyhow::bail!("expected AuthResult, got {:?}", other),
            }
        }
        other => anyhow::bail!("expected auth message, got {:?}", other),
    }

    // 4. Send session config
    let session_config = SessionConfig {
        mode: config.mode,
        video: config.video.clone(),
        audio: None,
        input_enabled: true,
        clipboard_sync: true,
        display_index: 0,
    };
    transport
        .send(&Message::StartSession(session_config))
        .await?;

    // 5. Receive display info and session ack
    loop {
        match transport.recv().await? {
            Some(Message::DisplayInfo(info)) => {
                receiver.on_display_info(&info.displays);
            }
            Some(Message::SessionAck(ack)) => {
                if !ack.accepted {
                    anyhow::bail!("session rejected: {:?}", ack.reason);
                }
                info!("Session started");
                break;
            }
            other => {
                warn!("Unexpected message during setup: {:?}", other);
            }
        }
    }

    // 6. Receive frames + forward input
    let mut stats_tracker = ra_protocol::StatsTracker::new(2);
    let mut decoder = Decoder::new(config.video.codec, config.video.width, config.video.height);
    let mut frame_count = 0u64;
    let mut input_rx = input_rx;

    loop {
        tokio::select! {
            msg = transport.recv() => {
                match msg? {
                    Some(Message::VideoFrame(header)) => {
                        frame_count += 1;
                        stats_tracker.record_frame();
                        stats_tracker.record_bytes(header.data.len() as u64);
                        let bgra = decoder.decode(&header.data)?;
                        let stats = FrameStats {
                            fps: stats_tracker.fps(),
                            latency_ms: stats_tracker.avg_latency_ms(),
                            bitrate_kbps: stats_tracker.bitrate_kbps(),
                            frame_number: frame_count,
                        };
                        receiver.on_frame(header.width, header.height, &bgra, &stats);
                    }
                    Some(Message::ClipboardSync(data)) => {
                        receiver.on_clipboard(&data);
                    }
                    Some(Message::StopSession) => {
                        info!("Host ended session");
                        receiver.on_disconnect("host ended session");
                        break;
                    }
                    None => {
                        receiver.on_disconnect("connection closed");
                        break;
                    }
                    Some(msg) => {
                        warn!("Unexpected message: {:?}", msg);
                    }
                }
            }
            Some(input_event) = async {
                match &mut input_rx {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Err(e) = transport.send(&Message::InputEvent(input_event)).await {
                    warn!("Failed to send input: {}", e);
                }
            }
        }
    }

    Ok(())
}

fn client_hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "client".into())
}

fn default_auth_path() -> std::path::PathBuf {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".into());
    std::path::PathBuf::from(home)
        .join(".remote-access")
        .join("auth.json")
}
