use serde::{Deserialize, Serialize};

/// Top-level wire message. Every message is length-prefixed (4 bytes LE) then bincode-encoded.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Message {
    // --- Handshake ---
    Hello(Hello),
    HelloAck(HelloAck),
    AuthChallenge(AuthChallenge),
    AuthResponse(AuthResponse),
    AuthResult(AuthResult),

    // --- Session control ---
    StartSession(SessionConfig),
    SessionAck(SessionAck),
    StopSession,

    // --- Video ---
    VideoFrame(VideoFrameHeader),
    VideoConfig(VideoConfig),

    // --- Audio ---
    AudioFrame(AudioFrameHeader),
    AudioConfig(AudioConfig),

    // --- Input ---
    InputEvent(InputEvent),
    GamepadState(GamepadState),

    // --- Clipboard ---
    ClipboardSync(ClipboardData),

    // --- File transfer ---
    FileOffer(FileOffer),
    FileAccept(FileAcceptance),
    FileChunk(FileChunk),
    FileComplete(FileComplete),

    // --- Stats ---
    StatsReport(StatsReport),
    Ping(u64),
    Pong(u64),

    // --- Desktop ---
    CursorShape(CursorShape),
    DisplayInfo(DisplayInfo),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hello {
    pub version: u32,
    pub device_name: String,
    pub device_id: String,
    pub capabilities: Vec<Capability>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelloAck {
    pub version: u32,
    pub device_name: String,
    pub device_id: String,
    pub capabilities: Vec<Capability>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Capability {
    GameStreaming,
    RemoteDesktop,
    FileTransfer,
    Clipboard,
    AudioForward,
    HardwareEncode,
    HardwareDecode,
    GamepadPassthrough,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthChallenge {
    pub nonce: Vec<u8>,
    pub method: AuthMethod,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AuthMethod {
    PreSharedKey,
    DevicePairing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthResponse {
    pub proof: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthResult {
    pub success: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SessionMode {
    GameStreaming,
    RemoteDesktop,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionConfig {
    pub mode: SessionMode,
    pub video: VideoConfig,
    pub audio: Option<AudioConfig>,
    pub input_enabled: bool,
    pub clipboard_sync: bool,
    pub display_index: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionAck {
    pub accepted: bool,
    pub reason: Option<String>,
    pub actual_config: Option<SessionConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoConfig {
    pub width: u32,
    pub height: u32,
    pub max_fps: u32,
    pub codec: VideoCodec,
    pub bitrate_kbps: u32,
    pub adaptive_bitrate: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    H265,
    Av1,
    Vp9,
    Raw, // fallback: raw BGRA frames (LAN only)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioConfig {
    pub sample_rate: u32,
    pub channels: u16,
    pub codec: AudioCodec,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AudioCodec {
    Opus,
    Pcm,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoFrameHeader {
    pub sequence: u64,
    pub timestamp_us: u64,
    pub width: u32,
    pub height: u32,
    pub codec: VideoCodec,
    pub is_keyframe: bool,
    pub data_len: u32,
    // actual data follows as raw bytes after this header
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioFrameHeader {
    pub sequence: u64,
    pub timestamp_us: u64,
    pub data_len: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum InputEvent {
    MouseMove { x: i32, y: i32, absolute: bool },
    MouseButton { button: MouseButton, pressed: bool },
    MouseScroll { dx: i32, dy: i32 },
    KeyEvent { scancode: u32, pressed: bool },
    TouchEvent { id: u32, x: f32, y: f32, phase: TouchPhase },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum TouchPhase {
    Start,
    Move,
    End,
    Cancel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GamepadState {
    pub index: u8,
    pub buttons: u32, // bitmask
    pub left_stick: (f32, f32),
    pub right_stick: (f32, f32),
    pub left_trigger: f32,
    pub right_trigger: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardData {
    pub text: Option<String>,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileOffer {
    pub id: u64,
    pub name: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileAcceptance {
    pub id: u64,
    pub accepted: bool,
    pub save_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileChunk {
    pub id: u64,
    pub offset: u64,
    pub data_len: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileComplete {
    pub id: u64,
    pub checksum: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CursorShape {
    pub width: u32,
    pub height: u32,
    pub hotspot_x: u32,
    pub hotspot_y: u32,
    pub data: Vec<u8>, // RGBA
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisplayInfo {
    pub displays: Vec<DisplayDesc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisplayDesc {
    pub index: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatsReport {
    pub latency_ms: f64,
    pub fps: f64,
    pub bitrate_kbps: u32,
    pub resolution: (u32, u32),
    pub packet_loss_pct: f64,
    pub jitter_ms: f64,
}

pub const PROTOCOL_VERSION: u32 = 1;
pub const DEFAULT_PORT: u16 = 9876;
pub const DISCOVERY_PORT: u16 = 9877;
