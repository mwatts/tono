//! Gating tests. They call the shipped keymap, theme, activity, clipboard, and connection code.

use base64::Engine;
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

use tono_omarchy::activity::{self, Activity};
use tono_omarchy::clipboard::{ClipboardGate, CopyOutcome, MAX_COPY_BYTES};
use tono_omarchy::drive::{self, ClientEvent};
use tono_omarchy::keymap::{self, Keymap, Route};
use tono_omarchy::kitty::{ImageOutcome, KittyImages};
use tono_omarchy::mouse::{self, MouseButton, MouseModes};
use tono_omarchy::stream::{self, Piece};
use tono_omarchy::terminal::Terminal;
use tono_omarchy::theme::{self, ThemeWatch};
use tono_omarchy::ui::{self, PointerKind};
use tono_omarchy::workspace::{self, CloseDecision, PaletteEffect, PaletteKind, Workspace};
use tono_omarchy::{route, KeyPress as Press};

#[test]
fn default_bindings_equal_the_using_tono_shortcut_table() {
    let docs = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../docs/using-tono.md"
    ))
    .expect("docs/using-tono.md");
    let from_docs = chords_from_shortcut_table(&docs);
    let from_keymap: BTreeSet<String> = Keymap::defaults().chords().into_iter().collect();
    let missing: Vec<_> = from_docs.difference(&from_keymap).cloned().collect();
    let extra: Vec<_> = from_keymap.difference(&from_docs).cloned().collect();
    assert!(
        from_docs.len() > 40,
        "the shortcut table parser found too few chords"
    );
    assert!(
        missing.is_empty() && extra.is_empty(),
        "shortcut table and Keymap::defaults() differ\nmissing from the keymap: {missing:?}\nextra in the keymap: {extra:?}"
    );
}

#[test]
fn bound_key_is_consumed_and_unbound_key_is_encoded() {
    let keymap = Keymap::defaults();
    let bound = Press::new("c", "", true, false, true);
    match route(&keymap, &bound) {
        Route::Consumed { action, .. } => assert_eq!(action, "copy"),
        other => panic!("ctrl+shift+c reached the terminal: {other:?}"),
    }
    let unbound = Press::new("c", "c", true, false, false);
    match route(&keymap, &unbound) {
        Route::Terminal(bytes) => {
            assert_eq!(bytes, vec![0x03], "ctrl+c is encoded as a control byte")
        }
        other => panic!("ctrl+c was consumed: {other:?}"),
    }
    let letter = Press::new("x", "x", false, false, false);
    match route(&keymap, &letter) {
        Route::Terminal(bytes) => assert_eq!(bytes, b"x"),
        other => panic!("x was consumed: {other:?}"),
    }
    let palette = Press::new("p", "p", true, false, true);
    assert!(
        matches!(route(&keymap, &palette), Route::Consumed { action, .. } if action == "palette")
    );
}

#[test]
fn server_keymap_replaces_defaults_and_forwards_unknown_actions() {
    let payload = serde_json::json!({
        "bindings": [
            { "keys": ["ctrl+k"], "action": "change_session" },
            { "keys": ["ctrl+shift+p"], "action": "client.key.forward" }
        ]
    });
    let keymap = keymap::keymap_from_server(&payload);
    assert!(
        keymap.get("ctrl+shift+t").is_none(),
        "a chord the server left out is unbound"
    );
    assert_eq!(keymap.get("ctrl+k").unwrap().action, "change_session");
    let forwarded = Press::new("p", "", true, false, true);
    assert!(matches!(route(&keymap, &forwarded), Route::ServerKey));
    let letter = Press::new("x", "x", false, false, false);
    assert!(matches!(route(&keymap, &letter), Route::Terminal(bytes) if bytes == b"x"));
}

