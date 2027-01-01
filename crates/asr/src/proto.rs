use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtoError {
    VarintTruncated,
    FieldTruncated,
    UnsupportedWireType(u64),
    InvalidPadding,
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProtoError::VarintTruncated => write!(f, "protobuf varint truncated"),
            ProtoError::FieldTruncated => write!(f, "protobuf field truncated"),
            ProtoError::UnsupportedWireType(kind) => {
                write!(f, "unsupported protobuf wire type: {kind}")
            }
            ProtoError::InvalidPadding => write!(f, "invalid PKCS#7 padding"),
        }
    }
}

impl std::error::Error for ProtoError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PbValue<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PbField<'a> {
    pub number: u64,
    pub value: PbValue<'a>,
}

pub fn encode_uvarint(mut n: u64, out: &mut Vec<u8>) {
    while n >= 0x80 {
        out.push(((n & 0x7F) as u8) | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

#[derive(Debug, Default, Clone)]
pub struct PBuf {
    data: Vec<u8>,
}

impl PBuf {
    pub fn new() -> Self {
        Self { data: Vec::new() }
    }

    pub fn varint(mut self, field: u64, value: u64) -> Self {
        encode_uvarint(field << 3, &mut self.data);
        encode_uvarint(value, &mut self.data);
        self
    }

    pub fn bytes(mut self, field: u64, value: &[u8]) -> Self {
        encode_uvarint((field << 3) | 2, &mut self.data);
        encode_uvarint(value.len() as u64, &mut self.data);
        self.data.extend_from_slice(value);
        self
    }

    pub fn string(self, field: u64, text: &str) -> Self {
        self.bytes(field, text.as_bytes())
    }

    pub fn message(self, field: u64, sub: &PBuf) -> Self {
        self.bytes(field, &sub.data)
    }

    pub fn kv(self, field: u64, key: &str, value: &str) -> Self {
        let pair = PBuf::new().string(1, key).string(2, value);
        self.message(field, &pair)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.data
    }
}

pub fn read_varint(buf: &[u8], offset: &mut usize) -> Result<u64, ProtoError> {
    let mut value: u64 = 0;
    let mut shift: u32 = 0;
    loop {
        if *offset >= buf.len() || shift >= 64 {
            return Err(ProtoError::VarintTruncated);
        }
        let b = buf[*offset];
        *offset += 1;
        value |= ((b & 0x7F) as u64) << shift;
        if b < 0x80 {
            return Ok(value);
        }
        shift += 7;
    }
}

pub fn pb_parse(buf: &[u8]) -> Result<Vec<PbField<'_>>, ProtoError> {
    let mut out = Vec::new();
    let mut offset = 0;
    while offset < buf.len() {
        let tag = read_varint(buf, &mut offset)?;
        let number = tag >> 3;
        let kind = tag & 7;
        match kind {
            0 => {
                let v = read_varint(buf, &mut offset)?;
                out.push(PbField {
                    number,
                    value: PbValue::Varint(v),
                });
            }
            1 | 5 => {
                let width = if kind == 1 { 8 } else { 4 };
                if offset + width > buf.len() {
                    return Err(ProtoError::FieldTruncated);
                }
                offset += width;
                out.push(PbField {
                    number,
                    value: PbValue::Skipped,
                });
            }
            2 => {
                let len = read_varint(buf, &mut offset)? as usize;
                let end = offset.checked_add(len).ok_or(ProtoError::FieldTruncated)?;
                if end > buf.len() {
                    return Err(ProtoError::FieldTruncated);
                }
                out.push(PbField {
                    number,
                    value: PbValue::Bytes(&buf[offset..end]),
                });
                offset = end;
            }
            other => return Err(ProtoError::UnsupportedWireType(other)),
        }
    }
    Ok(out)
}

pub fn pb_varint(fields: &[PbField<'_>], field: u64) -> Option<u64> {
    fields.iter().find_map(|f| match f {
        PbField {
            number,
            value: PbValue::Varint(v),
        } if *number == field => Some(*v),
        _ => None,
    })
}

pub fn pb_bytes<'a>(fields: &'a [PbField<'a>], field: u64) -> Option<&'a [u8]> {
    fields.iter().find_map(|f| match f {
        PbField {
            number,
            value: PbValue::Bytes(b),
        } if *number == field => Some(*b),
        _ => None,
    })
}

pub fn pb_string(fields: &[PbField<'_>], field: u64) -> String {
    pb_bytes(fields, field)
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default()
}

pub fn pkcs7_pad(data: &[u8]) -> Vec<u8> {
    let pad = 16 - (data.len() % 16);
    let mut out = Vec::with_capacity(data.len() + pad);
    out.extend_from_slice(data);
    out.resize(data.len() + pad, pad as u8);
    out
}

pub fn pkcs7_unpad(data: &[u8]) -> Result<&[u8], ProtoError> {
    if data.is_empty() || data.len() % 16 != 0 {
        return Err(ProtoError::InvalidPadding);
    }
    let pad = *data.last().unwrap() as usize;
    if pad == 0 || pad > 16 || pad > data.len() {
        return Err(ProtoError::InvalidPadding);
    }
    if !data[data.len() - pad..].iter().all(|&b| b as usize == pad) {
        return Err(ProtoError::InvalidPadding);
    }
    Ok(&data[..data.len() - pad])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protobuf_roundtrip_nested_and_kv() {
        let msg = PBuf::new()
            .varint(1, 16_000)
            .string(2, "豆包语音")
            .kv(3, "lang", "zh-CN")
            .into_bytes();

        let fields = pb_parse(&msg).unwrap();
        assert_eq!(pb_varint(&fields, 1), Some(16_000));
        assert_eq!(pb_string(&fields, 2), "豆包语音");

        let kv_raw = pb_bytes(&fields, 3).unwrap();
        let kv_fields = pb_parse(kv_raw).unwrap();
        assert_eq!(pb_string(&kv_fields, 1), "lang");
        assert_eq!(pb_string(&kv_fields, 2), "zh-CN");
    }

    #[test]
    fn pkcs7_roundtrip_and_invalid_rejected() {
        let padded = pkcs7_pad(b"hello");
        assert_eq!(padded.len(), 16);
        assert_eq!(pkcs7_unpad(&padded).unwrap(), b"hello");

        let mut bad = padded.clone();
        bad[15] = 0;
        assert_eq!(pkcs7_unpad(&bad), Err(ProtoError::InvalidPadding));
    }
}
