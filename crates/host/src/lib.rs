use anyhow::Result;
use ra_auth::AuthStore;
use ra_capture::ScreenCapture;
use ra_codec::Encoder;
use ra_protocol::*;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, Mutex};
use tracing::{error, info, warn};

pub struct HostConfig {
    pub listen_addr: SocketAddr,
    pub device_name: String,
    pub auth_store_path: std::path::PathBuf,
    pub display_index: usize,
    pub max_fps: u32,
    pub allow_input: bool,
    pub allow_clipboard: bool,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            listen_addr: format!("0.0.0.0:{}", DEFAULT_PORT).parse().unwrap(),
            device_name: hostname(),
            auth_store_path: default_auth_path(),
            display_index: 0,
            max_fps: 60,
            allow_input: true,
            allow_clipboard: true,
        }
    }
}

pub async fn run_host(config: HostConfig) -> Result<()> {
    let auth_store = AuthStore::load_or_create(config.auth_store_path.clone(), &config.device_name)?;
    let auth_store = Arc::new(Mutex::new(auth_store));

    // Start LAN discovery announcer
    let device_name = config.device_name.clone();
    let device_id = auth_store.lock().await.identity.device_id.clone();
    let port = config.listen_addr.port();
    tokio::task::spawn_blocking(move || {
        loop {
            let _ = ra_network::announce(&ra_network::DiscoveryAnnounce {
                device_name: device_name.clone(),
                device_id: device_id.clone(),
                port,
                capabilities: vec![
                    "game_streaming".into(),
                    "remote_desktop".into(),
                    "clipboard".into(),
                    "file_transfer".into(),
                ],
            });
            std::thread::sleep(Duration::from_secs(5));
        }
    });

    let endpoint = ra_network::listen(config.listen_addr).await?;
    info!("Host '{}' ready on {}", config.device_name, config.listen_addr);

    let (shutdown_tx, _) = broadcast::channel::<()>(1);

    while let Some(incoming) = endpoint.accept().await {
        let auth = auth_store.clone();
        let cfg = HostSessionConfig {
            display_index: config.display_index,
            max_fps: config.max_fps,
            allow_input: config.allow_input,
            allow_clipboard: config.allow_clipboard,
            device_name: config.device_name.clone(),
        };
        let _shutdown_rx = shutdown_tx.subscribe();

        tokio::spawn(async move {
            match incoming.await {
                Ok(conn) => {
                    let remote = conn.remote_address();
                    info!("Client connected from {}", remote);
                    if let Err(e) = handle_session(conn, auth, cfg).await {
                        error!("Session with {} ended: {}", remote, e);
                    }
                }
                Err(e) => warn!("Incoming connection failed: {}", e),
            }
        });
    }

    Ok(())
}

struct HostSessionConfig {
    display_index: usize,
    max_fps: u32,
    allow_input: bool,
    allow_clipboard: bool,
    device_name: String,
}