#[test]
fn colors_toml_parses_and_second_write_is_a_change() {
    let dir = temp_dir("theme");
    let path = dir.join("colors.toml");
    std::fs::write(
        &path,
        "background = \"#111111\"\nforeground = \"#eeeeee\"\naccent = \"#ff0000\"\n",
    )
    .unwrap();
    let mut watch = ThemeWatch::open(&dir);
    let first = watch.snapshot().clone();
    assert!(!first.changed, "the first read is the baseline");
    assert!(!first.fallback);
    assert_eq!(first.palette.background, "#111111");
    assert_eq!(first.palette.foreground, "#eeeeee");
    assert_eq!(first.palette.accent, "#ff0000");
    assert_eq!(
        first.palette.ansi[0], "#111111",
        "terminal black follows background"
    );
    assert_eq!(
        first.palette.ansi[1], "#ff0000",
        "a missing red follows accent"
    );
    assert_eq!(first.palette.ansi[7], "#eeeeee");
    std::fs::write(
        &path,
        "background = \"#222222\"\nforeground = \"#f8f8f8\"\naccent = \"#00ff00\"\nred = \"#aa0000\"\n",
    )
    .unwrap();
    let second = watch.poll();
    assert!(second.changed, "a second write of colors.toml is a change");
    assert_eq!(second.palette.background, "#222222");
    assert_eq!(
        second.palette.ansi[0], "#222222",
        "terminal colors moved with colors.toml"
    );
    assert_eq!(second.palette.ansi[1], "#aa0000");
    assert_eq!(second.palette.foreground, "#f8f8f8");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn absent_theme_directory_uses_the_fallback_palette() {
    let dir = temp_dir("missing-theme");
    let _ = std::fs::remove_dir_all(&dir);
    let watch = ThemeWatch::open(&dir);
    assert!(watch.snapshot().fallback);
    assert_eq!(watch.snapshot().palette, theme::fallback_palette());
    assert_eq!(watch.snapshot().font.is_empty(), false);
    let live = ThemeWatch::system();
    assert!(!live.snapshot().palette.background.is_empty());
}

#[test]
fn osc_7501_maps_to_working_waiting_and_failed() {
    assert_eq!(activity::map_state("working"), Some(Activity::Working));
    assert_eq!(activity::map_state("blocked"), Some(Activity::Waiting));
    assert_eq!(activity::map_state("error"), Some(Activity::Failed));
    assert_eq!(activity::map_state("done"), Some(Activity::Finished));
    let record = activity::parse_report("state=working:id=brew").unwrap();
    assert_eq!(record.activity, Activity::Working);
    let waiting = activity::parse_report("state=blocked").unwrap();
    assert_eq!(waiting.activity, Activity::Waiting);
    let failed = activity::parse_report("state=error").unwrap();
    assert_eq!(failed.activity, Activity::Failed);

    let mut terminal = Terminal::blank(40, 8);
    terminal.set_focus(false, true);
    let effect = terminal.feed(b"\x1b]7501;state=blocked\x07");
    assert_eq!(effect.activity, Activity::Waiting);
    assert_eq!(terminal.activity, Activity::Waiting);
}

#[test]
fn unfocused_wait_failure_or_finish_requests_one_notification_and_one_sound() {
    for activity in [Activity::Waiting, Activity::Failed, Activity::Finished] {
        let attention = activity::attention_for(activity, false, true, "build", "session");
        assert_eq!(attention.notification.iter().count(), 1, "{activity:?}");
        assert_eq!(attention.sound.iter().count(), 1, "{activity:?}");
        assert!(attention.requests_one_of_each());
    }
    let mut terminal = Terminal::blank(40, 8);
    terminal.set_focus(false, false);
    let effect = terminal.feed(b"\x1b]7501;state=error\x07");
    assert_eq!(effect.activity, Activity::Failed);
    assert_eq!(effect.attention.notification.iter().count(), 1);
    assert_eq!(effect.attention.sound.iter().count(), 1);
    let again = terminal.feed(b"\x1b]7501;state=done\x07");
    assert_eq!(again.activity, Activity::Finished);
    assert_eq!(again.attention.notification.iter().count(), 1);
    assert_eq!(again.attention.sound.iter().count(), 1);
}

#[test]
fn focused_tab_requests_no_notification_or_sound() {
    for activity in [
        Activity::Waiting,
        Activity::Failed,
        Activity::Finished,
        Activity::Working,
    ] {
        let attention = activity::attention_for(activity, true, true, "build", "session");
        assert!(attention.notification.is_none(), "{activity:?}");
        assert!(attention.sound.is_none(), "{activity:?}");
    }
    let mut terminal = Terminal::blank(40, 8);
    let effect = terminal.feed(b"\x1b]7501;state=blocked\x07");
    assert_eq!(effect.activity, Activity::Waiting);
    assert!(effect.attention.notification.is_none());
    assert!(effect.attention.sound.is_none());
    let working = activity::attention_for(Activity::Working, false, false, "build", "session");
    assert!(working.notification.is_none());
    assert!(working.sound.is_none());
}

#[test]
fn osc_52_over_8mib_or_from_an_unfocused_terminal_is_dropped_and_a_read_is_never_answered() {
    let mut gate = ClipboardGate::default();
    assert_eq!(gate.take("?", true), CopyOutcome::ReadIgnored);
    assert_eq!(gate.take("", true), CopyOutcome::ReadIgnored);
    assert_eq!(gate.reads_answered(), 0);
    assert!(gate.reply().is_none());

    let oversized = vec![b'a'; MAX_COPY_BYTES + 1];
    let encoded = base64::engine::general_purpose::STANDARD.encode(&oversized);
    assert!(matches!(gate.take(&encoded, true), CopyOutcome::Dropped(_)));
    assert!(gate.text().is_none());
    assert!(matches!(
        gate.take_bytes(&oversized, true),
        CopyOutcome::Dropped(_)
    ));

    assert!(matches!(gate.take("YQ==", false), CopyOutcome::Dropped(_)));
    assert_eq!(gate.take("YQ==", true), CopyOutcome::Accepted);
    assert_eq!(gate.text(), Some("a"));
    assert_eq!(gate.take("Yg==", true), CopyOutcome::Accepted);
    assert_eq!(gate.text(), Some("b"), "last write wins");
    assert_eq!(gate.reads_answered(), 0);
    assert!(gate.reply().is_none());

    let mut hidden = Terminal::blank(20, 4);
    hidden.set_focus(false, true);
    let effect = hidden.feed(b"\x1b]52;c;YQ==\x07");
    assert!(matches!(effect.clipboard, Some(CopyOutcome::Dropped(_))));
    assert!(effect.reply.is_none());
    assert_eq!(hidden.clipboard.reads_answered(), 0);
    let query = hidden.feed(b"\x1b]52;c;?\x07");
    assert!(matches!(query.clipboard, Some(CopyOutcome::ReadIgnored)));
    assert!(query.reply.is_none());
    assert_eq!(hidden.clipboard.reads_answered(), 0);
}

#[test]
fn control_connection_speaks_hello_and_a_request_from_its_start_state() {
    let path = temp_dir("sock").join("rex.sock");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let (hello_tx, hello_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        read_http(&mut stream);
        stream
            .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Protocol: rex.control.v1\r\n\r\n")
            .unwrap();
        let (_opcode, hello) = read_client_frame(&mut stream).expect("hello");
        hello_tx.send(hello).unwrap();
        write_server_text(
            &mut stream,
            r#"{"type":"welcome","protocol":"rex.control.v1","client":{"id":"client-1","reconnect_token":"token-1"},"api_revision":37}"#,
        );
        let (_opcode, request) = read_client_frame(&mut stream).expect("request");
        let value: serde_json::Value = serde_json::from_slice(&request).unwrap();
        let id = value["id"].as_str().unwrap();
        let response = format!(
            r#"{{"type":"response","id":"{id}","payload":{{"attach_all":{{"sessions":[{{"session_id":"s1","label":"bold-fjord"}}]}}}}}}"#
        );
        write_server_text(&mut stream, &response);
        std::thread::sleep(Duration::from_millis(200));
    });
    let mut client = tono_omarchy::protocol::ControlClient::connect(&path).expect("connect");
    let hello = String::from_utf8(hello_rx.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
    assert!(hello.contains("\"type\":\"hello\""), "{hello}");
    assert!(hello.contains("\"api_revision\":12"), "{hello}");
    assert!(hello.contains("\"api_min_revision\":10"), "{hello}");
    assert_eq!(client.client_id, "client-1");
    assert_eq!(client.reconnect_token, "token-1");
    assert_eq!(client.api_revision, 37);
    let payload = client
        .call(
            "session.bootstrap",
            serde_json::json!({ "event_scope": "all", "attach_session_ids": [] }),
        )
        .unwrap();
    let sessions = tono_omarchy::view::parse_sessions(
        payload
            .get("attach_all")
            .and_then(|value| value.get("sessions")),
    );
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "s1");
    assert_eq!(sessions[0].label, "bold-fjord");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn fresh_snapshot_hello_never_resumes_and_the_tail_is_what_is_shown() {
    let plan = stream::reconnect_plan();
    assert!(plan.fresh_snapshot);
    assert!(!plan.sends_resume);
    let ticket = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0u8; 16]);
    let path = temp_dir("data").join("rex.sock");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let (frame_tx, frame_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        read_http(&mut stream);
        stream
            .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Protocol: rex.data.terminal.v1\r\n\r\n")
            .unwrap();
        let (opcode, hello) = read_client_frame(&mut stream).expect("data hello");
        frame_tx.send((opcode, hello)).unwrap();
        let mut welcome = vec![0u8; 32];
        welcome[0] = stream::WELCOME;
        welcome[24] = 7;
        write_server_binary(&mut stream, &welcome);
        std::thread::sleep(Duration::from_millis(200));
    });
    let client =
        tono_omarchy::protocol::DataClient::open_fresh(&path, &ticket).expect("data connect");
    assert_eq!(client.nonce, 7);
    let (opcode, hello) = frame_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(opcode, 0x2);
    assert_eq!(hello, stream::hello_frame(&[0u8; 16]));
    assert_eq!(hello[0], stream::HELLO);
    assert_ne!(hello[0], stream::RESUME);

    let mut bytes = b"GHOSTSNP".to_vec();
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&6u16.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(b"MARKER\r\n");
    assert_eq!(stream::snapshot_len(&bytes).unwrap(), Some(20));
    let mut terminal = Terminal::blank(80, 24);
    terminal.feed(b"stale");
    let skipped = terminal.restore_stream(&bytes).unwrap();
    assert_eq!(skipped, 20);
    assert_eq!(terminal.text(), "MARKER");
    assert!(!terminal.text().contains("GHOSTSNP"));
    assert!(
        !terminal.text().contains("stale"),
        "a reconnect replaces the grid"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn prior_snapshot_text_is_visible_after_restore() {
    let bytes = snapshot_with_cells(16, 3, "PRIOR_CELL", 1, b"AFTER");
    assert!(
        !bytes
            .windows(b"PRIOR_CELL".len())
            .any(|window| window == b"PRIOR_CELL"),
        "prior text is stored as cell words, so a raw copy of the snapshot cannot show it"
    );
    let mut terminal = Terminal::blank(80, 24);
    terminal.feed(b"stale-grid");
    let consumed = terminal.restore_stream(&bytes).unwrap();
    assert!(consumed < bytes.len());
    assert_eq!(terminal.text(), "PRIOR_CELL\nAFTER");
    assert!(!terminal.text().contains("stale-grid"));
    assert!(!terminal.text().contains("GHOSTSNP"));
    assert!(!terminal.text().contains("STALE"));
}

#[test]
fn dropped_connection_retries_from_a_fresh_snapshot() {
    let ticket = [7u8; 16];
    let ticket_text = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ticket);
    let dir = temp_dir("retry");
    let path = dir.join("rex.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let hellos = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<u8>>::new()));
    let generation = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let accept_hellos = std::sync::Arc::clone(&hellos);
    let accept_generation = std::sync::Arc::clone(&generation);
    std::thread::spawn(move || {
        for _ in 0..8 {
            let Ok((stream, _)) = listener.accept() else {
                break;
            };
            let hellos = std::sync::Arc::clone(&accept_hellos);
            let generation = std::sync::Arc::clone(&accept_generation);
            let ticket_text = ticket_text.clone();
            std::thread::spawn(move || {
                serve_rex(stream, &ticket_text, &hellos, &generation);
            });
        }
    });

    let (key_tx, key_rx) = std::sync::mpsc::channel();
    let model = std::sync::Arc::new(std::sync::Mutex::new(tono_omarchy::model::UiModel::new()));
    let drive_model = std::sync::Arc::clone(&model);
    let server = path.clone();
    let state_dir = dir.join("state");
    let worker = std::thread::spawn(move || {
        drive::drive(
            drive::DriveConfig {
                server,
                type_text: None,
                state_dir,
            },
            drive_model,
            key_rx,
        );
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(12);
    while std::time::Instant::now() < deadline {
        if model.lock().unwrap().terminal.text().contains("PRIOR_CELL") {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    drop(key_tx);
    let _ = worker.join();
    let text = model.lock().unwrap().terminal.text();
    assert!(
        text.contains("PRIOR_CELL"),
        "the retry must show the new snapshot's cells, got {text:?}"
    );
    assert!(
        !text.contains("STALE_CELL"),
        "the retry must not keep the dropped stream's cells, got {text:?}"
    );
    let recorded = hellos.lock().unwrap().clone();
    assert!(
        recorded.len() >= 2,
        "a dropped data stream must be opened again, saw {} hellos",
        recorded.len()
    );
    let expected = stream::hello_frame(&ticket);
    for hello in &recorded {
        assert_eq!(hello, &expected, "each open must be a fresh HELLO");
        assert_eq!(hello[0], stream::HELLO);
        assert_ne!(hello[0], stream::RESUME);
        assert_ne!(hello.len(), 25, "RESUME is 25 bytes");
    }
}

fn serve_rex(
    mut stream: UnixStream,
    ticket: &str,
    hellos: &std::sync::Mutex<Vec<Vec<u8>>>,
    generation: &std::sync::atomic::AtomicUsize,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(8)));
    let header = read_http_text(&mut stream);
    let data = header.contains("GET /api/data");
    let protocol = if data {
        "rex.data.terminal.v1"
    } else {
        "rex.control.v1"
    };
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Protocol: {protocol}\r\n\r\n"
    );
    if stream.write_all(response.as_bytes()).is_err() {
        return;
    }
    if data {
        let Some((opcode, hello)) = read_client_frame(&mut stream) else {
            return;
        };
        if opcode != 0x2 {
            return;
        }
        hellos.lock().unwrap().push(hello);
        let mut welcome = vec![0u8; 32];
        welcome[0] = stream::WELCOME;
        welcome[24] = 9;
        write_server_binary(&mut stream, &welcome);
        let which = generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let line = if which == 0 {
            "STALE_CELL"
        } else {
            "PRIOR_CELL"
        };
        let snapshot = snapshot_with_cells(16, 3, line, 1, b"");
        write_server_binary(&mut stream, &snapshot);
        if which == 0 {
            std::thread::sleep(Duration::from_millis(500));
            let _ = stream.shutdown(std::net::Shutdown::Both);
        } else {
            let _ = stream.set_read_timeout(None);
            while read_client_frame(&mut stream).is_some() {}
        }
        return;
    }
    loop {
        let Some((opcode, payload)) = read_client_frame(&mut stream) else {
            break;
        };
        if opcode == 0x8 {
            break;
        }
        if opcode == 0x9 {
            write_server_frame(&mut stream, 0xA, &payload);
            continue;
        }
        if opcode != 0x1 {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&payload) else {
            continue;
        };
        let kind = value
            .get("type")
            .and_then(|item| item.as_str())
            .unwrap_or("");
        if kind == "hello" {
            write_server_text(
                &mut stream,
                r#"{"type":"welcome","protocol":"rex.control.v1","client":{"id":"client-1","reconnect_token":"token-1"},"api_revision":37}"#,
            );
            continue;
        }
        if kind != "request" {
            continue;
        }
        let id = value
            .get("id")
            .and_then(|item| item.as_str())
            .unwrap_or("0");
        let method = value
            .get("method")
            .and_then(|item| item.as_str())
            .unwrap_or("");
        let body = match method {
            "session.bootstrap" => {
                r#"{"attach_all":{"sessions":[{"session_id":"s1","label":"bold-fjord"}]}}"#
                    .to_string()
            }
            "session.attach" => {
                r#"{"view":{"session_id":"s1","label":"bold-fjord","active_window_id":"w1","windows":[{"window_id":"w1","focused_block_id":"b1","layers":[{"layout":{"block_id":"b1"},"blocks":[{"block_id":"b1","creator_name":"com.superlogical.terminal"}]}]}]}}"#.to_string()
            }
            "data.connect" => format!(r#"{{"ticket":"{ticket}"}}"#),
            _ => "{}".to_string(),
        };
        write_server_text(
            &mut stream,
            &format!(r#"{{"type":"response","id":"{id}","payload":{body}}}"#),
        );
    }
}

/// A version-1 snapshot whose viewport row 0 is `line`, encoded the way Rex writes cells:
/// three style entries to skip, then 4-byte cell words.
fn snapshot_with_cells(cols: u16, rows: u16, line: &str, cursor_y: u16, tail: &[u8]) -> Vec<u8> {
    assert!(line.len() <= cols as usize);
    assert!(cursor_y < rows);
    let mut out = b"GHOSTSNP".to_vec();
    out.extend_from_slice(&1u16.to_le_bytes());
    let mut terminal = vec![0u8; 23];
    terminal[0..2].copy_from_slice(&cols.to_le_bytes());
    terminal[2..4].copy_from_slice(&rows.to_le_bytes());
    push_record(&mut out, 1, &terminal);
    let mut screen = vec![0u8; 16];
    screen[2..4].copy_from_slice(&1u16.to_le_bytes());
    screen[14..16].copy_from_slice(&cursor_y.to_le_bytes());
    push_record(&mut out, 2, &screen);
    let mut page = Vec::new();
    page.extend_from_slice(&cols.to_le_bytes());
    page.extend_from_slice(&rows.to_le_bytes());
    page.extend_from_slice(&3u16.to_le_bytes());
    page.extend_from_slice(&0u16.to_le_bytes());
    page.extend_from_slice(&[0u8; 12]);
    page.extend(std::iter::repeat(0u8).take(3 * 18));
    for row in 0..rows {
        if row == 0 {
            page.push(0x20);
            page.extend_from_slice(&(line.chars().count() as u16).to_le_bytes());
            for ch in line.chars() {
                let word = (ch as u32) << 2;
                page.extend_from_slice(&word.to_le_bytes());
            }
        } else {
            page.push(0);
            page.extend_from_slice(&0u16.to_le_bytes());
        }
    }
    page.extend_from_slice(&0u32.to_le_bytes());
    push_record(&mut out, 3, &page);
    push_record(&mut out, 6, &[]);
    out.extend_from_slice(tail);
    out
}

fn push_record(out: &mut Vec<u8>, tag: u16, payload: &[u8]) {
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(payload);
}

fn read_http_text(stream: &mut UnixStream) -> String {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while !buf.windows(4).any(|window| window == b"\r\n\r\n") {
        if stream.read_exact(&mut byte).is_err() {
            break;
        }
        buf.push(byte[0]);
        if buf.len() > 8192 {
            break;
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

#[test]
fn mouse_reports_only_when_the_program_enables_tracking() {
    let mut modes = MouseModes::default();
    assert!(mouse::mouse_report(&modes, MouseButton::Left, 1, 1, true).is_none());
    let mut terminal = Terminal::blank(80, 24);
    terminal.feed(b"\x1b[?1000h");
    modes = terminal.mouse.clone();
    let report =
        mouse::mouse_report(&modes, MouseButton::Left, 2, 3, true).expect("tracking is on");
    assert!(!report.is_empty());
    terminal.feed(b"\x1b[?1006h");
    let sgr = mouse::mouse_report(&terminal.mouse, MouseButton::Left, 2, 3, true).unwrap();
    let text = String::from_utf8(sgr).unwrap();
    assert!(text.contains("\u{1b}[<0;2;3M"), "{text:?}");
    terminal.feed(b"\x1b[?1000l");
    assert!(mouse::mouse_report(&terminal.mouse, MouseButton::Left, 1, 1, true).is_none());
}

#[test]
fn inline_kitty_image_is_shown_and_file_or_shared_memory_is_refused() {
    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[9, 8, 7, 255]).unwrap();
    }
    let payload = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
    let mut images = KittyImages::default();
    match images.command("a=T,f=100,t=d", &payload) {
        ImageOutcome::Shown(image) => {
            assert_eq!(image.width, 1);
            assert_eq!(image.height, 1);
            assert_eq!(&image.rgba[..4], &[9, 8, 7, 255]);
        }
        other => panic!("inline png was not shown: {other:?}"),
    }
    assert_eq!(images.images.len(), 1);
    match images.command("a=T,f=100", &payload) {
        ImageOutcome::Shown(_) => {}
        other => panic!("omitted t defaults to inline and should show: {other:?}"),
    }
    for (params, word) in [("t=f", "file"), ("t=t", "temporary"), ("t=s", "shared")] {
        match images.command(params, "/no/such/path") {
            ImageOutcome::Refused { reason } => assert!(reason.contains(word), "{reason}"),
            other => panic!("{params} was not refused: {other:?}"),
        }
    }
    assert_eq!(images.images.len(), 2, "refused commands add no image");

    let mut terminal = Terminal::blank(20, 5);
    let sequence = format!("\u{1b}_Ga=T,f=100,t=d;{payload}\u{1b}\\");
    let effect = terminal.feed(sequence.as_bytes());
    assert!(matches!(
        effect.images.first(),
        Some(ImageOutcome::Shown(_))
    ));
    assert_eq!(terminal.images().len(), 1);
    let refused = format!("\u{1b}_Gt=f;{payload}\u{1b}\\");
    let effect = terminal.feed(refused.as_bytes());
    assert!(matches!(
        effect.images.first(),
        Some(ImageOutcome::Refused { .. })
    ));
    assert_eq!(terminal.images().len(), 1);
}

#[test]
fn workspace_lists_commands_sessions_tabs_and_machines_and_the_last_tab_closes_the_session() {
    assert_eq!(workspace::close_decision(2, false), CloseDecision::Ask);
    assert_eq!(
        workspace::close_decision(1, true),
        CloseDecision::DestroySession
    );
    assert_eq!(workspace::close_decision(2, true), CloseDecision::CloseTab);

    let mut workspace = Workspace::new("This machine");
    workspace.new_session();
    workspace.new_tab();
    workspace.apply("split_right", None);
    let panes = workspace.selected_session().unwrap().tabs[0].panes.len();
    assert!(panes >= 1);
    workspace.palette = Some(PaletteKind::Commands);
    let entries = workspace.palette_entries(&Keymap::defaults());
    assert!(entries.iter().any(|entry| entry.starts_with("command ")));
    assert!(entries.iter().any(|entry| entry.starts_with("session ")));
    assert!(entries.iter().any(|entry| entry.starts_with("tab ")));
    assert!(entries.iter().any(|entry| entry.starts_with("machine ")));

    workspace.apply("close_tab", None);
    assert!(workspace.confirming.is_some(), "close asks first");
    assert_eq!(workspace.machine().sessions[0].tabs.len(), 2);
    workspace.apply("close_tab", None);
    assert_eq!(
        workspace.machine().sessions[0].tabs.len(),
        1,
        "a confirmed close removes one tab"
    );
    workspace.apply("close_tab", None);
    workspace.apply("close_tab", None);
    assert!(
        workspace.machine().sessions.is_empty(),
        "the last tab closes the session"
    );
}

#[test]
fn server_path_and_state_dir_stay_out_of_the_tono_directories() {
    let path = drive::server_path(Some("unix:///tmp/example/rex.sock")).unwrap();
    assert_eq!(path, PathBuf::from("/tmp/example/rex.sock"));
    assert!(drive::server_path(Some("rex.sock")).is_err());
    assert_eq!(drive::state_dir().file_name().unwrap(), "tono-omarchy");
    assert_eq!(drive::config_dir().file_name().unwrap(), "tono-omarchy");
}

#[test]
fn rex_apc_after_the_snapshot_is_not_painted() {
    let nonce = 6_878_677_615_623_248_233u64;
    let json = r#"{"type":"resize","columns":80,"rows":24}"#;
    let mut tail = Vec::new();
    tail.extend_from_slice(b"\x1b_rex1;");
    tail.extend_from_slice(nonce.to_string().as_bytes());
    tail.push(b';');
    tail.extend_from_slice(json.as_bytes());
    tail.extend_from_slice(b"\x1b\\VISIBLE");
    let bytes = snapshot_with_cells(16, 3, "PRIOR_CELL", 1, &tail);
    assert!(
        bytes.windows(4).any(|window| window == b"rex1"),
        "the fixture must carry the rex1 record the server writes after the snapshot"
    );
    let mut scanner = stream::StreamScanner::new(nonce);
    let visible = stream::prepare_restore(&mut scanner, &bytes).unwrap();
    let mut terminal = Terminal::blank(80, 24);
    terminal.feed(b"stale-grid");
    terminal.restore_stream(&visible).unwrap();
    let text = terminal.text();
    assert!(text.contains("PRIOR_CELL"), "{text:?}");
    assert!(text.contains("VISIBLE"), "{text:?}");
    assert!(!text.contains("rex1"), "{text:?}");
    assert!(!text.contains("resize"), "{text:?}");
    assert!(!text.contains("stale-grid"), "{text:?}");
}

#[test]
fn pointer_button_and_wheel_are_reported_only_when_tracking_is_on() {
    let mut terminal = Terminal::blank(80, 24);
    assert!(
        ui::pointer_report(&terminal.mouse, PointerKind::Down(MouseButton::Left), 2, 3).is_none()
    );
    assert!(ui::pointer_report(&terminal.mouse, PointerKind::WheelUp, 2, 3).is_none());
    terminal.feed(b"\x1b[?1000h\x1b[?1006h");
    let click = ui::pointer_report(&terminal.mouse, PointerKind::Down(MouseButton::Left), 2, 3)
        .expect("a click is reported once tracking is on");
    assert_eq!(click, b"\x1b[<0;2;3M");
    let wheel = ui::pointer_report(&terminal.mouse, PointerKind::WheelUp, 4, 5)
        .expect("a wheel event is reported once tracking is on");
    assert_eq!(wheel, b"\x1b[<64;4;5M");
    assert!(
        ui::pointer_report(&terminal.mouse, PointerKind::Move, 4, 5).is_none(),
        "motion stays quiet until the program asks for it"
    );
    assert_eq!(ui::cell_of(292.0, 8.0, 292.0, 8.0), (1, 1));
    assert_eq!(ui::cell_of(292.0 + 9.0, 8.0 + 20.0, 292.0, 8.0), (2, 2));
}

#[test]
fn inline_image_pixels_are_blitted_and_transparent_pixels_are_skipped() {
    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[1, 2, 3, 255]).unwrap();
    }
    let payload = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
    let mut terminal = Terminal::blank(8, 2);
    let sequence = format!("\u{1b}_Ga=T,f=100,t=d;{payload}\u{1b}\\");
    terminal.feed(sequence.as_bytes());
    let image = terminal
        .images()
        .first()
        .expect("the inline image is kept for drawing");
    let mut buffer = [0u32; 4];
    ui::blit_rgba(
        &mut buffer,
        2,
        2,
        0,
        0,
        &image.rgba,
        image.width,
        image.height,
    );
    assert_eq!(buffer[0], (1 << 16) | (2 << 8) | 3);
    ui::blit_rgba(&mut buffer, 2, 2, 1, 0, &[9, 9, 9, 0], 1, 1);
    assert_eq!(buffer[1], 0, "a transparent pixel is not painted");
}

#[test]
fn palette_lists_entries_and_enter_escape_and_backspace_activate_it() {
    let keymap = Keymap::defaults();
    let mut workspace = Workspace::new("This machine");
    workspace.new_session();
    workspace.apply("palette", None);
    let mut model = tono_omarchy::model::UiModel::new();
    model.workspace = workspace.clone();
    model.keymap = keymap.clone();
    let listed = ui::palette_lines(&model);
    assert!(listed.iter().any(|entry| entry.starts_with("command ")));
    assert!(listed.iter().any(|entry| entry.starts_with("session ")));
    assert!(listed.iter().any(|entry| entry.starts_with("tab ")));
    assert!(listed.iter().any(|entry| entry.starts_with("machine ")));

    for ch in "new_tab".chars() {
        let name = ch.to_string();
        let effect =
            workspace.palette_input(&Press::new(&name, &name, false, false, false), &keymap);
        assert!(matches!(effect, PaletteEffect::Consumed));
    }
    let filtered = workspace.palette_entries(&keymap);
    assert!(
        filtered
            .iter()
            .all(|entry| entry.to_lowercase().contains("new_tab")),
        "{filtered:?}"
    );
    assert!(filtered.iter().any(|entry| entry == "command new_tab"));
    match workspace.palette_input(&Press::new("enter", "", false, false, false), &keymap) {
        PaletteEffect::Run(action, _) => assert_eq!(action, "new_tab"),
        other => panic!("enter did not run the highlighted command: {other:?}"),
    }
    assert!(workspace.palette.is_none(), "enter closes the palette");

    workspace.apply("palette", None);
    workspace.palette_input(&Press::new("z", "z", false, false, false), &keymap);
    assert_eq!(workspace.palette_query, "z");
    workspace.palette_input(&Press::new("backspace", "", false, false, false), &keymap);
    assert!(workspace.palette_query.is_empty());
    workspace.palette_input(&Press::new("escape", "", false, false, false), &keymap);
    assert!(workspace.palette.is_none(), "escape closes the palette");

    workspace.apply("palette", None);
    for ch in "tab-1".chars() {
        let name = ch.to_string();
        workspace.palette_input(&Press::new(&name, &name, false, false, false), &keymap);
    }
    match workspace.palette_input(&Press::new("enter", "", false, false, false), &keymap) {
        PaletteEffect::Show {
            session_id,
            window_id,
            block_id,
        } => {
            assert_eq!(session_id, "session-local-1");
            assert_eq!(window_id, "tab-1-1");
            assert_eq!(block_id, "pane-1");
        }
        other => panic!("enter did not open the filtered tab: {other:?}"),
    }
}

#[test]
fn a_new_window_attaches_its_own_snapshot_and_focus_returns() {
    let dir = temp_dir("switch");
    let path = dir.join("rex.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let hellos = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<u8>>::new()));
    let accept_hellos = std::sync::Arc::clone(&hellos);
    std::thread::spawn(move || {
        for _ in 0..16 {
            let Ok((stream, _)) = listener.accept() else {
                break;
            };
            let hellos = std::sync::Arc::clone(&accept_hellos);
            std::thread::spawn(move || serve_switch(stream, &hellos));
        }
    });

    let (key_tx, key_rx) = std::sync::mpsc::channel();
    let model = std::sync::Arc::new(std::sync::Mutex::new(tono_omarchy::model::UiModel::new()));
    let drive_model = std::sync::Arc::clone(&model);
    let server = path.clone();
    let state_dir = dir.join("state");
    let worker = std::thread::spawn(move || {
        drive::drive(
            drive::DriveConfig {
                server,
                type_text: None,
                state_dir,
            },
            drive_model,
            key_rx,
        );
    });

    assert!(
        wait_for_text(&model, "FIRST_CELL", Duration::from_secs(12)),
        "the first block's snapshot should be showing, got {:?}",
        model.lock().unwrap().terminal.text()
    );
    key_tx
        .send(ClientEvent::Key(Press::new("t", "", true, false, true)))
        .unwrap();
    assert!(
        wait_for_text(&model, "SECOND_CELL", Duration::from_secs(12)),
        "a new window must show that block's snapshot, got {:?}",
        model.lock().unwrap().terminal.text()
    );
    assert!(
        !model.lock().unwrap().terminal.text().contains("FIRST_CELL"),
        "the new block replaces the previous grid"
    );
    key_tx
        .send(ClientEvent::Key(Press::new("tab", "", true, false, true)))
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(12);
    while std::time::Instant::now() < deadline {
        let text = model.lock().unwrap().terminal.text();
        if text.contains("FIRST_CELL") && !text.contains("SECOND_CELL") {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let text = model.lock().unwrap().terminal.text();
    assert!(
        text.contains("FIRST_CELL") && !text.contains("SECOND_CELL"),
        "focusing the first tab reloads that block, got {text:?}"
    );
    drop(key_tx);
    let _ = worker.join();
    let recorded = hellos.lock().unwrap().clone();
    assert!(
        recorded.len() >= 3,
        "each block open sends its own HELLO, saw {}",
        recorded.len()
    );
    let first = stream::hello_frame(&[1u8; 16]);
    let second = stream::hello_frame(&[2u8; 16]);
    assert!(recorded.iter().any(|hello| hello == &first));
    assert!(recorded.iter().any(|hello| hello == &second));
    for hello in &recorded {
        assert_eq!(hello[0], stream::HELLO);
        assert_ne!(hello[0], stream::RESUME);
        assert_eq!(hello.len(), 17);
    }
}

#[test]
fn a_new_session_attaches_before_data_connect_and_shows_its_cells() {
    let dir = temp_dir("new-session");
    let path = dir.join("rex.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let hellos = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<u8>>::new()));
    let rejected = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let accept_hellos = std::sync::Arc::clone(&hellos);
    let accept_rejected = std::sync::Arc::clone(&rejected);
    std::thread::spawn(move || {
        for _ in 0..16 {
            let Ok((stream, _)) = listener.accept() else {
                break;
            };
            let hellos = std::sync::Arc::clone(&accept_hellos);
            let rejected = std::sync::Arc::clone(&accept_rejected);
            std::thread::spawn(move || serve_new_session(stream, &hellos, &rejected));
        }
    });

    let (key_tx, key_rx) = std::sync::mpsc::channel();
    let model = std::sync::Arc::new(std::sync::Mutex::new(tono_omarchy::model::UiModel::new()));
    let drive_model = std::sync::Arc::clone(&model);
    let server = path.clone();
    let state_dir = dir.join("state");
    let worker = std::thread::spawn(move || {
        drive::drive(
            drive::DriveConfig {
                server,
                type_text: None,
                state_dir,
            },
            drive_model,
            key_rx,
        );
    });

    assert!(
        wait_for_text(&model, "OLD_CELL", Duration::from_secs(12)),
        "the first session's snapshot should be showing, got {:?}",
        model.lock().unwrap().terminal.text()
    );
    key_tx
        .send(ClientEvent::Key(Press::new("n", "", true, false, true)))
        .unwrap();
    assert!(
        wait_for_text(&model, "NEW_CELL", Duration::from_secs(12)),
        "the new session's snapshot should load after session.attach, got {:?}",
        model.lock().unwrap().terminal.text()
    );
    let text = model.lock().unwrap().terminal.text();
    assert!(
        !text.contains("OLD_CELL"),
        "the new session replaces the previous grid, got {text:?}"
    );
    assert_eq!(
        rejected.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "data.connect ran before session.attach"
    );
    drop(key_tx);
    let _ = worker.join();
    let recorded = hellos.lock().unwrap().clone();
    let old = stream::hello_frame(&[1u8; 16]);
    let fresh = stream::hello_frame(&[3u8; 16]);
    assert!(recorded.iter().any(|hello| hello == &old));
    assert!(recorded.iter().any(|hello| hello == &fresh));
    for hello in &recorded {
        assert_eq!(hello[0], stream::HELLO);
        assert_ne!(hello[0], stream::RESUME);
        assert_eq!(hello.len(), 17);
    }
}

#[test]
fn prepare_feed_requests_one_notification_and_one_sound_only_when_unfocused() {
    let mut model = tono_omarchy::model::UiModel::new();
    model.workspace.new_session();
    let block = model.workspace.focused_block_id().unwrap();
    model.window_focused = false;
    drive::prepare_feed(&mut model, &block);
    let waiting = model.terminal.feed(b"\x1b]7501;state=blocked\x07");
    assert!(waiting.attention.requests_one_of_each());
    assert!(waiting.attention.notification.is_some());
    assert!(waiting.attention.sound.is_some());

    model.window_focused = true;
    drive::prepare_feed(&mut model, &block);
    let failed = model.terminal.feed(b"\x1b]7501;state=error\x07");
    assert!(!failed.attention.requests_one_of_each());
    assert!(failed.attention.notification.is_none());
    assert!(failed.attention.sound.is_none());

    drive::prepare_feed(&mut model, "other-block");
    let finished = model.terminal.feed(b"\x1b]7501;state=done\x07");
    assert!(finished.attention.requests_one_of_each());
}

#[test]
fn ansi_colors_follow_the_palette_at_draw_time() {
    let mut terminal = Terminal::blank(8, 2);
    terminal.feed(b"\x1b[31mR\x1b[44mB");
    let mut palette = theme::fallback_palette();
    palette.ansi[1] = "#ff0000".into();
    palette.ansi[4] = "#0000ff".into();
    let rows = ui::paint_cells(&terminal, &palette);
    assert_eq!(rows[0][0].ch, 'R');
    assert_eq!(rows[0][0].fg, 0x00ff_0000);
    assert_eq!(rows[0][1].ch, 'B');
    assert_eq!(rows[0][1].bg, 0x0000_00ff);
    palette.ansi[1] = "#00ff00".into();
    let restyled = ui::paint_cells(&terminal, &palette);
    assert_eq!(restyled[0][0].ch, 'R');
    assert_eq!(
        restyled[0][0].fg, 0x0000_ff00,
        "a theme change restyles an existing cell without another feed"
    );
}

#[test]
fn rex_apc_with_the_wrong_nonce_stays_program_output() {
    let mut scanner = stream::StreamScanner::new(9);
    let bytes = b"\x1b_rex1;4;{\"type\":\"resize\"}\x1b\\hi";
    let pieces = scanner.feed(bytes);
    assert!(pieces.iter().any(|piece| matches!(piece, Piece::Output(bytes) if bytes.windows(2).any(|window| window == b"hi"))));
    let mut matched = stream::StreamScanner::new(4);
    let pieces = matched.feed(b"\x1b_rex1;4;{\"type\":\"resize\",\"cols\":80}\x1b\\");
    assert!(pieces
        .iter()
        .any(|piece| matches!(piece, Piece::Message(_))));
}

fn chords_from_shortcut_table(markdown: &str) -> BTreeSet<String> {
    let start = markdown
        .find("## Shortcuts and the command palette")
        .expect("shortcut section");
    let mut end = markdown[start + 1..]
        .find("\n## ")
        .map(|index| start + 1 + index)
        .unwrap_or(markdown.len());
    if let Some(relative) = markdown[start..end].find("\nTabs are numbered") {
        end = start + relative;
    }
    let mut chords = BTreeSet::new();
    for line in markdown[start..end].lines() {
        if !line.starts_with('|') {
            continue;
        }
        let cells: Vec<&str> = line
            .split('|')
            .map(str::trim)
            .filter(|cell| !cell.is_empty())
            .collect();
        if cells.is_empty() {
            continue;
        }
        let keys = cells[0];
        if keys == "Keys" || keys.starts_with('-') || !keys.contains('+') {
            continue;
        }
        for chord in expand_keys_cell(keys) {
            chords.insert(tono_omarchy::normalize_chord(&chord));
        }
    }
    chords
}

fn expand_keys_cell(cell: &str) -> Vec<String> {
    let mut chords = Vec::new();
    let normalized = cell.replace(" or ", ", ");
    for clause in normalized.split(',') {
        let clause = clause.trim();
        if clause.is_empty() {
            continue;
        }
        let lower = clause.to_lowercase();
        if lower.contains("mouse") && lower.contains("back") && lower.contains("forward") {
            chords.push("mouse:back".into());
            chords.push("mouse:forward".into());
            continue;
        }
        if lower.contains("right click") {
            chords.push("mouse:right".into());
            continue;
        }
        if lower.replace(' ', "") == "ctrl+click" {
            chords.push("mouse:ctrl+click".into());
            continue;
        }
        let pieces: Vec<&str> = clause
            .split(" / ")
            .map(str::trim)
            .filter(|piece| !piece.is_empty())
            .collect();
        let mut previous_mods: Vec<String> = Vec::new();
        for piece in pieces {
            if piece.to_lowercase().contains("arrows") {
                let prefix = piece
                    .trim_end_matches(|ch: char| ch.is_ascii_alphabetic())
                    .trim_end_matches('+');
                for direction in ["left", "right", "up", "down"] {
                    chords.push(format!("{prefix}+{direction}"));
                }
                continue;
            }
            if let Some(range) = expand_ellipsis(piece) {
                chords.extend(range);
                continue;
            }
            if piece.contains('+') {
                previous_mods = piece
                    .split('+')
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .split_last()
                    .map(|(_key, mods)| mods.iter().map(|item| (*item).to_string()).collect())
                    .unwrap_or_default();
                chords.push(piece.to_string());
            } else if !previous_mods.is_empty() {
                chords.push(format!("{}+{piece}", previous_mods.join("+")));
            } else {
                chords.push(piece.to_string());
            }
        }
    }
    chords
}

fn expand_ellipsis(piece: &str) -> Option<Vec<String>> {
    let (left, right) = piece.split_once('…').or_else(|| piece.split_once("..."))?;
    let (prefix, start) = left.trim().rsplit_once('+')?;
    let (_, end) = right.trim().rsplit_once('+')?;
    let start: i32 = start.parse().ok()?;
    let end: i32 = end.parse().ok()?;
    Some(
        (start..=end)
            .map(|number| format!("{prefix}+{number}"))
            .collect(),
    )
}

fn wait_for_text(
    model: &std::sync::Mutex<tono_omarchy::model::UiModel>,
    needle: &str,
    budget: Duration,
) -> bool {
    let deadline = std::time::Instant::now() + budget;
    while std::time::Instant::now() < deadline {
        if model.lock().unwrap().terminal.text().contains(needle) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    false
}

fn serve_switch(mut stream: UnixStream, hellos: &std::sync::Mutex<Vec<Vec<u8>>>) {
    let header = read_http_text(&mut stream);
    let data = header.contains("GET /api/data");
    let protocol = if data {
        "rex.data.terminal.v1"
    } else {
        "rex.control.v1"
    };
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Protocol: {protocol}\r\n\r\n"
    );
    if stream.write_all(response.as_bytes()).is_err() {
        return;
    }
    if data {
        let Some((opcode, hello)) = read_client_frame(&mut stream) else {
            return;
        };
        if opcode != 0x2 || hello.first() != Some(&stream::HELLO) {
            return;
        }
        hellos.lock().unwrap().push(hello.clone());
        let mut welcome = vec![0u8; 32];
        welcome[0] = stream::WELCOME;
        welcome[24] = 9;
        write_server_binary(&mut stream, &welcome);
        let line = if hello.get(1) == Some(&2) {
            "SECOND_CELL"
        } else {
            "FIRST_CELL"
        };
        write_server_binary(&mut stream, &snapshot_with_cells(16, 3, line, 1, b""));
        while read_client_frame(&mut stream).is_some() {}
        return;
    }
    loop {
        let Some((opcode, payload)) = read_client_frame(&mut stream) else {
            break;
        };
        if opcode == 0x8 {
            break;
        }
        if opcode == 0x9 {
            write_server_frame(&mut stream, 0xA, &payload);
            continue;
        }
        if opcode != 0x1 {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&payload) else {
            continue;
        };
        let kind = value
            .get("type")
            .and_then(|item| item.as_str())
            .unwrap_or("");
        if kind == "hello" {
            write_server_text(
                &mut stream,
                r#"{"type":"welcome","protocol":"rex.control.v1","client":{"id":"client-1","reconnect_token":"token-1"},"api_revision":37}"#,
            );
            continue;
        }
        if kind != "request" {
            continue;
        }
        let id = value
            .get("id")
            .and_then(|item| item.as_str())
            .unwrap_or("0");
        let method = value
            .get("method")
            .and_then(|item| item.as_str())
            .unwrap_or("");
        let body = match method {
            "session.bootstrap" => {
                r#"{"attach_all":{"sessions":[{"session_id":"s1","label":"bold-fjord"}]}}"#
                    .to_string()
            }
            "session.attach" => {
                r#"{"view":{"session_id":"s1","label":"bold-fjord","active_window_id":"w1","windows":[{"window_id":"w1","label":"tab","focused_block_id":"b1","layers":[{"layout":{"block_id":"b1"},"blocks":[{"block_id":"b1","creator_name":"com.superlogical.terminal"}]}]}]}}"#.to_string()
            }
            "session.new_window" => r#"{"window_id":"w2","block_ids":["b2"]}"#.to_string(),
            "data.connect" => {
                let block = value
                    .pointer("/payload/block_id")
                    .and_then(|item| item.as_str())
                    .unwrap_or("");
                let ticket = if block == "b2" {
                    [2u8; 16]
                } else {
                    [1u8; 16]
                };
                let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ticket);
                format!(r#"{{"ticket":"{encoded}"}}"#)
            }
            _ => "{}".to_string(),
        };
        write_server_text(
            &mut stream,
            &format!(r#"{{"type":"response","id":"{id}","payload":{body}}}"#),
        );
    }
}

/// `data.connect` succeeds only after `session.attach` for that session. Bootstrap does not count.
fn serve_new_session(
    mut stream: UnixStream,
    hellos: &std::sync::Mutex<Vec<Vec<u8>>>,
    rejected: &std::sync::atomic::AtomicUsize,
) {
    let header = read_http_text(&mut stream);
    let data = header.contains("GET /api/data");
    let protocol = if data {
        "rex.data.terminal.v1"
    } else {
        "rex.control.v1"
    };
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Protocol: {protocol}\r\n\r\n"
    );
    if stream.write_all(response.as_bytes()).is_err() {
        return;
    }
    if data {
        let Some((opcode, hello)) = read_client_frame(&mut stream) else {
            return;
        };
        if opcode != 0x2 || hello.first() != Some(&stream::HELLO) {
            return;
        }
        hellos.lock().unwrap().push(hello.clone());
        let mut welcome = vec![0u8; 32];
        welcome[0] = stream::WELCOME;
        welcome[24] = 9;
        write_server_binary(&mut stream, &welcome);
        let line = if hello.get(1) == Some(&3) {
            "NEW_CELL"
        } else {
            "OLD_CELL"
        };
        write_server_binary(&mut stream, &snapshot_with_cells(16, 3, line, 1, b""));
        while read_client_frame(&mut stream).is_some() {}
        return;
    }
    let mut attached = BTreeSet::new();
    loop {
        let Some((opcode, payload)) = read_client_frame(&mut stream) else {
            break;
        };
        if opcode == 0x8 {
            break;
        }
        if opcode == 0x9 {
            write_server_frame(&mut stream, 0xA, &payload);
            continue;
        }
        if opcode != 0x1 {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&payload) else {
            continue;
        };
        let kind = value
            .get("type")
            .and_then(|item| item.as_str())
            .unwrap_or("");
        if kind == "hello" {
            write_server_text(
                &mut stream,
                r#"{"type":"welcome","protocol":"rex.control.v1","client":{"id":"client-1","reconnect_token":"token-1"},"api_revision":37}"#,
            );
            continue;
        }
        if kind != "request" {
            continue;
        }
        let id = value
            .get("id")
            .and_then(|item| item.as_str())
            .unwrap_or("0");
        let method = value
            .get("method")
            .and_then(|item| item.as_str())
            .unwrap_or("");
        let session_id = value
            .pointer("/payload/session_id")
            .and_then(|item| item.as_str())
            .unwrap_or("");
        if method == "session.attach" && !session_id.is_empty() {
            attached.insert(session_id.to_string());
        }
        if method == "data.connect" && !attached.contains(session_id) {
            rejected.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            write_server_text(
                &mut stream,
                &format!(
                    r#"{{"type":"response","id":"{id}","error":{{"code":"conflict","message":"not attached"}}}}"#
                ),
            );
            continue;
        }
        let body = match method {
            "session.bootstrap" => {
                r#"{"attach_all":{"sessions":[{"session_id":"s1","label":"bold-fjord"}]}}"#
                    .to_string()
            }
            "session.attach" => {
                let shown = if session_id == "s2" {
                    ("s2", "w2", "b2")
                } else {
                    ("s1", "w1", "b1")
                };
                format!(
                    r#"{{"client_id":"client-1","view":{{"session_id":"{}","label":"{}","active_window_id":"{}","windows":[{{"window_id":"{}","label":"tab","focused_block_id":"{}","layers":[{{"layout":{{"block_id":"{}"}},"blocks":[{{"block_id":"{}","creator_name":"com.superlogical.terminal"}}]}}]}}]}}}}"#,
                    shown.0, shown.0, shown.1, shown.1, shown.2, shown.2, shown.2
                )
            }
            "session.create" => {
                r#"{"session_id":"s2","initial_windows":[{"window_id":"w2","block_ids":["b2"]}]}"#
                    .to_string()
            }
            "data.connect" => {
                let block = value
                    .pointer("/payload/block_id")
                    .and_then(|item| item.as_str())
                    .unwrap_or("");
                let ticket = if block == "b2" { [3u8; 16] } else { [1u8; 16] };
                let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ticket);
                format!(r#"{{"ticket":"{encoded}"}}"#)
            }
            _ => "{}".to_string(),
        };
        write_server_text(
            &mut stream,
            &format!(r#"{{"type":"response","id":"{id}","payload":{body}}}"#),
        );
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "tono-omarchy-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn read_http(stream: &mut UnixStream) {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while !buf.windows(4).any(|window| window == b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        buf.push(byte[0]);
        assert!(buf.len() < 8192);
    }
}

fn read_client_frame(stream: &mut UnixStream) -> Option<(u8, Vec<u8>)> {
    let mut header = [0u8; 2];
    stream.read_exact(&mut header).ok()?;
    let opcode = header[0] & 0x0f;
    let masked = header[1] & 0x80 != 0;
    let mut len = (header[1] & 0x7f) as usize;
    if len == 126 {
        let mut ext = [0u8; 2];
        stream.read_exact(&mut ext).ok()?;
        len = u16::from_be_bytes(ext) as usize;
    } else if len == 127 {
        let mut ext = [0u8; 8];
        stream.read_exact(&mut ext).ok()?;
        len = u64::from_be_bytes(ext) as usize;
    }
    let mut mask = [0u8; 4];
    if masked {
        stream.read_exact(&mut mask).ok()?;
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload).ok()?;
    }
    if masked {
        for (index, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[index % 4];
        }
    }
    Some((opcode, payload))
}

fn write_server_text(stream: &mut UnixStream, text: &str) {
    write_server_frame(stream, 0x1, text.as_bytes());
}

fn write_server_binary(stream: &mut UnixStream, payload: &[u8]) {
    write_server_frame(stream, 0x2, payload);
}

fn write_server_frame(stream: &mut UnixStream, opcode: u8, payload: &[u8]) {
    let mut frame = vec![0x80 | opcode];
    if payload.len() < 126 {
        frame.push(payload.len() as u8);
    } else if payload.len() < 65536 {
        frame.push(126);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    stream.write_all(&frame).unwrap();
}
