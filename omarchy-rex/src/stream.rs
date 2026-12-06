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

/// Visible cells taken from a Ghostty snapshot version 1.
///
/// The active screen's final rows are the viewport. History pages are not part of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SnapshotScreen {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<char>,
    pub cursor_x: usize,
    pub cursor_y: usize,
}

/// Decode the viewport of a complete snapshot. `Ok(None)` when the blob has no screen pages
/// (a finish marker alone, or a version this decoder does not read).
pub(crate) fn snapshot_screen(bytes: &[u8]) -> Result<Option<SnapshotScreen>, String> {
    if bytes.len() < 10 || &bytes[..8] != b"GHOSTSNP" {
        return Err("the stream doesn't start with a Ghostty snapshot".into());
    }
    let version = u16::from_le_bytes([bytes[8], bytes[9]]);
    if version != 1 {
        return Ok(None);
    }
    let mut position = 10usize;
    let mut term_cols = 0usize;
    let mut term_rows = 0usize;
    let mut active_key = 0u16;
    let mut screens: Vec<ScreenAccum> = Vec::new();
    let mut current: Option<ScreenAccum> = None;
    while position + 10 <= bytes.len() {
        let tag = u16::from_le_bytes([bytes[position], bytes[position + 1]]);
        let length =
            u32::from_le_bytes(bytes[position + 2..position + 6].try_into().unwrap()) as usize;
        let end = position + 10 + length;
        if end > bytes.len() {
            return Err("a snapshot record is truncated".into());
        }
        let payload = &bytes[position + 10..end];
        match tag {
            1 if payload.len() >= 23 => {
                term_cols = u16::from_le_bytes([payload[0], payload[1]]) as usize;
                term_rows = u16::from_le_bytes([payload[2], payload[3]]) as usize;
                active_key = u16::from_le_bytes([payload[21], payload[22]]);
            }
            2 if payload.len() >= 16 => {
                if let Some(screen) = current.take() {
                    screens.push(screen);
                }
                current = Some(ScreenAccum {
                    key: u16::from_le_bytes([payload[0], payload[1]]),
                    expect: u16::from_le_bytes([payload[2], payload[3]]) as usize,
                    cursor_x: u16::from_le_bytes([payload[12], payload[13]]) as usize,
                    cursor_y: u16::from_le_bytes([payload[14], payload[15]]) as usize,
                    pages: Vec::new(),
                });
            }
            3 => {
                let finished = if let Some(screen) = current.as_mut() {
                    if screen.expect > 0 {
                        screen.pages.push(decode_page(payload)?);
                        screen.expect -= 1;
                        screen.expect == 0
                    } else {
                        false
                    }
                } else {
                    false
                };
                if finished {
                    screens.push(current.take().unwrap());
                }
            }
            6 => break,
            _ => {}
        }
        position = end;
    }
    if let Some(screen) = current.take() {
        screens.push(screen);
    }
    let Some(screen) = screens
        .iter()
        .find(|screen| screen.key == active_key)
        .or(screens.first())
    else {
        return Ok(None);
    };
    if screen.pages.is_empty() {
        return Ok(None);
    }
    let last = screen.pages.last().unwrap();
    let cols = if term_cols > 0 { term_cols } else { last.cols };
    let rows = if term_rows > 0 { term_rows } else { last.rows };
    if cols == 0 || rows == 0 {
        return Ok(None);
    }
    let mut all_rows = Vec::new();
    for page in &screen.pages {
        for row in 0..page.rows {
            let mut line = vec![' '; cols];
            let copy = page.cols.min(cols);
            let start = row * page.cols;
            line[..copy].copy_from_slice(&page.cells[start..start + copy]);
            all_rows.push(line);
        }
    }
    if all_rows.len() > rows {
        let drop_count = all_rows.len() - rows;
        all_rows.drain(0..drop_count);
    }
    while all_rows.len() < rows {
        all_rows.push(vec![' '; cols]);
    }
    let mut cells = Vec::with_capacity(cols * rows);
    for row in all_rows {
        cells.extend(row);
    }
    Ok(Some(SnapshotScreen {
        cols,
        rows,
        cells,
        cursor_x: screen.cursor_x.min(cols - 1),
        cursor_y: screen.cursor_y.min(rows - 1),
    }))
}

struct ScreenAccum {
    key: u16,
    expect: usize,
    cursor_x: usize,
    cursor_y: usize,
    pages: Vec<PageGrid>,
}

struct PageGrid {
    cols: usize,
    rows: usize,
    cells: Vec<char>,
}