async fn handle_session(
    conn: quinn::Connection,
    auth: Arc<Mutex<AuthStore>>,
    config: HostSessionConfig,
) -> Result<()> {
    let mut transport = ra_network::Transport::accept_stream(conn).await?;
    let _remote = transport.remote_address();

    // 1. Handshake
    let hello = match transport.recv().await? {
        Some(Message::Hello(h)) => h,
        other => anyhow::bail!("expected Hello, got {:?}", other),
    };
    info!("Client: {} ({})", hello.device_name, hello.device_id);

    let auth_store = auth.lock().await;
    let ack = HelloAck {
        version: PROTOCOL_VERSION,
        device_name: config.device_name.clone(),
        device_id: auth_store.identity.device_id.clone(),
        capabilities: vec![
            Capability::GameStreaming,
            Capability::RemoteDesktop,
            Capability::Clipboard,
            Capability::AudioForward,
        ],
    };
    transport.send(&Message::HelloAck(ack)).await?;

    // 2. Auth — if device is paired, challenge/response; otherwise auto-pair for now
    let is_paired = auth_store.paired_devices.contains_key(&hello.device_id);
    drop(auth_store);

    if !is_paired {
        // Auto-pair for LAN connections (ponytail: add manual approval UI later)
        info!("Auto-pairing device {} ({})", hello.device_name, hello.device_id);
        let mut store = auth.lock().await;
        let secret = store.pair_device(&hello.device_id, &hello.device_name)?;
        // Send the secret to the client so it can respond to future challenges
        transport
            .send(&Message::AuthResult(AuthResult {
                success: true,
                reason: Some(format!("paired:{}", secret)),
            }))
            .await?;
    } else {
        let nonce = ra_auth::generate_nonce();
        transport
            .send(&Message::AuthChallenge(AuthChallenge {
                nonce: nonce.clone(),
                method: AuthMethod::PreSharedKey,
            }))
            .await?;

        let proof = match transport.recv().await? {
            Some(Message::AuthResponse(r)) => r.proof,
            other => anyhow::bail!("expected AuthResponse, got {:?}", other),
        };

        let store = auth.lock().await;
        let valid = store.verify_challenge(&hello.device_id, &nonce, &proof)?;
        transport
            .send(&Message::AuthResult(AuthResult {
                success: valid,
                reason: if valid { None } else { Some("auth failed".into()) },
            }))
            .await?;
        if !valid {
            anyhow::bail!("authentication failed for {}", hello.device_id);
        }
    }

    // 3. Wait for session config
    let session_config = match transport.recv().await? {
        Some(Message::StartSession(c)) => c,
        other => anyhow::bail!("expected StartSession, got {:?}", other),
    };
    info!("Session mode: {:?}", session_config.mode);

    // Send display info
    let displays = ra_capture::list_displays()?;
    transport
        .send(&Message::DisplayInfo(DisplayInfo { displays }))
        .await?;

    transport
        .send(&Message::SessionAck(SessionAck {
            accepted: true,
            reason: None,
            actual_config: Some(session_config.clone()),
        }))
        .await?;

    // 4. Run capture + input loop
    let frame_interval = Duration::from_micros(1_000_000 / config.max_fps as u64);
    let video_codec = session_config.video.codec;
    let video_bitrate = session_config.video.bitrate_kbps;
    let max_fps = config.max_fps;

    let (frame_tx, mut frame_rx) = mpsc::channel::<ra_codec::EncodedFrame>(2);

    // Capture thread (blocking — screen capture uses OS APIs)
    let display_idx = config.display_index;
    let capture_handle = tokio::task::spawn_blocking(move || -> Result<()> {
        let mut capturer = match ScreenCapture::new(display_idx) {
            Ok(c) => c,
            Err(e) => {
                tracing::error!("Screen capture failed: {}", e);
                tracing::error!("On macOS: grant Screen Recording permission in System Settings > Privacy & Security > Screen Recording");
                tracing::error!("Add your terminal app (Terminal.app, iTerm, or the app running this binary) to the list");
                return Err(e);
            }
        };
        let mut encoder = Encoder::with_params(
            video_codec,
            capturer.width(),
            capturer.height(),
            max_fps,
            video_bitrate,
        );
        loop {
            let frame_start = Instant::now();
            if let Some(bgra) = capturer.grab_wait(Duration::from_millis(50))? {
                let encoded = encoder.encode(&bgra)?;
                if encoded.data.is_empty() {
                    continue; // encoder buffering
                }
                if frame_tx.blocking_send(encoded).is_err() {
                    break;
                }
            }
            let elapsed = frame_start.elapsed();
            if elapsed < frame_interval {
                std::thread::sleep(frame_interval - elapsed);
            }
        }
        Ok(())
    });

    // Send frames
    let _send_handle = {
        let mut transport_send = transport;
        let requested_codec = video_codec;
        tokio::spawn(async move {
            let mut seq = 0u64;
            let start = Instant::now();
            while let Some(encoded) = frame_rx.recv().await {
                seq += 1;
                let frame = VideoFrameHeader {
                    sequence: seq,
                    timestamp_us: start.elapsed().as_micros() as u64,
                    width: 0,
                    height: 0,
                    codec: requested_codec,
                    is_keyframe: encoded.is_keyframe,
                    data_len: encoded.data.len() as u32,
                    data: encoded.data,
                };
                if let Err(e) = transport_send.send(&Message::VideoFrame(frame)).await {
                    error!("Failed to send frame: {}", e);
                    break;
                }
            }
        })
    };

    capture_handle.await??;
    Ok(())
}

fn hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "unknown-host".into())
}

fn default_auth_path() -> std::path::PathBuf {
    dirs_path().join("auth.json")
}

fn dirs_path() -> std::path::PathBuf {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".into());
    std::path::PathBuf::from(home).join(".remote-access")
}
