mod viewer;

use anyhow::Result;
use clap::{Parser, Subcommand};
use ra_protocol::*;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tracing::info;

#[derive(Parser)]
#[command(name = "remote-access", about = "Cross-platform remote access — game streaming & desktop control")]
struct Cli {
    #[command(subcommand)]
    command: Command,

    /// Log level (trace, debug, info, warn, error)
    #[arg(long, default_value = "info", global = true)]
    log_level: String,
}

#[derive(Subcommand)]
enum Command {
    /// Run as host (share this screen)
    Host {
        /// Listen address
        #[arg(short, long, default_value_t = format!("0.0.0.0:{}", DEFAULT_PORT))]
        bind: String,

        /// Display index to capture
        #[arg(short, long, default_value_t = 0)]
        display: usize,

        /// Max FPS
        #[arg(long, default_value_t = 60)]
        fps: u32,

        /// Device name
        #[arg(long)]
        name: Option<String>,

        /// Disable input injection
        #[arg(long)]
        no_input: bool,

        /// Disable clipboard sync
        #[arg(long)]
        no_clipboard: bool,
    },

    /// Connect to a host
    Connect {
        /// Host address (ip:port)
        host: String,

        /// Session mode
        #[arg(short, long, default_value = "desktop")]
        mode: String,

        /// Target FPS (auto-detected if --no-auto)
        #[arg(long)]
        fps: Option<u32>,

        /// Target resolution width
        #[arg(long, default_value_t = 1920)]
        width: u32,

        /// Target resolution height
        #[arg(long, default_value_t = 1080)]
        height: u32,

        /// Device name
        #[arg(long)]
        name: Option<String>,

        /// Disable auto network detection (manual settings only)
        #[arg(long)]
        no_auto: bool,
    },

    /// Probe network path to a host (latency, topology, recommended settings)
    Probe {
        /// Host address (ip:port)
        host: String,
    },

    /// Discover hosts on LAN
    Discover {
        /// Search timeout in seconds
        #[arg(short, long, default_value_t = 3)]
        timeout: u64,
    },

    /// List connected displays
    Displays,

    /// Test screen capture (checks permission)
    TestCapture {
        /// Display index
        #[arg(short, long, default_value_t = 0)]
        display: usize,
    },

    /// Manage paired devices
    Pair {
        #[command(subcommand)]
        action: PairAction,
    },

    /// Run relay server
    Relay {
        /// Listen port
        #[arg(short, long, default_value_t = DEFAULT_PORT + 1)]
        port: u16,
    },

    /// Connect with windowed viewer (shows remote screen)
    View {
        /// Host address (ip:port)
        host: String,

        /// Session mode
        #[arg(short, long, default_value = "desktop")]
        mode: String,

        /// Target resolution width
        #[arg(long, default_value_t = 1920)]
        width: u32,

        /// Target resolution height
        #[arg(long, default_value_t = 1080)]
        height: u32,
    },

    /// Show connection stats
    Status,
}

