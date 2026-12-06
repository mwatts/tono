//! Native Omarchy client for Rex.
//!
//! The control connection is a WebSocket at `/api/control` (`rex.control.v1`): `hello`, then
//! `session.bootstrap`, `session.list`, `session.create`, `session.attach`, `session.view`,
//! `session.new_window`, `session.new_split`, `session.focus_direction`, `session.focus_block`,
//! `session.close_window`, `session.destroy`, `session.own_block`, `client.keymap`, `client.key`,
//! and `data.connect`. Each terminal is a second socket at `/api/data` (`rex.data.terminal.v1`):
//! a HELLO with a fresh ticket, a Ghostty snapshot, then output. A dropped connection is opened
//! again with a new ticket. It is never resumed.
//!
//! Block methods used on a terminal: `com.superlogical.terminal.write` and
//! `com.superlogical.terminal.resize`.

pub mod activity;
pub mod clipboard;
pub mod desktop;
pub mod drive;
pub mod keymap;
pub mod kitty;
pub mod model;
pub mod mouse;
pub mod protocol;
pub mod stream;
pub mod terminal;
pub mod theme;
pub mod ui;
pub mod view;
pub mod workspace;

pub use keymap::{normalize_chord, route, Binding, KeyPress, Keymap, Route};
pub use theme::{fallback_palette, ThemeWatch};
