//! A terminal grid. A stream is restored by discarding the previous grid, painting the
//! Ghostty snapshot's viewport cells, and then applying the output that follows.

use crate::activity::{self, Activity, Attention, StatusRecord};
use crate::clipboard::{ClipboardGate, CopyOutcome};
use crate::kitty::{ImageOutcome, InlineImage, KittyImages};
use crate::mouse::{self, MouseModes};
use crate::stream::{self, snapshot_len};

/// A cell color. Indexed colors stay as palette entries so a theme change restyles them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Default,
    Ansi(u8),
    Rgb(u32),
}

#[derive(Clone, Debug)]
pub struct Cell {
    pub ch: char,
    pub fg: Ink,
    pub bg: Ink,
}

#[derive(Clone, Debug)]
pub struct FeedEffect {
    pub attention: Attention,
    pub activity: Activity,
    pub clipboard: Option<CopyOutcome>,
    pub images: Vec<ImageOutcome>,
    pub reply: Option<Vec<u8>>,
}

pub struct Terminal {
    cols: usize,
    rows: usize,
    cells: Vec<Cell>,
    cursor_x: usize,
    cursor_y: usize,
    fg: Ink,
    bg: Ink,
    pub mouse: MouseModes,
    pub activity: Activity,
    records: Vec<StatusRecord>,
    pub clipboard: ClipboardGate,
    pub images: KittyImages,
    pub scroll: i32,
    focused: bool,
    window_focused: bool,
    kitty_carry: Vec<u8>,
    osc_carry: Vec<u8>,
}

fn indexed_color(index: i32) -> Ink {
    if (0..16).contains(&index) {
        return Ink::Ansi(index as u8);
    }
    if (16..232).contains(&index) {
        let offset = index - 16;
        let red = offset / 36;
        let green = (offset % 36) / 6;
        let blue = offset % 6;
        let level = |value: i32| {
            if value == 0 {
                0u32
            } else {
                (55 + 40 * value) as u32
            }
        };
        return Ink::Rgb((level(red) << 16) | (level(green) << 8) | level(blue));
    }
    if (232..256).contains(&index) {
        let gray = (8 + 10 * (index - 232)) as u32;
        return Ink::Rgb((gray << 16) | (gray << 8) | gray);
    }
    Ink::Default
}

fn number(body: &str, default: usize) -> usize {
    body.split(|ch: char| !ch.is_ascii_digit())
        .find_map(|part| part.parse().ok())
        .unwrap_or(default)
}

impl Terminal {
    pub fn blank(cols: usize, rows: usize) -> Self {
        let bg = Ink::Default;
        let fg = Ink::Default;
        Self {
            cols,
            rows,
            cells: vec![Cell { ch: ' ', fg, bg }; cols * rows],
            cursor_x: 0,
            cursor_y: 0,
            fg,
            bg,
            mouse: MouseModes::default(),
            activity: Activity::Idle,
            records: Vec::new(),
            clipboard: ClipboardGate::default(),
            images: KittyImages::default(),
            scroll: 0,
            focused: true,
            window_focused: true,
            kitty_carry: Vec::new(),
            osc_carry: Vec::new(),
        }
    }

    pub fn set_focus(&mut self, tab_focused: bool, window_focused: bool) {
        self.focused = tab_focused;
        self.window_focused = window_focused;
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.cols = cols.max(1);
        self.rows = rows.max(1);
        self.cells = vec![
            Cell {
                ch: ' ',
                fg: self.fg,
                bg: self.bg
            };
            self.cols * self.rows
        ];
        self.cursor_x = 0;
        self.cursor_y = 0;
    }

    pub fn grid(&self) -> (usize, usize, &[Cell]) {
        (self.cols, self.rows, &self.cells)
    }

