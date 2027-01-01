use crate::proto::{encode_uvarint, read_varint};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnappyError {
    Truncated,
    LiteralOverflow,
    CopyOverflow,
    LengthMismatch { expected: usize, actual: usize },
}

impl fmt::Display for SnappyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SnappyError::Truncated => write!(f, "snappy stream truncated"),
            SnappyError::LiteralOverflow => write!(f, "snappy literal overflow"),
            SnappyError::CopyOverflow => write!(f, "snappy copy overflow"),
            SnappyError::LengthMismatch { expected, actual } => {
                write!(f, "snappy length mismatch: expected {expected}, got {actual}")
            }
        }
    }
}

impl std::error::Error for SnappyError {}

/// Encodes `data` into Snappy block format using literal chunks (matches `app/api_common.py`).
pub fn snappy_compress(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 60 + 10);
    encode_uvarint(data.len() as u64, &mut out);
    for chunk in data.chunks(60) {
        out.push(((chunk.len() - 1) as u8) << 2);
        out.extend_from_slice(chunk);
    }
    out
}

/// Decodes a Snappy block-formatted buffer into raw bytes.
pub fn snappy_decompress(buf: &[u8]) -> Result<Vec<u8>, SnappyError> {
    let mut i = 0usize;
    let length = read_varint(buf, &mut i).map_err(|_| SnappyError::Truncated)? as usize;

    let read_byte = |idx: &mut usize| -> Result<u8, SnappyError> {
        if *idx >= buf.len() {
            return Err(SnappyError::Truncated);
        }
        let b = buf[*idx];
        *idx += 1;
        Ok(b)
    };

    let mut out = Vec::with_capacity(length.min(16 * 1024 * 1024));
    while i < buf.len() {
        let tag = read_byte(&mut i)?;
        let kind = tag & 3;
        if kind == 0 {
            let mut n = (tag >> 2) as usize;
            if n >= 60 {
                let width = n - 59;
                n = 0;
                for k in 0..width {
                    n |= (read_byte(&mut i)? as usize) << (8 * k);
                }
            }
            n += 1;
            if i + n > buf.len() || out.len() + n > length {
                return Err(SnappyError::LiteralOverflow);
            }
            out.extend_from_slice(&buf[i..i + n]);
            i += n;
        } else {
            let (off, n) = match kind {
                1 => {
                    let b = read_byte(&mut i)? as usize;
                    ((((tag >> 5) as usize) << 8) | b, (((tag >> 2) & 7) as usize) + 4)
                }
                2 => {
                    let b0 = read_byte(&mut i)? as usize;
                    let b1 = read_byte(&mut i)? as usize;
                    (b0 | (b1 << 8), ((tag >> 2) as usize) + 1)
                }
                _ => {
                    let mut off = 0usize;
                    for k in 0..4 {
                        off |= (read_byte(&mut i)? as usize) << (8 * k);
                    }
                    (off, ((tag >> 2) as usize) + 1)
                }
            };
            if off == 0 || off > out.len() || out.len() + n > length {
                return Err(SnappyError::CopyOverflow);
            }
            for _ in 0..n {
                let byte = out[out.len() - off];
                out.push(byte);
            }
        }
    }

    if out.len() != length {
        return Err(SnappyError::LengthMismatch {
            expected: length,
            actual: out.len(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_empty_and_multichunk_payloads() {
        assert_eq!(snappy_decompress(&snappy_compress(b"")).unwrap(), b"");
        let payload: Vec<u8> = (0..185u8).collect();
        let compressed = snappy_compress(&payload);
        assert_eq!(snappy_decompress(&compressed).unwrap(), payload);
    }

    #[test]
    fn decompresses_copy_tag_1_backreference() {
        // Uncompressed len = 10, literal "ab" (len 2 -> tag 0x04), copy off=2 len=8 (kind=1, len-4=4 -> tag 0x11, off_lo=0x02)
        let stream = [10u8, 0x04, b'a', b'b', 0x11, 0x02];
        assert_eq!(snappy_decompress(&stream).unwrap(), b"ababababab");
    }

    #[test]
    fn rejects_truncated_stream() {
        assert_eq!(snappy_decompress(&[5u8, 0x10, b'x']), Err(SnappyError::LiteralOverflow));
    }
}
