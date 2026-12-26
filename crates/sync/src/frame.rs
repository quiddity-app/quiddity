//! Length-prefixed framing for messages on a byte stream.

/// The largest frame accepted. A whole graph's history goes in one message
/// on first sync, and a graph is kept as one value in `SQLite`, which stops at a
/// billion bytes, so this is a little over that: a graph that can be saved can
/// be sent. It still stops a misbehaving peer from making us allocate without
/// limit, and nothing is allocated before the bytes arrive.
pub const MAX_FRAME: usize = 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("a message of {0} bytes is over the limit of {MAX_FRAME}")]
    TooLarge(usize),
}

/// What goes before `payload` to make it a frame: its length, as a
/// little-endian `u32`. Refused if the other end would refuse the frame.
pub fn frame_header(payload: &[u8]) -> Result<[u8; 4], FrameError> {
    Ok(frame_length(payload.len())?.to_le_bytes())
}

/// Appends a frame: its header (see [`frame_header`]), then the payload.
pub fn write_frame(out: &mut Vec<u8>, payload: &[u8]) -> Result<(), FrameError> {
    out.extend_from_slice(&frame_header(payload)?);
    out.extend_from_slice(payload);
    Ok(())
}

/// `len` as a frame's length prefix, if a frame may be that long.
fn frame_length(len: usize) -> Result<u32, FrameError> {
    u32::try_from(len)
        .ok()
        .filter(|_| len <= MAX_FRAME)
        .ok_or(FrameError::TooLarge(len))
}

/// Reassembles frames from bytes arriving in arbitrary pieces.
#[derive(Debug, Default)]
pub struct FrameReader {
    buf: Vec<u8>,
}

impl FrameReader {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next complete frame, if one has arrived.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        let Some(header) = self.buf.get(..4) else {
            return Ok(None);
        };
        let len = u32::from_le_bytes(header.try_into().expect("four bytes")) as usize;
        frame_length(len)?;
        if self.buf.len() < 4 + len {
            return Ok(None);
        }
        // The frame takes the buffer, and what follows it is copied out: a whole
        // graph is far too big to copy, or to leave room for afterwards.
        let rest = self.buf.split_off(4 + len);
        let mut frame = std::mem::replace(&mut self.buf, rest);
        frame.drain(..4);
        Ok(Some(frame))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_frame_is_the_limit() {
        assert_eq!(frame_length(MAX_FRAME), Ok(1 << 30));
        for len in [MAX_FRAME + 1, usize::MAX] {
            assert_eq!(frame_length(len), Err(FrameError::TooLarge(len)));
        }
    }
}