#[derive(Subcommand)]
enum PairAction {
    /// List paired devices
    List,
    /// Remove a paired device
    Remove {
        /// Device ID to remove
        device_id: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    ra_network::tls::install_crypto_provider();
    let cli = Cli::parse();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(&cli.log_level)),
        )
        .init();

    match cli.command {
        Command::Host {
            bind,
            display: display_idx,
            fps,
            name,
            no_input,
            no_clipboard,
        } => {
            let config = ra_host::HostConfig {
                listen_addr: bind.parse()?,
                device_name: name.unwrap_or_else(|| gethostname()),
                display_index: display_idx,
                max_fps: fps,
                allow_input: !no_input,
                allow_clipboard: !no_clipboard,
                ..Default::default()
            };
            info!("Starting host on {} (display {}, {}fps)", config.listen_addr, display_idx, fps);
            ra_host::run_host(config).await?;
        }

        Command::Connect {
            host,
            mode,
            fps,
            width,
            height,
            name,
            no_auto,
        } => {
            let addr: SocketAddr = host.parse()?;
            let session_mode = match mode.as_str() {
                "game" | "gaming" | "stream" => SessionMode::GameStreaming,
                _ => SessionMode::RemoteDesktop,
            };
            let mut config = match &session_mode {
                SessionMode::GameStreaming => ra_client::ClientConfig::game_streaming(addr),
                SessionMode::RemoteDesktop => ra_client::ClientConfig::remote_desktop(addr),
            };
            config.auto_detect = !no_auto;
            config.video.width = width;
            config.video.height = height;
            if let Some(f) = fps {
                config.video.max_fps = f;
                config.auto_detect = false; // explicit FPS overrides auto
            }
            if let Some(n) = name {
                config.device_name = n;
            }
            config.auth_store_path = default_auth_path();

            println!("Connecting to {} ({:?} mode, {}x{})", addr, session_mode, width, height);
            if config.auto_detect {
                println!("Auto-detecting network conditions...");
            }
            let receiver = Arc::new(CliFrameReceiver);
            ra_client::run_client(config, receiver).await?;
        }

        Command::Probe { host } => {
            let addr: SocketAddr = host.parse()?;
            println!("Probing network path to {}...\n", addr);
            let strategy = ra_network::choose_strategy(addr);
            println!("Network topology : {:?}", strategy.topology);
            println!("Transport method : {:?}", strategy.method);
            println!("Estimated RTT    : {:.1} ms", strategy.estimated_rtt_ms);
            println!("Recommended codec: {:?}", strategy.recommended_codec);
            println!("Recommended rate : {} kbps", strategy.recommended_bitrate_kbps);
            println!("Recommended FPS  : {}", strategy.recommended_fps);
            println!();
            match strategy.topology {
                ra_network::NetworkTopology::SameNetwork => {
                    println!("Same network detected — using direct QUIC for minimum latency.");
                }
                ra_network::NetworkTopology::DifferentNetwork => {
                    println!("Different network detected — will attempt hole-punching, fallback to relay.");
                }
            }
        }

        Command::Discover { timeout } => {
            println!("Searching for hosts on LAN ({timeout}s timeout)...");
            let results = ra_network::discover(std::time::Duration::from_secs(timeout))?;
            if results.is_empty() {
                println!("No hosts found.");
            } else {
                println!("{:<20} {:<20} {:<25} {}", "NAME", "ID", "ADDRESS", "CAPABILITIES");
                for (announce, addr) in &results {
                    println!(
                        "{:<20} {:<20} {:<25} {}",
                        announce.device_name,
                        &announce.device_id[..16.min(announce.device_id.len())],
                        format!("{}:{}", addr.ip(), announce.port),
                        announce.capabilities.join(", "),
                    );
                }
            }
        }

        Command::TestCapture { display: disp_idx } => {
            println!("Testing screen capture on display {}...", disp_idx);
            match ra_capture::ScreenCapture::new(disp_idx) {
                Ok(mut cap) => {
                    println!("Capturer created: {}x{}", cap.width(), cap.height());
                    match cap.grab_wait(std::time::Duration::from_secs(2)) {
                        Ok(Some(frame)) => {
                            println!("Captured frame: {} bytes ({:.1} MB)", frame.len(), frame.len() as f64 / 1_048_576.0);
                            println!("Screen capture is working.");
                        }
                        Ok(None) => println!("No frame within timeout — display may be idle."),
                        Err(e) => println!("Frame grab failed: {}", e),
                    }
                }
                Err(e) => {
                    println!("Screen capture FAILED: {}", e);
                    println!();
                    println!("On macOS, grant Screen Recording permission:");
                    println!("  System Settings > Privacy & Security > Screen Recording");
                    println!("  Add the terminal app running this binary.");
                    println!();
                    println!("Then restart your terminal and try again.");
                }
            }
        }

        Command::Displays => {
            let displays = ra_capture::list_displays()?;
            println!("{:<8} {:<20} {:<12} {}", "INDEX", "NAME", "RESOLUTION", "PRIMARY");
            for d in &displays {
                println!(
                    "{:<8} {:<20} {:<12} {}",
                    d.index,
                    d.name,
                    format!("{}x{}", d.width, d.height),
                    if d.is_primary { "yes" } else { "" },
                );
            }
        }

        Command::Pair { action } => {
            let store = ra_auth::AuthStore::load_or_create(default_auth_path(), &gethostname())?;
            match action {
                PairAction::List => {
                    println!("Device ID: {}", store.identity.device_id);
                    println!("Device Name: {}", store.identity.device_name);
                    println!();
                    if store.paired_devices.is_empty() {
                        println!("No paired devices.");
                    } else {
                        println!("{:<40} {}", "DEVICE ID", "NAME");
                        for (id, device) in &store.paired_devices {
                            println!("{:<40} {}", id, device.device_name);
                        }
                    }
                }
                PairAction::Remove { device_id } => {
                    let mut store = store;
                    if store.paired_devices.remove(&device_id).is_some() {
                        store.save()?;
                        println!("Removed device {}", device_id);
                    } else {
                        println!("Device {} not found", device_id);
                    }
                }
            }
        }

        Command::Relay { port } => {
            let relay = ra_relay::RelayServer::new();
            relay.run(port).await?;
        }

        Command::View { host, mode, width, height } => {
            let addr: SocketAddr = host.parse()?;
            let session_mode = match mode.as_str() {
                "game" | "gaming" | "stream" => SessionMode::GameStreaming,
                _ => SessionMode::RemoteDesktop,
            };
            let mut config = match &session_mode {
                SessionMode::GameStreaming => ra_client::ClientConfig::game_streaming(addr),
                SessionMode::RemoteDesktop => ra_client::ClientConfig::remote_desktop(addr),
            };
            config.video.width = width;
            config.video.height = height;
            config.auth_store_path = default_auth_path();

            let w = width as usize;
            let h = height as usize;
            let receiver = Arc::new(viewer::WindowedReceiver::new(w, h));
            let (input_tx, input_rx) = tokio::sync::mpsc::channel(64);

            let recv_clone = Arc::clone(&receiver);

            // Run window on a separate thread (main thread stays with tokio)
            // On macOS, minifb window must be on the main thread, but tokio::main
            // already occupies it. Use spawn_blocking for the client instead.
            let client_done = Arc::new(AtomicBool::new(false));
            let cd = Arc::clone(&client_done);
            std::thread::spawn(move || {
                let rt = tokio::runtime::Runtime::new().unwrap();
                rt.block_on(async move {
                    if let Err(e) = ra_client::run_client_with_input(config, recv_clone, Some(input_rx)).await {
                        tracing::error!("Client error: {}", e);
                    }
                    cd.store(true, Ordering::Relaxed);
                });
            });

            // Window runs on main thread (macOS requirement)
            viewer::run_window(receiver, input_tx, w, h);
        }

        Command::Status => {
            println!("No active session. Connect to a host first.");
        }
    }

    Ok(())
}