    pub fn text(&self) -> String {
        let mut lines = Vec::new();
        for row in 0..self.rows {
            let start = row * self.cols;
            let line: String = self.cells[start..start + self.cols]
                .iter()
                .map(|cell| cell.ch)
                .collect();
            lines.push(line.trim_end().to_string());
        }
        while lines.last().is_some_and(|line| line.is_empty()) {
            lines.pop();
        }
        lines.join("\n")
    }

    pub fn images(&self) -> &[InlineImage] {
        &self.images.images
    }

    /// Replace this terminal from a fresh snapshot. Previous cells are dropped, the snapshot
    /// viewport is painted, and only the bytes after the snapshot are then fed. A reconnect
    /// does not resume the old grid.
    pub fn restore_stream(&mut self, bytes: &[u8]) -> Result<usize, String> {
        let Some(length) = snapshot_len(bytes)? else {
            return Err("the snapshot is incomplete".into());
        };
        let cols = self.cols;
        let rows = self.rows;
        let focused = self.focused;
        let window_focused = self.window_focused;
        *self = Terminal::blank(cols, rows);
        self.focused = focused;
        self.window_focused = window_focused;
        if let Some(screen) = stream::snapshot_screen(&bytes[..length])? {
            self.cols = screen.cols.max(1);
            self.rows = screen.rows.max(1);
            self.cells = screen
                .cells
                .into_iter()
                .map(|ch| Cell {
                    ch,
                    fg: self.fg,
                    bg: self.bg,
                })
                .collect();
            if self.cells.len() != self.cols * self.rows {
                return Err("the snapshot viewport does not match its size".into());
            }
            self.cursor_x = screen.cursor_x.min(self.cols - 1);
            self.cursor_y = screen.cursor_y.min(self.rows - 1);
        }
        self.feed(&bytes[length..]);
        Ok(length)
    }

    pub fn feed(&mut self, bytes: &[u8]) -> FeedEffect {
        let mut attention = Attention::none();
        let mut clipboard = None;
        let mut images = Vec::new();
        let mut index = 0;
        let data = if self.osc_carry.is_empty() && self.kitty_carry.is_empty() {
            bytes.to_vec()
        } else {
            let mut joined = std::mem::take(&mut self.kitty_carry);
            joined.append(&mut self.osc_carry);
            joined.extend_from_slice(bytes);
            joined
        };
        while index < data.len() {
            if data[index] == 0x1b {
                if self.try_csi(&data, &mut index)
                    || self.try_osc(&data, &mut index, &mut attention, &mut clipboard)
                    || self.try_kitty(&data, &mut index, &mut images)
                    || self.try_simple(&data, &mut index)
                {
                    continue;
                }
            }
            let ch = data[index] as char;
            match ch {
                '\n' => {
                    self.cursor_y += 1;
                    if self.cursor_y >= self.rows {
                        self.scroll_up();
                        self.cursor_y = self.rows - 1;
                    }
                }
                '\r' => self.cursor_x = 0,
                '\u{8}' => {
                    if self.cursor_x > 0 {
                        self.cursor_x -= 1;
                    }
                }
                '\t' => {
                    let next = (self.cursor_x / 8 + 1) * 8;
                    self.cursor_x = next.min(self.cols.saturating_sub(1));
                }
                other if !other.is_control() => self.put(other),
                _ => {}
            }
            index += 1;
        }
        FeedEffect {
            attention,
            activity: self.activity,
            clipboard,
            images,
            reply: None,
        }
    }

    fn put(&mut self, ch: char) {
        if self.cursor_x >= self.cols {
            self.cursor_x = 0;
            self.cursor_y += 1;
            if self.cursor_y >= self.rows {
                self.scroll_up();
                self.cursor_y = self.rows - 1;
            }
        }
        let index = self.cursor_y * self.cols + self.cursor_x;
        self.cells[index] = Cell {
            ch,
            fg: self.fg,
            bg: self.bg,
        };
        self.cursor_x += 1;
    }

