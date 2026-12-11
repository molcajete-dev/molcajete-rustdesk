use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4};
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::{Buf, BufMut, Bytes, BytesMut};
use tokio_util::codec::{Decoder, Encoder};

/// Bound speculative allocation from untrusted frame headers.
const MAX_PREALLOCATED_PAYLOAD_LEN: usize = 256 * 1024;
/// Largest payload representable by the four-byte RustDesk frame header.
pub const MAX_FRAME_LENGTH: usize = 0x3FFF_FFFF;
/// Default packet limit (64 MiB).
pub const DEFAULT_MAX_PACKET_LENGTH: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
enum DecodeState {
    Head,
    Data(usize),
}

/// Variable-length (1..=4 byte little-endian) RustDesk TCP framing codec.
#[derive(Debug, Clone, Copy)]
pub struct RustDeskCodec {
    state: DecodeState,
    max_packet_length: usize,
}

impl Default for RustDeskCodec {
    fn default() -> Self {
        Self::new()
    }
}

impl RustDeskCodec {
    pub fn new() -> Self {
        Self {
            state: DecodeState::Head,
            max_packet_length: DEFAULT_MAX_PACKET_LENGTH,
        }
    }

    pub fn set_max_packet_length(&mut self, max_len: usize) {
        self.max_packet_length = max_len;
    }

    fn decode_head(&mut self, src: &mut BytesMut) -> io::Result<Option<usize>> {
        if src.is_empty() {
            return Ok(None);
        }
        let head_len = ((src[0] & 0x3) + 1) as usize;
        if src.len() < head_len {
            return Ok(None);
        }
        let mut n = src[0] as usize;
        if head_len > 1 {
            n |= (src[1] as usize) << 8;
        }
        if head_len > 2 {
            n |= (src[2] as usize) << 16;
        }
        if head_len > 3 {
            n |= (src[3] as usize) << 24;
        }
        n >>= 2;
        if n > self.max_packet_length {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("packet size {n} exceeds limit {}", self.max_packet_length),
            ));
        }
        src.advance(head_len);
        src.reserve(
            n.saturating_sub(src.len())
                .min(MAX_PREALLOCATED_PAYLOAD_LEN),
        );
        Ok(Some(n))
    }

    fn decode_data(&self, n: usize, src: &mut BytesMut) -> io::Result<Option<BytesMut>> {
        if src.len() < n {
            return Ok(None);
        }
        Ok(Some(src.split_to(n)))
    }
}

impl Decoder for RustDeskCodec {
    type Item = BytesMut;
    type Error = io::Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<BytesMut>, io::Error> {
        let n = match self.state {
            DecodeState::Head => match self.decode_head(src)? {
                Some(n) => {
                    self.state = DecodeState::Data(n);
                    n
                }
                None => return Ok(None),
            },
            DecodeState::Data(n) => n,
        };

        match self.decode_data(n, src)? {
            Some(data) => {
                self.state = DecodeState::Head;
                Ok(Some(data))
            }
            None => Ok(None),
        }
    }
}

impl Encoder<Bytes> for RustDeskCodec {
    type Error = io::Error;

    fn encode(&mut self, data: Bytes, buf: &mut BytesMut) -> Result<(), io::Error> {
        let len = data.len();
        if len <= 0x3F {
            buf.reserve(1 + len);
            buf.put_u8((len << 2) as u8);
        } else if len <= 0x3FFF {
            buf.reserve(2 + len);
            buf.put_u16_le(((len << 2) | 0x1) as u16);
        } else if len <= 0x3F_FFFF {
            buf.reserve(3 + len);
            let h = ((len << 2) as u32) | 0x2;
            buf.put_u16_le((h & 0xFFFF) as u16);
            buf.put_u8((h >> 16) as u8);
        } else if len <= MAX_FRAME_LENGTH {
            buf.reserve(4 + len);
            buf.put_u32_le(((len << 2) as u32) | 0x3);
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "frame exceeds maximum RustDesk frame length",
            ));
        }
        buf.put_slice(&data);
        Ok(())
    }
}

impl Encoder<&[u8]> for RustDeskCodec {
    type Error = io::Error;

    fn encode(&mut self, data: &[u8], buf: &mut BytesMut) -> Result<(), io::Error> {
        self.encode(Bytes::copy_from_slice(data), buf)
    }
}

