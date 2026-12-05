//! Rex control connection over a Unix socket. One JSON object per WebSocket text frame.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use crate::stream::{self, Welcome};

#[derive(Clone, Debug)]
pub struct RexEvent {
    pub kind: String,
    pub payload: Value,
    pub session_id: Option<String>,
}

pub struct ControlClient {
    stream: UnixStream,
    next_id: u64,
    pub client_id: String,
    pub reconnect_token: String,
    pub api_revision: i64,
}

impl ControlClient {
    pub fn connect(socket: &Path) -> Result<Self, String> {
        let mut stream = UnixStream::connect(socket).map_err(|error| error.to_string())?;
        stream
            .set_read_timeout(Some(Duration::from_millis(200)))
            .ok();
        stream.set_write_timeout(Some(Duration::from_secs(10))).ok();
        handshake(&mut stream, "/api/control", "rex.control.v1")?;
        let hello = json!({
            "type": "hello",
            "api_revision": 12,
            "api_min_revision": 10,
            "client": {
                "kind": "app",
                "platform": "linux",
                "name": "Tono Omarchy",
                "version": env!("CARGO_PKG_VERSION"),
            }
        });
        send_text(&mut stream, &hello.to_string())?;
        let welcome = read_text(&mut stream, Duration::from_secs(10))?;
        let welcome: Value = serde_json::from_str(&welcome).map_err(|error| error.to_string())?;
        if welcome.get("type").and_then(|value| value.as_str()) != Some("welcome")
            || welcome.get("protocol").and_then(|value| value.as_str()) != Some("rex.control.v1")
        {
            return Err("unexpected first message from the server".into());
        }
        let client = welcome.get("client").cloned().unwrap_or(Value::Null);
        Ok(Self {
            stream,
            next_id: 1,
            client_id: client
                .get("id")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string(),
            reconnect_token: client
                .get("reconnect_token")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string(),
            api_revision: welcome
                .get("api_revision")
                .and_then(|value| value.as_i64())
                .unwrap_or(0),
        })
    }

    pub fn call(&mut self, method: &str, payload: Value) -> Result<Value, String> {
        let id = self.next_id.to_string();
        self.next_id += 1;
        let message = json!({
            "type": "request",
            "id": id,
            "method": method,
            "payload": payload,
        });
        send_text(&mut self.stream, &message.to_string())?;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if std::time::Instant::now() > deadline {
                return Err("the server didn't answer in time".into());
            }
            match read_frame(&mut self.stream)? {
                Some((0x1, bytes)) => {
                    let value: Value =
                        serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
                    match value.get("type").and_then(|item| item.as_str()) {
                        Some("response")
                            if value.get("id").and_then(|item| item.as_str())
                                == Some(id.as_str()) =>
                        {
                            if let Some(error) = value.get("error") {
                                let code = error
                                    .get("code")
                                    .and_then(|item| item.as_str())
                                    .unwrap_or("error");
                                let message = error
                                    .get("message")
                                    .and_then(|item| item.as_str())
                                    .unwrap_or("");
                                return Err(format!("{code}: {message}"));
                            }
                            return Ok(value.get("payload").cloned().unwrap_or(Value::Null));
                        }
                        Some("event") => continue,
                        _ => continue,
                    }
                }
                Some((0x9, payload)) => {
                    send_frame(&mut self.stream, 0xA, &payload)?;
                }
                Some((0x8, _)) => return Err("connection closed".into()),
                Some(_) => continue,
                None => continue,
            }
        }
    }

    pub fn call_block(
        &mut self,
        method: &str,
        session_id: &str,
        block_id: &str,
        args: Value,
    ) -> Result<Value, String> {
        self.call(
            method,
            json!({ "session_id": session_id, "block_id": block_id, "args": args }),
        )
    }
}

pub struct DataClient {
    stream: UnixStream,
    pub nonce: u64,
    buffer: Vec<u8>,
}

impl DataClient {
    /// Open a terminal stream with a fresh ticket. This sends HELLO and never RESUME.
    pub fn open_fresh(socket: &Path, ticket: &str) -> Result<Self, String> {
        if stream::reconnect_plan().sends_resume {
            return Err("reconnect must not resume".into());
        }
        let ticket = stream::decode_ticket(ticket)?;
        let mut stream = UnixStream::connect(socket).map_err(|error| error.to_string())?;
        stream
            .set_read_timeout(Some(Duration::from_millis(200)))
            .ok();
        handshake(&mut stream, "/api/data", "rex.data.terminal.v1")?;
        let hello = stream::hello_frame(&ticket);
        if hello.first() != Some(&stream::HELLO) {
            return Err("fresh streams send HELLO".into());
        }
        send_frame(&mut stream, 0x2, &hello)?;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if std::time::Instant::now() > deadline {
                return Err("the server didn't welcome the data stream".into());
            }
            match read_frame(&mut stream)? {
                Some((0x2, bytes)) => {
                    let Welcome { nonce } = stream::parse_welcome(&bytes)?;
                    return Ok(Self {
                        stream,
                        nonce,
                        buffer: Vec::new(),
                    });
                }
                Some((0x8, _)) => return Err("the data connection closed".into()),
                Some((0x9, payload)) => send_frame(&mut stream, 0xA, &payload)?,
                _ => continue,
            }
        }
    }

    pub fn read_chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
        match read_frame(&mut self.stream)? {
            Some((0x2, bytes)) => Ok(Some(bytes)),
            Some((0x9, payload)) => {
                send_frame(&mut self.stream, 0xA, &payload)?;
                Ok(None)
            }
            Some((0x8, _)) => Err("the data connection closed".into()),
            Some(_) => Ok(None),
            None => Ok(None),
        }
    }

    pub fn buffer_mut(&mut self) -> &mut Vec<u8> {
        &mut self.buffer
    }
}

