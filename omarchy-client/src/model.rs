//! What the window draws. The drive thread writes it; the window reads it.

use crate::keymap::Keymap;
use crate::terminal::Terminal;
use crate::theme::{fallback_font, fallback_palette, Palette};
use crate::workspace::Workspace;

pub struct UiModel {
    pub workspace: Workspace,
    pub terminal: Terminal,
    pub palette: Palette,
    pub keymap: Keymap,
    pub font_name: String,
    pub connected: bool,
    pub log: Vec<String>,
    pub typed_marker: bool,
    pub window_focused: bool,
}

impl UiModel {
    pub fn new() -> Self {
        Self {
            workspace: Workspace::new("This machine"),
            terminal: Terminal::blank(80, 24),
            palette: fallback_palette(),
            keymap: Keymap::defaults(),
            font_name: fallback_font(),
            connected: false,
            log: Vec::new(),
            typed_marker: false,
            window_focused: true,
        }
    }

    pub fn log(&mut self, line: impl Into<String>) {
        self.log.push(line.into());
        if self.log.len() > 200 {
            let extra = self.log.len() - 200;
            self.log.drain(0..extra);
        }
    }
}
