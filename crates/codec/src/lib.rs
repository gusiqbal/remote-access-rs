use anyhow::{Context, Result};
use ra_protocol::VideoCodec;
use std::sync::Once;
use tracing::{debug, info};

static FFMPEG_INIT: Once = Once::new();

fn init_ffmpeg() {
    FFMPEG_INIT.call_once(|| {
        ffmpeg_next::init().expect("ffmpeg init");
    });
}

pub struct Encoder {
    codec: VideoCodec,
    width: u32,
    height: u32,
    frame_count: u64,
    inner: EncoderInner,
}

enum EncoderInner {
    Raw,
    H264(H264Encoder),
}

struct H264Encoder {
    encoder: ffmpeg_next::encoder::Video,
    sws: ffmpeg_next::software::scaling::Context,
    input_frame: ffmpeg_next::frame::Video,
    pts: i64,
}

impl H264Encoder {
    fn new(width: u32, height: u32, fps: u32, bitrate_kbps: u32) -> Result<Self> {
        init_ffmpeg();

        let codec = ffmpeg_next::encoder::find(ffmpeg_next::codec::Id::H264)
            .context("H264 encoder not found — install ffmpeg with libx264")?;

        let mut ctx = ffmpeg_next::codec::context::Context::new_with_codec(codec);
        let mut encoder = ctx.encoder().video()?;
        encoder.set_width(width);
        encoder.set_height(height);
        encoder.set_format(ffmpeg_next::format::Pixel::YUV420P);
        encoder.set_time_base(ffmpeg_next::Rational::new(1, fps as i32));
        encoder.set_bit_rate((bitrate_kbps as usize) * 1000);
        encoder.set_max_bit_rate((bitrate_kbps as usize) * 1200);
        encoder.set_gop(fps * 2); // keyframe every 2s

        // Low-latency preset via private options
        let mut opts = ffmpeg_next::Dictionary::new();
        opts.set("preset", "ultrafast");
        opts.set("tune", "zerolatency");
        opts.set("rc-lookahead", "0");

        let encoder = encoder.open_with(opts)?;

        let sws = ffmpeg_next::software::scaling::Context::get(
            ffmpeg_next::format::Pixel::BGRA,
            width,
            height,
            ffmpeg_next::format::Pixel::YUV420P,
            width,
            height,
            ffmpeg_next::software::scaling::Flags::BILINEAR,
        )?;

        let mut input_frame = ffmpeg_next::frame::Video::new(ffmpeg_next::format::Pixel::BGRA, width, height);
        input_frame.set_pts(Some(0));

        info!("H264 encoder: {}x{} @ {}fps, {}kbps, ultrafast/zerolatency", width, height, fps, bitrate_kbps);

        Ok(Self { encoder, sws, input_frame, pts: 0 })
    }

