use anyhow::Result;
use ra_protocol::VideoCodec;
use tracing::debug;

/// Encoder takes raw BGRA frames and produces encoded video data.
/// V1: raw passthrough for LAN. Hardware encode is a planned upgrade.
pub struct Encoder {
    codec: VideoCodec,
    width: u32,
    height: u32,
    frame_count: u64,
}

impl Encoder {
    pub fn new(codec: VideoCodec, width: u32, height: u32) -> Self {
        debug!("Encoder: {:?} {}x{}", codec, width, height);
        Self {
            codec,
            width,
            height,
            frame_count: 0,
        }
    }

    /// Encode a BGRA frame. Returns encoded data.
    pub fn encode(&mut self, bgra: &[u8]) -> Result<EncodedFrame> {
        self.frame_count += 1;
        match self.codec {
            VideoCodec::Raw => {
                // ponytail: raw passthrough for LAN. Add H264/H265 via ffmpeg-next when latency needs it.
                Ok(EncodedFrame {
                    data: bgra.to_vec(),
                    is_keyframe: true,
                    sequence: self.frame_count,
                })
            }
            _ => {
                // Stub: treat as raw for now, with a warning
                tracing::warn!("Codec {:?} not yet implemented, falling back to raw", self.codec);
                Ok(EncodedFrame {
                    data: bgra.to_vec(),
                    is_keyframe: true,
                    sequence: self.frame_count,
                })
            }
        }
    }

    pub fn codec(&self) -> VideoCodec {
        self.codec
    }
}

/// Decoder takes encoded video data and produces BGRA frames.
pub struct Decoder {
    codec: VideoCodec,
    width: u32,
    height: u32,
}

impl Decoder {
    pub fn new(codec: VideoCodec, width: u32, height: u32) -> Self {
        Self {
            codec,
            width,
            height,
        }
    }

    /// Decode an encoded frame back to BGRA.
    pub fn decode(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        match self.codec {
            VideoCodec::Raw => Ok(data.to_vec()),
            _ => {
                tracing::warn!("Codec {:?} decode not implemented, treating as raw", self.codec);
                Ok(data.to_vec())
            }
        }
    }
}

pub struct EncodedFrame {
    pub data: Vec<u8>,
    pub is_keyframe: bool,
    pub sequence: u64,
}