fn decode_page(payload: &[u8]) -> Result<PageGrid, String> {
    if payload.len() < 20 {
        return Err("a page header is truncated".into());
    }
    let cols = u16::from_le_bytes([payload[0], payload[1]]) as usize;
    let rows = u16::from_le_bytes([payload[2], payload[3]]) as usize;
    let style_count = u16::from_le_bytes([payload[4], payload[5]]) as usize;
    let link_count = u16::from_le_bytes([payload[6], payload[7]]) as usize;
    if cols == 0 || rows == 0 || cols > 2000 || rows > 10000 {
        return Err(format!("a page of {cols} by {rows} is not usable"));
    }
    let mut position = 20usize;
    let style_bytes = style_count
        .checked_mul(18)
        .ok_or("the style table is too large")?;
    position = position
        .checked_add(style_bytes)
        .ok_or("the style table is too large")?;
    if position > payload.len() {
        return Err("a page style table is truncated".into());
    }
    for _ in 0..link_count {
        if position + 2 > payload.len() {
            return Err("a page hyperlink table is truncated".into());
        }
        position += 2;
        position = skip_hyperlink(payload, position)?;
    }
    let mut cells = vec![' '; cols * rows];
    for row in 0..rows {
        if position + 3 > payload.len() {
            return Err("a page row is truncated".into());
        }
        let flags = payload[position];
        position += 1;
        let count = u16::from_le_bytes([payload[position], payload[position + 1]]) as usize;
        position += 2;
        if count > cols {
            return Err("a page row has more cells than columns".into());
        }
        let width_bits = (flags >> 4) & 0b11;
        let cell_size = 1usize << width_bits;
        let bytes = count
            .checked_mul(cell_size)
            .ok_or("a page row is too large")?;
        if position + bytes > payload.len() {
            return Err("a page row is truncated".into());
        }
        for column in 0..count {
            let raw = &payload[position..position + cell_size];
            position += cell_size;
            let word = match width_bits {
                0 => (raw[0] as u64) << 2,
                1 => (u16::from_le_bytes([raw[0], raw[1]]) as u64) << 2,
                2 => u32::from_le_bytes(raw.try_into().unwrap()) as u64,
                _ => u64::from_le_bytes(raw.try_into().unwrap()),
            };
            let kind = word & 0b11;
            if kind > 1 {
                continue;
            }
            let codepoint = ((word >> 2) & 0x00FF_FFFF) as u32;
            let ch = char::from_u32(codepoint)
                .filter(|ch| !ch.is_control())
                .unwrap_or(' ');
            cells[row * cols + column] = ch;
        }
    }
    Ok(PageGrid { cols, rows, cells })
}

fn skip_hyperlink(payload: &[u8], mut position: usize) -> Result<usize, String> {
    if position >= payload.len() {
        return Err("a hyperlink entry is truncated".into());
    }
    let kind = payload[position];
    position += 1;
    match kind {
        1 => {
            position = position
                .checked_add(4)
                .ok_or("a hyperlink entry is truncated")?;
            let (next, uri_len) = read_counted(payload, position)?;
            next.checked_add(uri_len)
                .ok_or("a hyperlink entry is truncated".into())
        }
        2 => {
            let (after_id_len, id_len) = read_counted(payload, position)?;
            let after_id = after_id_len
                .checked_add(id_len)
                .ok_or("a hyperlink entry is truncated")?;
            let (after_uri_len, uri_len) = read_counted(payload, after_id)?;
            after_uri_len
                .checked_add(uri_len)
                .ok_or("a hyperlink entry is truncated".into())
        }
        other => Err(format!(
            "hyperlink kind {other} is not in snapshot version 1"
        )),
    }
}

fn read_counted(payload: &[u8], position: usize) -> Result<(usize, usize), String> {
    if position + 4 > payload.len() {
        return Err("a hyperlink entry is truncated".into());
    }
    let length = u32::from_le_bytes(payload[position..position + 4].try_into().unwrap()) as usize;
    Ok((position + 4, length))
}

/// Snapshot bytes plus the program output that follows them.
/// Rex APC messages (`ESC _ rex1;… ST`) are removed. The scanner keeps any partial message
/// for the next chunk.
pub fn prepare_restore(scanner: &mut StreamScanner, raw: &[u8]) -> Result<Vec<u8>, String> {
    let Some(length) = snapshot_len(raw)? else {
        return Err("the snapshot is incomplete".into());
    };
    let mut visible = raw[..length].to_vec();
    for piece in scanner.feed(&raw[length..]) {
        if let Piece::Output(bytes) = piece {
            visible.extend(bytes);
        }
    }
    Ok(visible)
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
