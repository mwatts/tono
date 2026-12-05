//! Connects to one Rex server, restores terminals from a fresh snapshot, and delivers keys.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::keymap::{self, route, KeyPress, Keymap, Route};

/// What the window sends the drive thread.
pub enum ClientEvent {
    Key(KeyPress),
    /// Bytes for the focused terminal, already encoded (a mouse report).
    Write(Vec<u8>),
}
use crate::model::UiModel;
use crate::protocol::{ControlClient, DataClient};
use crate::stream::{self, Piece, StreamScanner};
use crate::theme::ThemeWatch;
use crate::view::{self, SessionView};
use crate::workspace::{close_decision, CloseDecision, PaletteEffect, PendingClose};

pub struct DriveConfig {
    pub server: PathBuf,
    pub type_text: Option<String>,
    pub state_dir: PathBuf,
}

pub fn drive(config: DriveConfig, model: Arc<Mutex<UiModel>>, keys: Receiver<ClientEvent>) {
    let _ = std::fs::create_dir_all(&config.state_dir);
    let mut attempt = 0u32;
    loop {
        match run_once(&config, &model, &keys) {
            Ok(()) => return,
            Err(error) => {
                eprintln!(
                    "tono-omarchy: connection dropped: {error}. reloading from a fresh snapshot"
                );
                if let Ok(mut model) = model.lock() {
                    model.connected = false;
                    model.log(format!(
                        "connection dropped: {error}. reloading from a fresh snapshot"
                    ));
                }
                if matches!(keys.try_recv(), Err(TryRecvError::Disconnected)) {
                    return;
                }
                attempt += 1;
                let pause = Duration::from_millis(300 * attempt.min(10) as u64);
                thread::sleep(pause);
            }
        }
    }
}