    fn scroll_up(&mut self) {
        self.cells.drain(0..self.cols);
        self.cells.extend(
            std::iter::repeat_with(|| Cell {
                ch: ' ',
                fg: self.fg,
                bg: self.bg,
            })
            .take(self.cols),
        );
        self.scroll += 1;
    }

    fn try_simple(&mut self, data: &[u8], index: &mut usize) -> bool {
        if data[*index] == 0x1b && *index + 1 < data.len() && data[*index + 1] == b'c' {
            *index += 2;
            return true;
        }
        false
    }

    fn try_csi(&mut self, data: &[u8], index: &mut usize) -> bool {
        if *index + 1 >= data.len() || data[*index + 1] != b'[' {
            return false;
        }
        let start = *index;
        let mut cursor = *index + 2;
        while cursor < data.len()
            && (data[cursor].is_ascii_digit() || matches!(data[cursor], b';' | b'?' | b' '))
        {
            cursor += 1;
        }
        if cursor >= data.len() {
            self.osc_carry = data[start..].to_vec();
            *index = data.len();
            return true;
        }
        let finalizer = data[cursor];
        if !finalizer.is_ascii_alphabetic() && finalizer != b'~' && finalizer != b'@' {
            return false;
        }
        let body = std::str::from_utf8(&data[*index + 2..cursor]).unwrap_or("");
        *index = cursor + 1;
        match finalizer {
            b'A' => self.cursor_y = self.cursor_y.saturating_sub(number(body, 1).max(1)),
            b'B' => self.cursor_y = (self.cursor_y + number(body, 1)).min(self.rows - 1),
            b'C' => self.cursor_x = (self.cursor_x + number(body, 1)).min(self.cols - 1),
            b'D' => self.cursor_x = self.cursor_x.saturating_sub(number(body, 1).max(1)),
            b'H' | b'f' => {
                let mut parts = body.split(';');
                let row = parts
                    .next()
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(1);
                let col = parts
                    .next()
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(1);
                self.cursor_y = row.saturating_sub(1).min(self.rows - 1);
                self.cursor_x = col.saturating_sub(1).min(self.cols - 1);
            }
            b'J' => {
                if body == "2" {
                    for cell in &mut self.cells {
                        *cell = Cell {
                            ch: ' ',
                            fg: self.fg,
                            bg: self.bg,
                        };
                    }
                }
            }
            b'K' => {
                let start = self.cursor_y * self.cols + self.cursor_x;
                let end = (self.cursor_y + 1) * self.cols;
                for cell in &mut self.cells[start..end] {
                    *cell = Cell {
                        ch: ' ',
                        fg: self.fg,
                        bg: self.bg,
                    };
                }
            }
            b'm' => self.sgr(body),
            b'h' | b'l' => {
                if let Some(mode) = body.strip_prefix('?') {
                    let enable = finalizer == b'h';
                    for part in mode.split(';') {
                        if let Ok(number) = part.parse::<u16>() {
                            mouse::apply_mode(&mut self.mouse, number, enable);
                        }
                    }
                }
            }
            _ => {}
        }
        true
    }

