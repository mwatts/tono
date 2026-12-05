//! OSC 52 clipboard policy. Only the focused visible terminal may write, only up to 8 MiB,
//! last write wins, and a read is never answered.

use base64::Engine;

/// 8 MiB, the most a program may place on the clipboard.
pub const MAX_COPY_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Default)]
pub struct ClipboardGate {
    text: Option<String>,
    /// Always zero. This client never answers a clipboard read.
    reads_answered: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyOutcome {
    Accepted,
    Dropped(&'static str),
    /// The program asked to read the clipboard. There is no reply.
    ReadIgnored,
}

impl ClipboardGate {
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    pub fn reads_answered(&self) -> u32 {
        self.reads_answered
    }

    /// `payload` is the OSC 52 data after the selection, either `?` or base64.
    pub fn take(&mut self, payload: &str, focused_visible: bool) -> CopyOutcome {
        let payload = payload.trim();
        if payload.is_empty() || payload == "?" {
            return CopyOutcome::ReadIgnored;
        }
        if !focused_visible {
            return CopyOutcome::Dropped("the terminal is not the focused visible one");
        }
        let bytes = match base64::engine::general_purpose::STANDARD.decode(payload) {
            Ok(bytes) => bytes,
            Err(_) => match base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload) {
                Ok(bytes) => bytes,
                Err(_) => return CopyOutcome::Dropped("the clipboard payload is not base64"),
            },
        };
        self.take_bytes(&bytes, true)
    }

    pub fn take_bytes(&mut self, bytes: &[u8], focused_visible: bool) -> CopyOutcome {
        if !focused_visible {
            return CopyOutcome::Dropped("the terminal is not the focused visible one");
        }
        if bytes.len() > MAX_COPY_BYTES {
            return CopyOutcome::Dropped("it is over the 8 MiB a program may copy");
        }
        let Ok(text) = String::from_utf8(bytes.to_vec()) else {
            return CopyOutcome::Dropped("the clipboard payload is not utf-8");
        };
        self.text = Some(text);
        CopyOutcome::Accepted
    }

    /// Bytes to write back to the program. Always none: a read is never answered.
    pub fn reply(&self) -> Option<Vec<u8>> {
        None
    }
}