fn handshake(stream: &mut UnixStream, path: &str, protocol: &str) -> Result<(), String> {
    let mut key_bytes = [0u8; 16];
    if let Ok(mut random) = std::fs::File::open("/dev/urandom") {
        use std::io::Read as _;
        let _ = random.read_exact(&mut key_bytes);
    }
    use base64::Engine;
    let key = base64::engine::general_purpose::STANDARD.encode(key_bytes);
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: {protocol}\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|error| error.to_string())?;
    let mut buf = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !buf.windows(4).any(|window| window == b"\r\n\r\n") {
        if std::time::Instant::now() > deadline {
            return Err("the websocket handshake did not finish".into());
        }
        let mut byte = [0u8; 1];
        match stream.read(&mut byte) {
            Ok(0) => return Err("the server closed during the handshake".into()),
            Ok(_) => buf.push(byte[0]),
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(error) => return Err(error.to_string()),
        }
        if buf.len() > 8192 {
            return Err("the handshake was too long".into());
        }
    }
    let header = String::from_utf8_lossy(&buf);
    if !header.starts_with("HTTP/1.1 101") && !header.starts_with("HTTP/1.0 101") {
        return Err(format!(
            "the server refused the websocket: {}",
            header.lines().next().unwrap_or("")
        ));
    }
    Ok(())
}

fn send_text(stream: &mut UnixStream, text: &str) -> Result<(), String> {
    send_frame(stream, 0x1, text.as_bytes())
}

fn send_frame(stream: &mut UnixStream, opcode: u8, payload: &[u8]) -> Result<(), String> {
    let mut header = Vec::new();
    header.push(0x80 | opcode);
    let len = payload.len();
    if len < 126 {
        header.push(0x80 | len as u8);
    } else if len < 65536 {
        header.push(0x80 | 126);
        header.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        header.push(0x80 | 127);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    let mask = [0x11, 0x22, 0x33, 0x44];
    header.extend_from_slice(&mask);
    let masked: Vec<u8> = payload
        .iter()
        .enumerate()
        .map(|(index, byte)| byte ^ mask[index % 4])
        .collect();
    stream
        .write_all(&header)
        .map_err(|error| error.to_string())?;
    stream
        .write_all(&masked)
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn read_text(stream: &mut UnixStream, budget: Duration) -> Result<String, String> {
    let deadline = std::time::Instant::now() + budget;
    loop {
        if std::time::Instant::now() > deadline {
            return Err("the server didn't send a welcome".into());
        }
        match read_frame(stream)? {
            Some((0x1, bytes)) => {
                return String::from_utf8(bytes).map_err(|error| error.to_string())
            }
            Some((0x8, _)) => return Err("connection closed".into()),
            Some((0x9, payload)) => send_frame(stream, 0xA, &payload)?,
            _ => continue,
        }
    }
}

fn read_frame(stream: &mut UnixStream) -> Result<Option<(u8, Vec<u8>)>, String> {
    let mut header = [0u8; 2];
    match read_exact(stream, &mut header) {
        Ok(false) => return Ok(None),
        Ok(true) => {}
        Err(error) => return Err(error),
    }
    let opcode = header[0] & 0x0f;
    let masked = header[1] & 0x80 != 0;
    let mut len = (header[1] & 0x7f) as u64;
    if len == 126 {
        let mut ext = [0u8; 2];
        if !read_exact(stream, &mut ext)? {
            return Ok(None);
        }
        len = u16::from_be_bytes(ext) as u64;
    } else if len == 127 {
        let mut ext = [0u8; 8];
        if !read_exact(stream, &mut ext)? {
            return Ok(None);
        }
        len = u64::from_be_bytes(ext);
    }
    let mut mask = [0u8; 4];
    if masked && !read_exact(stream, &mut mask)? {
        return Ok(None);
    }
    if len > 16 * 1024 * 1024 {
        return Err("a frame is too large".into());
    }
    let mut payload = vec![0u8; len as usize];
    if len > 0 && !read_exact(stream, &mut payload)? {
        return Ok(None);
    }
    if masked {
        for (index, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[index % 4];
        }
    }
    Ok(Some((opcode, payload)))
}

fn read_exact(stream: &mut UnixStream, buf: &mut [u8]) -> Result<bool, String> {
    let mut filled = 0;
    while filled < buf.len() {
        match stream.read(&mut buf[filled..]) {
            Ok(0) => return Err("connection closed".into()),
            Ok(count) => filled += count,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::TimedOut =>
            {
                if filled == 0 {
                    return Ok(false);
                }
                continue;
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(true)
}
