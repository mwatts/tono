//! Terminal data stream: fresh HELLO, Ghostty snapshot framing, and Rex's APC messages.
//! A reconnect always starts over. It never sends RESUME.

use serde_json::Value;

pub const HELLO: u8 = 0x01;
pub const RESUME: u8 = 0x02;
pub const WELCOME: u8 = 0x81;
pub const REJECT: u8 = 0x82;

/// The handshake for a new stream. 17 bytes: `0x01` and the 16-byte ticket.
pub fn hello_frame(ticket: &[u8]) -> Vec<u8> {
    assert!(ticket.len() == 16, "a ticket is 16 bytes");
    let mut frame = Vec::with_capacity(17);
    frame.push(HELLO);
    frame.extend_from_slice(ticket);
    frame
}

/// How a dropped terminal stream is opened again: a new ticket and a HELLO, never a RESUME.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReconnectPlan {
    pub fresh_snapshot: bool,
    pub sends_resume: bool,
}

pub fn reconnect_plan() -> ReconnectPlan {
    ReconnectPlan {
        fresh_snapshot: true,
        sends_resume: false,
    }
}

#[derive(Clone, Debug)]
pub struct Welcome {
    pub nonce: u64,
}

pub fn parse_welcome(bytes: &[u8]) -> Result<Welcome, String> {
    if bytes.len() == 2 && bytes[0] == REJECT {
        return Err(format!(
            "the server refused the terminal stream (reason {})",
            bytes[1]
        ));
    }
    if bytes.len() != 32 || bytes[0] != WELCOME {
        return Err(format!(
            "unexpected data handshake of {} bytes",
            bytes.len()
        ));
    }
    let mut nonce = 0u64;
    for (index, byte) in bytes[24..32].iter().enumerate() {
        nonce |= (*byte as u64) << (8 * index);
    }
    if nonce == 0 {
        return Err("the channel nonce is zero".into());
    }
    Ok(Welcome { nonce })
}

/// Length of the complete Ghostty snapshot at the start of `buf`.
/// `Ok(None)` while more bytes are needed. An error when the bytes are not a snapshot.
pub fn snapshot_len(buf: &[u8]) -> Result<Option<usize>, String> {
    const ENVELOPE: usize = 10;
    const HEADER: usize = 10;
    if buf.len() < ENVELOPE {
        return Ok(None);
    }
    if &buf[..8] != b"GHOSTSNP" {
        return Err("the stream doesn't start with a Ghostty snapshot".into());
    }
    let mut position = ENVELOPE;
    while buf.len() - position >= HEADER {
        let tag = u16::from_le_bytes([buf[position], buf[position + 1]]) as usize;
        let length =
            u32::from_le_bytes(buf[position + 2..position + 6].try_into().unwrap()) as usize;
        let end = position + HEADER + length;
        if end > buf.len() {
            return Ok(None);
        }
        position = end;
        if tag == 6 {
            return Ok(Some(position));
        }
    }
    Ok(None)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Output(Vec<u8>),
    Message(Value),
}

/// Separates `ESC _ rex1;<nonce>;<json> ST` from program output.
pub struct StreamScanner {
    nonce: String,
    carry: Vec<u8>,
}

impl StreamScanner {
    pub fn new(nonce: u64) -> Self {
        Self {
            nonce: nonce.to_string(),
            carry: Vec::new(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Vec<Piece> {
        let marker = b"\x1b_rex1;";
        let terminator = b"\x1b\\";
        let mut data = if self.carry.is_empty() {
            chunk.to_vec()
        } else {
            let mut joined = std::mem::take(&mut self.carry);
            joined.extend_from_slice(chunk);
            joined
        };
        let mut pieces = Vec::new();
        let mut position = 0;
        while position < data.len() {
            let Some(start) = find_at(&data, marker, position) else {
                let held = partial_at_end(&data, marker, position);
                if data.len() - held > position {
                    pieces.push(Piece::Output(data[position..data.len() - held].to_vec()));
                }
                self.carry = data[data.len() - held..].to_vec();
                return pieces;
            };
            if start > position {
                pieces.push(Piece::Output(data[position..start].to_vec()));
            }
            let Some(end) = find_at(&data, terminator, start + marker.len()) else {
                if data.len() - start > (1 << 20) {
                    pieces.push(Piece::Output(data[start..].to_vec()));
                    data.clear();
                } else {
                    self.carry = data[start..].to_vec();
                }
                return pieces;
            };
            let body = String::from_utf8_lossy(&data[start + marker.len()..end]);
            let (nonce, json) = body.split_once(';').unwrap_or(("", ""));
            if nonce == self.nonce {
                if let Ok(value) = serde_json::from_str::<Value>(json) {
                    pieces.push(Piece::Message(value));
                } else {
                    pieces.push(Piece::Output(data[start..end + terminator.len()].to_vec()));
                }
            } else {
                pieces.push(Piece::Output(data[start..end + terminator.len()].to_vec()));
            }
            position = end + terminator.len();
        }
        pieces
    }
}

fn find_at(data: &[u8], pattern: &[u8], from: usize) -> Option<usize> {
    if pattern.is_empty() || data.len() < from + pattern.len() {
        return None;
    }
    data[from..]
        .windows(pattern.len())
        .position(|window| window == pattern)
        .map(|index| index + from)
}

fn partial_at_end(data: &[u8], marker: &[u8], from: usize) -> usize {
    let max = (marker.len() - 1).min(data.len().saturating_sub(from));
    for length in (1..=max).rev() {
        if data[data.len() - length..] == marker[..length] {
            return length;
        }
    }
    0
}

pub fn decode_ticket(ticket: &str) -> Result<Vec<u8>, String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(ticket.trim())
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(ticket.trim()))
        .map_err(|error| error.to_string())?;
    if bytes.len() != 16 {
        return Err(format!("a ticket is 16 bytes, got {}", bytes.len()));
    }
    Ok(bytes)
}