    fn sgr(&mut self, body: &str) {
        if body.is_empty() || body == "0" {
            self.fg = Ink::Default;
            self.bg = Ink::Default;
            return;
        }
        let codes: Vec<i32> = body
            .split(';')
            .map(|part| part.trim().parse::<i32>().unwrap_or(0))
            .collect();
        let mut index = 0;
        while index < codes.len() {
            let code = codes[index];
            match code {
                0 => {
                    self.fg = Ink::Default;
                    self.bg = Ink::Default;
                }
                30..=37 => self.fg = Ink::Ansi((code - 30) as u8),
                40..=47 => self.bg = Ink::Ansi((code - 40) as u8),
                90..=97 => self.fg = Ink::Ansi((code - 90 + 8) as u8),
                100..=107 => self.bg = Ink::Ansi((code - 100 + 8) as u8),
                39 => self.fg = Ink::Default,
                49 => self.bg = Ink::Default,
                38 | 48 => {
                    let background = code == 48;
                    let mode = codes.get(index + 1).copied().unwrap_or(0);
                    if mode == 5 {
                        let color = indexed_color(codes.get(index + 2).copied().unwrap_or(0));
                        if background {
                            self.bg = color;
                        } else {
                            self.fg = color;
                        }
                        index += 3;
                        continue;
                    }
                    if mode == 2 {
                        let red = codes.get(index + 2).copied().unwrap_or(0).clamp(0, 255) as u32;
                        let green = codes.get(index + 3).copied().unwrap_or(0).clamp(0, 255) as u32;
                        let blue = codes.get(index + 4).copied().unwrap_or(0).clamp(0, 255) as u32;
                        let color = Ink::Rgb((red << 16) | (green << 8) | blue);
                        if background {
                            self.bg = color;
                        } else {
                            self.fg = color;
                        }
                        index += 5;
                        continue;
                    }
                }
                _ => {}
            }
            index += 1;
        }
    }

    fn try_osc(
        &mut self,
        data: &[u8],
        index: &mut usize,
        attention: &mut Attention,
        clipboard: &mut Option<CopyOutcome>,
    ) -> bool {
        if *index + 1 >= data.len() || data[*index + 1] != b']' {
            return false;
        }
        let start = *index;
        let mut cursor = *index + 2;
        while cursor < data.len() {
            if data[cursor] == 0x07
                || (data[cursor] == 0x1b && cursor + 1 < data.len() && data[cursor + 1] == b'\\')
            {
                break;
            }
            cursor += 1;
        }
        if cursor >= data.len() {
            self.osc_carry = data[start..].to_vec();
            *index = data.len();
            return true;
        }
        let body = String::from_utf8_lossy(&data[*index + 2..cursor]).to_string();
        *index = if data[cursor] == 0x07 {
            cursor + 1
        } else {
            cursor + 2
        };
        self.handle_osc(&body, attention, clipboard);
        true
    }

    fn handle_osc(
        &mut self,
        body: &str,
        attention: &mut Attention,
        clipboard: &mut Option<CopyOutcome>,
    ) {
        let Some((code, rest)) = body.split_once(';') else {
            return;
        };
        match code {
            "7501" => {
                if let Some(record) = activity::parse_report(rest) {
                    self.records.retain(|kept| kept.id != record.id);
                    if record.activity != Activity::Idle {
                        self.records.push(record);
                    }
                    let next = activity::strongest(&self.records);
                    if next != self.activity {
                        *attention = activity::attention_for(
                            next,
                            self.focused,
                            self.window_focused,
                            "terminal",
                            "session",
                        );
                        self.activity = next;
                    }
                }
            }
            "52" => {
                let payload = rest.split_once(';').map(|(_, data)| data).unwrap_or("");
                let outcome = self
                    .clipboard
                    .take(payload, self.focused && self.window_focused);
                *clipboard = Some(outcome);
            }
            _ => {}
        }
    }

    fn try_kitty(
        &mut self,
        data: &[u8],
        index: &mut usize,
        images: &mut Vec<ImageOutcome>,
    ) -> bool {
        let marker = b"\x1b_G";
        if data.len() < *index + marker.len() || &data[*index..*index + marker.len()] != marker {
            return false;
        }
        let start = *index;
        let mut cursor = *index + marker.len();
        let terminator = b"\x1b\\";
        while cursor + 1 < data.len() && &data[cursor..cursor + 2] != terminator {
            cursor += 1;
        }
        if cursor + 1 >= data.len() {
            self.kitty_carry = data[start..].to_vec();
            *index = data.len();
            return true;
        }
        let body = String::from_utf8_lossy(&data[*index + marker.len()..cursor]).to_string();
        *index = cursor + 2;
        let (params, payload) = body.split_once(';').unwrap_or((body.as_str(), ""));
        images.push(self.images.command(params, payload));
        true
    }
}