/// Converts IPv4-mapped IPv6 addresses to native IPv4 when appropriate.
pub fn try_into_v4(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V6(v6) if !addr.ip().is_loopback() => {
            if let Some(v4) = v6.ip().to_ipv4() {
                SocketAddr::new(IpAddr::V4(v4), addr.port())
            } else {
                addr
            }
        }
        _ => addr,
    }
}

/// RustDesk socket address obfuscation used inside `PunchHoleResponse` / `RelayResponse`.
pub struct AddrMangle;

impl AddrMangle {
    pub fn encode(addr: SocketAddr) -> Vec<u8> {
        let addr = try_into_v4(addr);
        match addr {
            SocketAddr::V4(addr_v4) => {
                let tm = (SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or(std::time::Duration::ZERO)
                    .as_micros() as u32) as u128;
                let ip = u32::from_le_bytes(addr_v4.ip().octets()) as u128;
                let port = addr.port() as u128;
                let v = ((ip + tm) << 49) | (tm << 17) | (port + (tm & 0xFFFF));
                let bytes = v.to_le_bytes();
                let mut n_padding = 0;
                for b in bytes.iter().rev() {
                    if *b == 0 {
                        n_padding += 1;
                    } else {
                        break;
                    }
                }
                bytes[..(16 - n_padding)].to_vec()
            }
            SocketAddr::V6(addr_v6) => {
                let mut out = addr_v6.ip().octets().to_vec();
                out.extend_from_slice(&addr_v6.port().to_le_bytes());
                out
            }
        }
    }

    pub fn decode(bytes: &[u8]) -> SocketAddr {
        if bytes.len() > 16 {
            if bytes.len() != 18 {
                return SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0));
            }
            let port_bytes: [u8; 2] = bytes[16..].try_into().unwrap_or_default();
            let port = u16::from_le_bytes(port_bytes);
            let ip_bytes: [u8; 16] = bytes[..16].try_into().unwrap_or_default();
            return SocketAddr::new(IpAddr::V6(Ipv6Addr::from(ip_bytes)), port);
        }
        let mut padded = [0u8; 16];
        padded[..bytes.len()].copy_from_slice(bytes);
        let number = u128::from_le_bytes(padded);
        let tm = (number >> 17) & (u32::MAX as u128);
        let ip = (((number >> 49).wrapping_sub(tm)) as u32).to_le_bytes();
        let port = ((number & 0x00FF_FFFF).wrapping_sub(tm & 0xFFFF)) as u16;
        SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::new(ip[0], ip[1], ip[2], ip[3]),
            port,
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn codec_round_trips_all_header_sizes() {
        let mut codec = RustDeskCodec::new();
        for size in [0usize, 1, 0x3F, 0x40, 0x3FFF, 0x4000, 0x40_0000] {
            let payload = vec![0xABu8; size];
            let mut buf = BytesMut::new();
            codec.encode(payload.as_slice(), &mut buf).unwrap();
            let expected_head = if size <= 0x3F {
                1
            } else if size <= 0x3FFF {
                2
            } else if size <= 0x3F_FFFF {
                3
            } else {
                4
            };
            assert_eq!(buf.len(), expected_head + size);
            let decoded = codec.decode(&mut buf).unwrap().unwrap();
            assert_eq!(decoded.len(), size);
            assert!(buf.is_empty());
        }
    }

    #[test]
    fn codec_rejects_oversized_packet() {
        let mut codec = RustDeskCodec::new();
        codec.set_max_packet_length(16);
        let mut wire = BytesMut::new();
        RustDeskCodec::new()
            .encode(&[1u8; 32][..], &mut wire)
            .unwrap();
        assert!(codec.decode(&mut wire).is_err());
    }

    #[test]
    fn addr_mangle_round_trips_ipv4_and_ipv6() {
        let v4: SocketAddr = "203.0.113.42:21118".parse().unwrap();
        let encoded_v4 = AddrMangle::encode(v4);
        assert!(encoded_v4.len() <= 16);
        assert_eq!(AddrMangle::decode(&encoded_v4), v4);

        let v6: SocketAddr = "[2001:db8::42]:21118".parse().unwrap();
        let encoded_v6 = AddrMangle::encode(v6);
        assert_eq!(encoded_v6.len(), 18);
        assert_eq!(AddrMangle::decode(&encoded_v6), v6);
    }
}
