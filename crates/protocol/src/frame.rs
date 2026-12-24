use bytes::{Buf, BufMut, BytesMut};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum FrameError {
    #[error("frame too large: {0} bytes")]
    TooLarge(u32),
    #[error("incomplete frame")]
    Incomplete,
    #[error("decode error: {0}")]
    Decode(#[from] bincode::Error),
}

/// Max single message: 16 MiB (video frames can be large)
pub const MAX_FRAME_SIZE: u32 = 16 * 1024 * 1024;

/// Encode a message: 4 bytes LE length prefix + bincode payload.
pub fn encode_message(msg: &crate::Message) -> Result<Vec<u8>, FrameError> {
    let payload = bincode::serialize(msg)?;
    let len = payload.len() as u32;
    if len > MAX_FRAME_SIZE {
        return Err(FrameError::TooLarge(len));
    }
    let mut buf = Vec::with_capacity(4 + payload.len());
    buf.put_u32_le(len);
    buf.extend_from_slice(&payload);
    Ok(buf)
}

/// Try to decode one message from a buffer. Returns None if incomplete.
pub fn decode_message(buf: &mut BytesMut) -> Result<Option<crate::Message>, FrameError> {
    if buf.len() < 4 {
        return Ok(None);
    }
    let len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if len > MAX_FRAME_SIZE {
        return Err(FrameError::TooLarge(len));
    }
    let total = 4 + len as usize;
    if buf.len() < total {
        return Ok(None);
    }
    buf.advance(4);
    let payload = buf.split_to(len as usize);
    let msg: crate::Message = bincode::deserialize(&payload)?;
    Ok(Some(msg))
}