    fn encode(&mut self, bgra: &[u8]) -> Result<Option<EncodedFrame>> {
        // Fill input frame with BGRA data
        let stride = self.input_frame.stride(0);
        let width = self.input_frame.width() as usize;
        let height = self.input_frame.height() as usize;
        let src_stride = width * 4;

        let data = self.input_frame.data_mut(0);
        for y in 0..height {
            let src_offset = y * src_stride;
            let dst_offset = y * stride;
            let len = src_stride.min(data.len() - dst_offset);
            data[dst_offset..dst_offset + len].copy_from_slice(&bgra[src_offset..src_offset + len]);
        }
        self.input_frame.set_pts(Some(self.pts));
        self.pts += 1;

        // Convert BGRA → YUV420P
        let mut yuv_frame = ffmpeg_next::frame::Video::empty();
        self.sws.run(&self.input_frame, &mut yuv_frame)?;
        yuv_frame.set_pts(self.input_frame.pts());

        // Encode
        self.encoder.send_frame(&yuv_frame)?;

        let mut packet = ffmpeg_next::Packet::empty();
        match self.encoder.receive_packet(&mut packet) {
            Ok(()) => {
                let is_keyframe = packet.is_key();
                let data = packet.data().unwrap_or(&[]).to_vec();
                Ok(Some(EncodedFrame { data, is_keyframe, sequence: self.pts as u64 }))
            }
            Err(ffmpeg_next::Error::Other { errno: ffmpeg_next::error::EAGAIN }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn flush(&mut self) -> Result<Vec<EncodedFrame>> {
        self.encoder.send_eof()?;
        let mut frames = Vec::new();
        let mut packet = ffmpeg_next::Packet::empty();
        while self.encoder.receive_packet(&mut packet).is_ok() {
            let is_keyframe = packet.is_key();
            let data = packet.data().unwrap_or(&[]).to_vec();
            frames.push(EncodedFrame { data, is_keyframe, sequence: self.pts as u64 });
            self.pts += 1;
            packet = ffmpeg_next::Packet::empty();
        }
        Ok(frames)
    }
}

impl Encoder {
    pub fn new(codec: VideoCodec, width: u32, height: u32) -> Self {
        Self::with_params(codec, width, height, 30, 5000)
    }

    pub fn with_params(codec: VideoCodec, width: u32, height: u32, fps: u32, bitrate_kbps: u32) -> Self {
        debug!("Encoder: {:?} {}x{}", codec, width, height);
        let inner = match codec {
            VideoCodec::H264 => {
                match H264Encoder::new(width, height, fps, bitrate_kbps) {
                    Ok(enc) => EncoderInner::H264(enc),
                    Err(e) => {
                        tracing::warn!("H264 encoder init failed ({}), falling back to raw", e);
                        EncoderInner::Raw
                    }
                }
            }
            _ => EncoderInner::Raw,
        };
        Self { codec, width, height, frame_count: 0, inner }
    }

    pub fn encode(&mut self, bgra: &[u8]) -> Result<EncodedFrame> {
        self.frame_count += 1;
        match &mut self.inner {
            EncoderInner::Raw => Ok(EncodedFrame {
                data: bgra.to_vec(),
                is_keyframe: true,
                sequence: self.frame_count,
            }),
            EncoderInner::H264(enc) => {
                match enc.encode(bgra)? {
                    Some(frame) => Ok(frame),
                    // Encoder is buffering — return empty frame, host skips it
                    None => Ok(EncodedFrame {
                        data: Vec::new(),
                        is_keyframe: false,
                        sequence: self.frame_count,
                    }),
                }
            }
        }
    }

    pub fn actual_codec(&self) -> VideoCodec {
        match &self.inner {
            EncoderInner::Raw => VideoCodec::Raw,
            EncoderInner::H264(_) => VideoCodec::H264,
        }
    }

    pub fn codec(&self) -> VideoCodec {
        self.codec
    }
}

// --- Decoder ---

pub struct Decoder {
    codec: VideoCodec,
    width: u32,
    height: u32,
    inner: DecoderInner,
}

enum DecoderInner {
    Raw,
    H264(H264Decoder),
}

struct H264Decoder {
    decoder: ffmpeg_next::decoder::Video,
    sws: Option<ffmpeg_next::software::scaling::Context>,
    width: u32,
    height: u32,
}

impl H264Decoder {
    fn new(width: u32, height: u32) -> Result<Self> {
        init_ffmpeg();

        let codec = ffmpeg_next::decoder::find(ffmpeg_next::codec::Id::H264)
            .context("H264 decoder not found")?;

        let ctx = ffmpeg_next::codec::context::Context::new_with_codec(codec);
        let decoder = ctx.decoder().video()?;

        info!("H264 decoder: {}x{}", width, height);
        Ok(Self { decoder, sws: None, width, height })
    }

    fn decode(&mut self, data: &[u8]) -> Result<Option<Vec<u8>>> {
        let mut packet = ffmpeg_next::Packet::copy(data);
        packet.set_pts(Some(0));
        self.decoder.send_packet(&packet)?;

        let mut yuv_frame = ffmpeg_next::frame::Video::empty();
        match self.decoder.receive_frame(&mut yuv_frame) {
            Ok(()) => {
                // Lazy-init sws from actual decoded dimensions
                let sws = self.sws.get_or_insert_with(|| {
                    ffmpeg_next::software::scaling::Context::get(
                        yuv_frame.format(),
                        yuv_frame.width(),
                        yuv_frame.height(),
                        ffmpeg_next::format::Pixel::BGRA,
                        self.width,
                        self.height,
                        ffmpeg_next::software::scaling::Flags::BILINEAR,
                    ).expect("sws init")
                });

                let mut bgra_frame = ffmpeg_next::frame::Video::new(
                    ffmpeg_next::format::Pixel::BGRA, self.width, self.height,
                );
                sws.run(&yuv_frame, &mut bgra_frame)?;

                let stride = bgra_frame.stride(0);
                let w = self.width as usize;
                let h = self.height as usize;
                let mut out = Vec::with_capacity(w * h * 4);
                let plane = bgra_frame.data(0);
                for y in 0..h {
                    out.extend_from_slice(&plane[y * stride..y * stride + w * 4]);
                }
                Ok(Some(out))
            }
            Err(ffmpeg_next::Error::Other { errno: ffmpeg_next::error::EAGAIN }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

impl Decoder {
    pub fn new(codec: VideoCodec, width: u32, height: u32) -> Self {
        let inner = match codec {
            VideoCodec::H264 => {
                match H264Decoder::new(width, height) {
                    Ok(dec) => DecoderInner::H264(dec),
                    Err(e) => {
                        tracing::warn!("H264 decoder init failed ({}), falling back to raw", e);
                        DecoderInner::Raw
                    }
                }
            }
            _ => DecoderInner::Raw,
        };
        Self { codec, width, height, inner }
    }

    pub fn decode(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        match &mut self.inner {
            DecoderInner::Raw => Ok(data.to_vec()),
            DecoderInner::H264(dec) => {
                match dec.decode(data)? {
                    Some(bgra) => Ok(bgra),
                    None => Ok(Vec::new()), // decoder buffering
                }
            }
        }
    }
}

pub struct EncodedFrame {
    pub data: Vec<u8>,
    pub is_keyframe: bool,
    pub sequence: u64,
}