/// CLI frame receiver — prints stats to stdout.
struct CliFrameReceiver;

impl ra_client::FrameReceiver for CliFrameReceiver {
    fn on_frame(&self, _width: u32, _height: u32, _bgra: &[u8], stats: &ra_client::FrameStats) {
        if stats.frame_number % 60 == 0 {
            println!(
                "Frame #{}: {:.1} fps | {:.1}ms latency | {} kbps",
                stats.frame_number, stats.fps, stats.latency_ms, stats.bitrate_kbps,
            );
        }
    }

    fn on_display_info(&self, displays: &[DisplayDesc]) {
        println!("Host displays:");
        for d in displays {
            println!(
                "  [{}] {} ({}x{}){}",
                d.index,
                d.name,
                d.width,
                d.height,
                if d.is_primary { " *primary*" } else { "" },
            );
        }
    }

    fn on_clipboard(&self, data: &ClipboardData) {
        if let Some(text) = &data.text {
            let preview = if text.len() > 50 {
                format!("{}...", &text[..50])
            } else {
                text.clone()
            };
            println!("Clipboard sync: {}", preview);
        }
    }

    fn on_disconnect(&self, reason: &str) {
        println!("Disconnected: {}", reason);
    }
}

fn gethostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "unknown".into())
}

fn default_auth_path() -> std::path::PathBuf {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".into());
    std::path::PathBuf::from(home)
        .join(".remote-access")
        .join("auth.json")
}