fn run_once(
    config: &DriveConfig,
    model: &Arc<Mutex<UiModel>>,
    keys: &Receiver<ClientEvent>,
) -> Result<(), String> {
    let mut theme = ThemeWatch::system();
    {
        let snapshot = theme.poll();
        let mut model = model.lock().map_err(|error| error.to_string())?;
        model.palette = snapshot.palette;
        model.font_name = snapshot.font;
    }
    let mut control = ControlClient::connect(&config.server)?;
    let mut keymap = Keymap::defaults();
    if let Ok(payload) = control.call("client.keymap", keymap::keymap_request(&keymap)) {
        let replaced = keymap::keymap_from_server(&payload);
        if replaced.get("ctrl+k").is_some()
            || payload
                .get("bindings")
                .and_then(|value| value.as_array())
                .is_some_and(|list| !list.is_empty())
        {
            keymap = replaced;
        }
    }
    if let Ok(mut model) = model.lock() {
        model.keymap = keymap.clone();
    }
    let boot = control.call(
        "session.bootstrap",
        json!({ "event_scope": "all", "attach_session_ids": [] }),
    )?;
    let mut sessions = view::parse_sessions(
        boot.get("attach_all")
            .and_then(|value| value.get("sessions")),
    );
    let created_block;
    let session_id = if sessions.is_empty() {
        let created = control.call(
            "session.create",
            json!({ "initial_windows": [view::shell_window()] }),
        )?;
        created_block = created["initial_windows"][0]["block_ids"][0]
            .as_str()
            .map(str::to_string);
        let id = created["session_id"]
            .as_str()
            .ok_or("session.create returned no id")?
            .to_string();
        sessions =
            view::parse_sessions(Some(&control.call("session.list", json!({}))?["sessions"]));
        if sessions.is_empty() {
            sessions.push(view::SessionSummary {
                id: id.clone(),
                label: "session".into(),
            });
        }
        id
    } else {
        created_block = None;
        sessions[0].id.clone()
    };
    let attached = control.call("session.attach", json!({ "session_id": session_id }))?;
    let session_view = view::parse_view(&attached);
    let mut session_id = session_id;
    let mut block_id = created_block
        .or_else(|| focused_block(&session_view))
        .ok_or("the session has no terminal")?;
    {
        let mut model = model.lock().map_err(|error| error.to_string())?;
        model.connected = true;
        adopt(&mut model, &sessions, &session_view);
        let line = format!(
            "connected to {} as {}",
            config.server.display(),
            control.client_id
        );
        eprintln!("tono-omarchy: {line}");
        model.log(line);
    }
    let (mut data, mut scanner) = open_data(&mut control, config, model, &session_id, &block_id)?;
    if let Some(text) = &config.type_text {
        deliver_text(&mut control, &keymap, &session_id, &block_id, text)?;
        let mut model = model.lock().map_err(|error| error.to_string())?;
        model.typed_marker = true;
        model.log("delivered keyboard input to the focused terminal");
        eprintln!("tono-omarchy: delivered keyboard input to the focused terminal");
    }
    let mut since_theme = Instant::now();
    loop {
        let follow = match keys.try_recv() {
            Ok(ClientEvent::Key(key)) => {
                handle_key(&mut control, &keymap, model, &session_id, &block_id, key)?
            }
            Ok(ClientEvent::Write(bytes)) => {
                if !bytes.is_empty() {
                    write_bytes(&mut control, &session_id, &block_id, &bytes)?;
                }
                Follow::Stay
            }
            Err(TryRecvError::Disconnected) => return Ok(()),
            Err(TryRecvError::Empty) => Follow::Stay,
        };
        if let Follow::Open {
            session_id: next_session,
            block_id: next_block,
        } = follow
        {
            // session.create does not attach. data.connect fails with conflict until
            // this connection has called session.attach for that session.
            if next_session != session_id {
                control.call("session.attach", json!({ "session_id": next_session }))?;
            }
            session_id = next_session;
            block_id = next_block;
            let opened = open_data(&mut control, config, model, &session_id, &block_id)?;
            data = opened.0;
            scanner = opened.1;
        }
        match data.read_chunk() {
            Ok(Some(chunk)) => {
                let pieces = scanner.feed(&chunk);
                let mut model = model.lock().map_err(|error| error.to_string())?;
                prepare_feed(&mut model, &block_id);
                for piece in pieces {
                    if let Piece::Output(bytes) = piece {
                        let effect = model.terminal.feed(&bytes);
                        if effect.attention.requests_one_of_each() {
                            crate::desktop::present(&effect.attention);
                        }
                        if let Some(session_index) = model.workspace.machine().selected {
                            let session =
                                &mut model.workspace.machine_mut().sessions[session_index];
                            if let Some(tab) = session.tabs.get_mut(session.selected) {
                                tab.activity = effect.activity;
                            }
                        }
                    }
                }
            }
            Ok(None) => {}
            Err(error) => return Err(error),
        }
        if since_theme.elapsed() > Duration::from_millis(400) {
            let snapshot = theme.poll();
            if snapshot.changed {
                let mut model = model.lock().map_err(|error| error.to_string())?;
                model.palette = snapshot.palette;
                model.font_name = snapshot.font;
                model.log("theme changed");
            }
            since_theme = Instant::now();
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(config.state_dir.join("state.json"))
                .and_then(|mut file| writeln!(file, "{{\"connected\":true}}"));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

enum Follow {
    Stay,
    Open {
        session_id: String,
        block_id: String,
    },
}

fn handle_key(
    control: &mut ControlClient,
    keymap: &Keymap,
    model: &Arc<Mutex<UiModel>>,
    session_id: &str,
    block_id: &str,
    key: KeyPress,
) -> Result<Follow, String> {
    let palette_open = model
        .lock()
        .map(|model| model.workspace.palette.is_some())
        .unwrap_or(false);
    if palette_open {
        let mut guard = model.lock().map_err(|error| error.to_string())?;
        match guard.workspace.palette_input(&key, keymap) {
            PaletteEffect::Ignored | PaletteEffect::Consumed => return Ok(Follow::Stay),
            PaletteEffect::Run(action, arg) => {
                drop(guard);
                return dispatch(control, keymap, model, session_id, block_id, &action, arg);
            }
            PaletteEffect::Show {
                session_id: next_session,
                window_id,
                block_id: next_block,
            } => {
                drop(guard);
                let _ = control.call(
                    "session.focus_window",
                    json!({ "session_id": next_session, "window_id": window_id }),
                );
                return Ok(Follow::Open {
                    session_id: next_session,
                    block_id: next_block,
                });
            }
        }
    }
    match route(keymap, &key) {
        Route::Consumed { action, arg } => {
            dispatch(control, keymap, model, session_id, block_id, &action, arg)
        }
        Route::Terminal(bytes) => {
            if !bytes.is_empty() {
                write_bytes(control, session_id, block_id, &bytes)?;
            }
            Ok(Follow::Stay)
        }
        Route::ServerKey => {
            forward_key(control, session_id, block_id, &key)?;
            Ok(Follow::Stay)
        }
    }
}

fn dispatch(
    control: &mut ControlClient,
    keymap: &Keymap,
    model: &Arc<Mutex<UiModel>>,
    session_id: &str,
    block_id: &str,
    action: &str,
    arg: Option<i32>,
) -> Result<Follow, String> {
    let _ = keymap;
    let mut model_guard = model.lock().map_err(|error| error.to_string())?;
    if action == "close_tab" || action == "close_pane" {
        let tabs = model_guard
            .workspace
            .selected_session()
            .map(|session| session.tabs.len())
            .unwrap_or(0);
        if model_guard.workspace.confirming.is_some() {
            let decision = close_decision(tabs, true);
            model_guard.workspace.confirm();
            drop(model_guard);
            match decision {
                CloseDecision::DestroySession => {
                    let _ = control.call("session.destroy", json!({ "session_id": session_id }));
                }
                CloseDecision::CloseTab => {
                    let _ =
                        control.call("session.close_window", json!({ "session_id": session_id }));
                }
                CloseDecision::Ask => {}
            }
            return Ok(Follow::Stay);
        }
    }
    if action == "new_tab" {
        drop(model_guard);
        let created = control.call(
            "session.new_window",
            json!({ "session_id": session_id, "layout": { "block": { "flavor": view::SHELL_LAYOUT } } }),
        )?;
        return show_created(control, model, session_id, &created, None);
    }
    if action == "new_session" {
        drop(model_guard);
        let created = control.call(
            "session.create",
            json!({ "initial_windows": [view::shell_window()] }),
        )?;
        let next_session = created
            .get("session_id")
            .and_then(|value| value.as_str())
            .unwrap_or(session_id)
            .to_string();
        let window = created
            .get("initial_windows")
            .and_then(|value| value.as_array())
            .and_then(|windows| windows.first());
        let window_id = window
            .and_then(|value| value.get("window_id"))
            .and_then(|value| value.as_str())
            .unwrap_or("window")
            .to_string();
        let next_block = window
            .and_then(|value| value.get("block_ids"))
            .and_then(|value| value.as_array())
            .and_then(|ids| ids.first())
            .and_then(|value| value.as_str())
            .map(str::to_string);
        let Some(next_block) = next_block else {
            return Ok(Follow::Stay);
        };
        {
            let mut model = model.lock().map_err(|error| error.to_string())?;
            let machine = model.workspace.machine_mut();
            machine.sessions.push(crate::workspace::Session {
                id: next_session.clone(),
                label: next_session.clone(),
                tabs: vec![crate::workspace::Tab {
                    id: window_id,
                    label: "tab".into(),
                    panes: vec![crate::workspace::Pane {
                        id: next_block.clone(),
                    }],
                    focused: 0,
                    activity: crate::activity::Activity::Idle,
                }],
                selected: 0,
            });
            machine.selected = Some(machine.sessions.len() - 1);
        }
        return Ok(Follow::Open {
            session_id: next_session,
            block_id: next_block,
        });
    }
    if action == "split_right" || action == "split_down" {
        let direction = if action == "split_right" {
            "horizontal"
        } else {
            "vertical"
        };
        drop(model_guard);
        let created = control.call(
            "session.new_split",
            json!({
                "session_id": session_id,
                "anchor_id": block_id,
                "direction": direction,
                "side": "after",
                "layout": { "block": { "flavor": view::SHELL_LAYOUT } },
                "focus": true,
            }),
        )?;
        return show_created(control, model, session_id, &created, Some(block_id));
    }
    model_guard.workspace.apply(action, arg);
    let next_session = model_guard.workspace.focused_session_id();
    let window_id = model_guard.workspace.focused_window_id();
    let next_block = model_guard.workspace.focused_block_id();
    drop(model_guard);
    if let (Some(next_session), Some(window_id), Some(next_block)) =
        (next_session, window_id, next_block)
    {
        if next_block != block_id || next_session != session_id {
            let _ = control.call(
                "session.focus_window",
                json!({ "session_id": next_session, "window_id": window_id }),
            );
            return Ok(Follow::Open {
                session_id: next_session,
                block_id: next_block,
            });
        }
    }
    let _ = PendingClose::Tab;
    Ok(Follow::Stay)
}

fn show_created(
    control: &mut ControlClient,
    model: &Arc<Mutex<UiModel>>,
    session_id: &str,
    created: &serde_json::Value,
    anchor: Option<&str>,
) -> Result<Follow, String> {
    let window_id = created
        .get("window_id")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    let block_ids = created
        .get("block_ids")
        .and_then(|value| value.as_array())
        .map(|ids| {
            ids.iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let Some(next_block) = block_ids.first().cloned() else {
        return Ok(Follow::Stay);
    };
    let window_id = window_id.unwrap_or_else(|| next_block.clone());
    {
        let mut model = model.lock().map_err(|error| error.to_string())?;
        remember_created(&mut model, session_id, &window_id, &next_block, anchor);
    }
    let _ = control.call(
        "session.focus_window",
        json!({ "session_id": session_id, "window_id": window_id }),
    );
    Ok(Follow::Open {
        session_id: session_id.to_string(),
        block_id: next_block,
    })
}

fn remember_created(
    model: &mut UiModel,
    session_id: &str,
    window_id: &str,
    block_id: &str,
    anchor: Option<&str>,
) {
    let machine = model.workspace.machine_mut();
    let Some(session) = machine
        .sessions
        .iter_mut()
        .find(|session| session.id == session_id)
    else {
        return;
    };
    if let Some(anchor) = anchor {
        if let Some(tab) = session
            .tabs
            .iter_mut()
            .find(|tab| tab.panes.iter().any(|pane| pane.id == anchor) || tab.id == window_id)
        {
            if !tab.panes.iter().any(|pane| pane.id == block_id) {
                tab.panes.push(crate::workspace::Pane {
                    id: block_id.to_string(),
                });
            }
            tab.focused = tab
                .panes
                .iter()
                .position(|pane| pane.id == block_id)
                .unwrap_or(0);
            return;
        }
    }
    session.tabs.push(crate::workspace::Tab {
        id: window_id.to_string(),
        label: window_id.to_string(),
        panes: vec![crate::workspace::Pane {
            id: block_id.to_string(),
        }],
        focused: 0,
        activity: crate::activity::Activity::Idle,
    });
    session.selected = session.tabs.len() - 1;
}

/// The connected block is the focused tab only when the workspace is showing it.
pub fn prepare_feed(model: &mut UiModel, block_id: &str) {
    let tab_focused = model.workspace.focused_block_id().as_deref() == Some(block_id);
    model.terminal.set_focus(tab_focused, model.window_focused);
}

fn open_data(
    control: &mut ControlClient,
    config: &DriveConfig,
    model: &Arc<Mutex<UiModel>>,
    session_id: &str,
    block_id: &str,
) -> Result<(DataClient, StreamScanner), String> {
    let _ = control.call(
        "session.own_block",
        json!({ "session_id": session_id, "block_ids": [block_id], "mode": "take" }),
    );
    let _ = control.call_block(
        "com.superlogical.terminal.resize",
        session_id,
        block_id,
        json!({ "columns": 80, "rows": 24, "cell_width_px": 9, "cell_height_px": 18 }),
    );
    let ticket = control.call(
        "data.connect",
        json!({
            "session_id": session_id,
            "block_id": block_id,
            "data_ref_id": "terminal",
            "subprotocol": "rex.data.terminal.v1",
        }),
    )?;
    let ticket = ticket["ticket"]
        .as_str()
        .ok_or("the server issued no ticket")?
        .to_string();
    let plan = stream::reconnect_plan();
    if plan.sends_resume || !plan.fresh_snapshot {
        return Err("refusing to resume a terminal stream".into());
    }
    let mut data = DataClient::open_fresh(&config.server, &ticket)?;
    let mut scanner = StreamScanner::new(data.nonce);
    let mut raw = Vec::new();
    let opened = Instant::now();
    while opened.elapsed() < Duration::from_millis(800) {
        if let Some(chunk) = data.read_chunk()? {
            raw.extend(chunk);
            if stream::snapshot_len(&raw).ok().flatten().is_some()
                && opened.elapsed() > Duration::from_millis(200)
            {
                break;
            }
        }
    }
    {
        let mut model = model.lock().map_err(|error| error.to_string())?;
        if stream::snapshot_len(&raw).ok().flatten().is_some() {
            let visible = stream::prepare_restore(&mut scanner, &raw)?;
            model.terminal.restore_stream(&visible)?;
        }
        prepare_feed(&mut model, block_id);
        model.log("restored the terminal from a fresh snapshot");
        eprintln!("tono-omarchy: restored the terminal from a fresh snapshot");
    }
    Ok((data, scanner))
}

fn deliver_text(
    control: &mut ControlClient,
    keymap: &Keymap,
    session_id: &str,
    block_id: &str,
    text: &str,
) -> Result<(), String> {
    for ch in text.chars() {
        let key = if ch == '\n' {
            KeyPress::new("enter", "", false, false, false)
        } else {
            let name = ch.to_string();
            KeyPress::new(&name, &name, false, false, false)
        };
        match route(keymap, &key) {
            Route::Terminal(bytes) if !bytes.is_empty() => {
                write_bytes(control, session_id, block_id, &bytes)?
            }
            Route::ServerKey => forward_key(control, session_id, block_id, &key)?,
            Route::Consumed { .. } | Route::Terminal(_) => {}
        }
    }
    Ok(())
}

fn forward_key(
    control: &mut ControlClient,
    session_id: &str,
    block_id: &str,
    key: &KeyPress,
) -> Result<(), String> {
    control.call(
        "client.key",
        json!({
            "session_id": session_id,
            "block_id": block_id,
            "key": {
                "key": key_name(key),
                "mods": mods_of(key),
                "consumed_mods": "",
                "text": key.text,
                "unshifted_codepoint": key.text.chars().next().unwrap_or('\0') as u32,
                "composing": false,
                "action": "press",
            }
        }),
    )?;
    Ok(())
}

fn write_bytes(
    control: &mut ControlClient,
    session_id: &str,
    block_id: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let data = String::from_utf8_lossy(bytes).to_string();
    control.call_block(
        "com.superlogical.terminal.write",
        session_id,
        block_id,
        json!({ "data": data }),
    )?;
    Ok(())
}

fn adopt(model: &mut UiModel, sessions: &[view::SessionSummary], shown: &SessionView) {
    let machine = model.workspace.machine_mut();
    machine.sessions = sessions
        .iter()
        .map(|summary| {
            let tabs = if summary.id == shown.session_id {
                shown
                    .windows
                    .iter()
                    .map(|window| {
                        let mut tab = crate::workspace::Tab {
                            id: window.id.clone(),
                            label: window.label.clone(),
                            panes: window
                                .panes
                                .iter()
                                .map(|pane| crate::workspace::Pane {
                                    id: pane.block_id.clone(),
                                })
                                .collect(),
                            focused: 0,
                            activity: crate::activity::Activity::Idle,
                        };
                        if tab.panes.is_empty() {
                            tab.panes.push(crate::workspace::Pane { id: "pane".into() });
                        }
                        tab
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let selected = if tabs.is_empty() { 0 } else { 0 };
            crate::workspace::Session {
                id: summary.id.clone(),
                label: summary.label.clone(),
                tabs,
                selected,
            }
        })
        .collect();
    machine.selected = machine
        .sessions
        .iter()
        .position(|session| session.id == shown.session_id)
        .or(if machine.sessions.is_empty() {
            None
        } else {
            Some(0)
        });
}

fn focused_block(view: &SessionView) -> Option<String> {
    let window = view.windows.first()?;
    window
        .focused_block_id
        .clone()
        .or_else(|| window.panes.first().map(|pane| pane.block_id.clone()))
}

fn mods_of(key: &KeyPress) -> String {
    let mut mods = Vec::new();
    if key.shift {
        mods.push("shift");
    }
    if key.ctrl {
        mods.push("ctrl");
    }
    if key.alt {
        mods.push("alt");
    }
    mods.join("+")
}

fn key_name(key: &KeyPress) -> String {
    match key.key.as_str() {
        "enter" => "enter".into(),
        "tab" => "tab".into(),
        "backspace" => "backspace".into(),
        "escape" => "escape".into(),
        "up" => "arrow_up".into(),
        "down" => "arrow_down".into(),
        "left" => "arrow_left".into(),
        "right" => "arrow_right".into(),
        other
            if other.chars().count() == 1
                && other.chars().next().unwrap().is_ascii_alphabetic() =>
        {
            format!("key_{}", other.to_lowercase())
        }
        other => other.into(),
    }
}

pub fn state_dir() -> PathBuf {
    if let Some(state) = std::env::var_os("XDG_STATE_HOME") {
        return PathBuf::from(state).join("tono-omarchy");
    }
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".local/state/tono-omarchy"))
        .unwrap_or_else(|| PathBuf::from("tono-omarchy"))
}

pub fn config_dir() -> PathBuf {
    if let Some(config) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(config).join("tono-omarchy");
    }
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".config/tono-omarchy"))
        .unwrap_or_else(|| PathBuf::from("tono-omarchy"))
}

/// Resolve the server socket. `--server` wins, then `REX_SERVER`. There is no implicit
/// connection to a socket this process was not pointed at.
pub fn server_path(argument: Option<&str>) -> Result<PathBuf, String> {
    let text = argument
        .map(str::to_string)
        .or_else(|| std::env::var("REX_SERVER").ok())
        .ok_or("pass --server or set REX_SERVER")?;
    let path = text.trim().trim_start_matches("unix://");
    if !path.starts_with('/') {
        return Err(format!("not a unix socket: {text}"));
    }
    Ok(PathBuf::from(path))
}

pub fn remember_state(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join("state.json"), b"{}\n");
}
