//! Default shortcuts from the table in `docs/using-tono.md`, and routing of one key.

use std::collections::BTreeMap;

/// One binding. `arg` is the tab index for Go to Tab (`-1` is the last tab).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub chord: String,
    pub action: &'static str,
    pub arg: Option<i32>,
}

#[derive(Clone, Debug)]
pub struct Keymap {
    bindings: BTreeMap<String, Binding>,
}

impl Keymap {
    pub fn defaults() -> Self {
        Self::from_bindings(default_binding_list())
    }

    /// The server's answer replaces the defaults entirely. A chord it leaves out reaches the terminal.
    pub fn from_server(bindings: Vec<Binding>) -> Self {
        Self::from_bindings(bindings)
    }

    fn from_bindings(list: Vec<Binding>) -> Self {
        let mut bindings = BTreeMap::new();
        for binding in list {
            bindings.insert(binding.chord.clone(), binding);
        }
        Self { bindings }
    }

    pub fn chords(&self) -> Vec<String> {
        self.bindings.keys().cloned().collect()
    }

    pub fn get(&self, chord: &str) -> Option<&Binding> {
        self.bindings.get(chord)
    }

    pub fn bindings(&self) -> impl Iterator<Item = &Binding> {
        self.bindings.values()
    }
}

/// A key as the keyboard reported it. `chord` is the normalized shortcut spelling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPress {
    pub chord: String,
    pub key: String,
    pub text: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl KeyPress {
    pub fn new(key: &str, text: &str, ctrl: bool, alt: bool, shift: bool) -> Self {
        let mut parts = Vec::new();
        if ctrl {
            parts.push("ctrl");
        }
        if alt {
            parts.push("alt");
        }
        if shift {
            parts.push("shift");
        }
        parts.push(key);
        Self {
            chord: normalize_chord(&parts.join("+")),
            key: key.to_string(),
            text: text.to_string(),
            ctrl,
            alt,
            shift,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// A binding owns this key, whether or not the action can do anything right now.
    Consumed { action: String, arg: Option<i32> },
    /// Bytes for the terminal.
    Terminal(Vec<u8>),
    /// The home server bound this key to a function. Send `client.key` and do not type it here.
    ServerKey,
}

/// Bound keys are consumed. Every other key is encoded for the terminal.
pub fn route(keymap: &Keymap, key: &KeyPress) -> Route {
    if let Some(binding) = keymap.get(&key.chord) {
        if binding.action == "client.key.forward" {
            return Route::ServerKey;
        }
        return Route::Consumed {
            action: binding.action.to_string(),
            arg: binding.arg,
        };
    }
    Route::Terminal(encode_key(key))
}

/// Encode one unbound key the way a terminal expects it.
pub fn encode_key(key: &KeyPress) -> Vec<u8> {
    if key.ctrl && !key.alt {
        if let Some(ch) = key.key.chars().next() {
            if key.key.chars().count() == 1 && ch.is_ascii_alphabetic() {
                return vec![ch.to_ascii_lowercase() as u8 & 0x1f];
            }
        }
    }
    if !key.text.is_empty() && !key.ctrl && !key.alt {
        return key.text.as_bytes().to_vec();
    }
    match key.key.as_str() {
        "enter" => b"\r".to_vec(),
        "tab" => b"\t".to_vec(),
        "backspace" => vec![0x7f],
        "escape" => vec![0x1b],
        "up" => b"\x1b[A".to_vec(),
        "down" => b"\x1b[B".to_vec(),
        "right" => b"\x1b[C".to_vec(),
        "left" => b"\x1b[D".to_vec(),
        "pageup" => b"\x1b[5~".to_vec(),
        "pagedown" => b"\x1b[6~".to_vec(),
        _ => key.text.as_bytes().to_vec(),
    }
}

/// Spell a chord the way the shortcut table does, in lowercase, modifiers ordered ctrl, alt, shift, super.
pub fn normalize_chord(raw: &str) -> String {
    let spelled = raw.trim().to_lowercase().replace(' ', "");
    if spelled.is_empty() {
        return String::new();
    }
    if spelled.starts_with("mouse:") {
        return spelled;
    }
    let (body, key_is_plus) = if spelled == "+" || spelled.ends_with("++") {
        (spelled.trim_end_matches('+').to_string(), true)
    } else {
        (spelled, false)
    };
    let mut parts: Vec<&str> = body.split('+').filter(|part| !part.is_empty()).collect();
    let key = if key_is_plus {
        "+"
    } else {
        parts.pop().unwrap_or("")
    };
    let key = match key {
        "page_up" | "pageup" => "pageup",
        "page_down" | "pagedown" => "pagedown",
        "equal" | "equals" | "=" => "=",
        "minus" | "-" => "-",
        "slash" | "/" => "/",
        "period" | "." => ".",
        "backquote" | "`" => "`",
        "bracketleft" | "[" => "[",
        "bracketright" | "]" => "]",
        "space" => "space",
        "enter" | "return" => "enter",
        other => other,
    };
    let mut mods = Vec::new();
    for part in parts {
        mods.push(match part {
            "control" | "ctrl" => "ctrl",
            "opt" | "option" | "alt" => "alt",
            "shift" => "shift",
            "cmd" | "super" | "meta" | "win" => "super",
            other => other,
        });
    }
    const ORDER: [&str; 4] = ["ctrl", "alt", "shift", "super"];
    mods.sort_by_key(|name| ORDER.iter().position(|item| item == name).unwrap_or(9));
    mods.dedup();
    let mut out = mods.join("+");
    if !out.is_empty() {
        out.push('+');
    }
    out.push_str(key);
    out
}

fn bind(chord: &str, action: &'static str) -> Binding {
    Binding {
        chord: normalize_chord(chord),
        action,
        arg: None,
    }
}

fn bind_arg(chord: &str, action: &'static str, arg: i32) -> Binding {
    Binding {
        chord: normalize_chord(chord),
        action,
        arg: Some(arg),
    }
}

pub fn default_binding_list() -> Vec<Binding> {
    let mut list = vec![
        bind("ctrl+shift+p", "palette"),
        bind("ctrl+k", "change_session"),
        bind("ctrl+shift+h", "switch_machine"),
        bind("ctrl+tab", "next_tab"),
        bind("ctrl+shift+tab", "previous_tab"),
        bind("ctrl+pagedown", "next_tab"),
        bind("ctrl+pageup", "previous_tab"),
        bind("ctrl+shift+pageup", "move_tab_up"),
        bind("ctrl+shift+pagedown", "move_tab_down"),
        bind("ctrl+alt+[", "history_back"),
        bind("ctrl+alt+]", "history_forward"),
        bind("mouse:back", "history_back"),
        bind("mouse:forward", "history_forward"),
        bind("ctrl+shift+t", "new_tab"),
        bind("ctrl+alt+t", "new_tab"),
        bind("ctrl+shift+n", "new_session"),
        bind("ctrl+alt+n", "new_session"),
        bind("ctrl+shift+d", "split_right"),
        bind("ctrl+alt+d", "split_down"),
        bind("alt+]", "focus_next_pane"),
        bind("alt+[", "focus_previous_pane"),
        bind("ctrl+shift+enter", "zoom"),
        bind("ctrl+shift+space", "pane_menu"),
        bind("mouse:right", "pane_menu"),
        bind("ctrl+shift+w", "close_pane"),
        bind("ctrl+alt+w", "close_tab"),
        bind("ctrl+shift+c", "copy"),
        bind("ctrl+shift+v", "paste"),
        bind("ctrl+shift+a", "select_all"),
        bind("ctrl+alt+i", "insert_path"),
        bind("mouse:ctrl+click", "open_link"),
        bind("ctrl+shift+f", "find"),
        bind("ctrl+shift+g", "find_next"),
        bind("ctrl+alt+g", "find_previous"),
        bind("shift+pageup", "scroll_page_up"),
        bind("shift+pagedown", "scroll_page_down"),
        bind("ctrl+shift+up", "prompt_previous"),
        bind("ctrl+shift+down", "prompt_next"),
        bind("ctrl+=", "font_larger"),
        bind("ctrl+-", "font_smaller"),
        bind("ctrl+0", "font_reset"),
        bind("ctrl+shift+/", "sidebar"),
        bind("ctrl+shift+.", "activity_filter"),
        bind("ctrl+`", "debug_log"),
    ];
    for index in 1..=8 {
        list.push(bind_arg(&format!("ctrl+{index}"), "goto_tab", index));
    }
    list.push(bind_arg("ctrl+9", "goto_tab", -1));
    for direction in ["left", "right", "up", "down"] {
        list.push(Binding {
            chord: normalize_chord(&format!("ctrl+alt+{direction}")),
            action: match direction {
                "left" => "focus_left",
                "right" => "focus_right",
                "up" => "focus_up",
                _ => "focus_down",
            },
            arg: None,
        });
        list.push(Binding {
            chord: normalize_chord(&format!("ctrl+alt+shift+{direction}")),
            action: match direction {
                "left" => "move_left",
                "right" => "move_right",
                "up" => "move_up",
                _ => "move_down",
            },
            arg: None,
        });
    }
    list
}

/// The `client.keymap` body: this client's actions and the default layer.
pub fn keymap_request(keymap: &Keymap) -> serde_json::Value {
    let mut actions = Vec::new();
    let mut seen = BTreeMap::<&str, ()>::new();
    let mut bindings = Vec::new();
    for binding in keymap.bindings() {
        if binding.chord.starts_with("mouse:") {
            continue;
        }
        if seen.insert(binding.action, ()).is_none() {
            actions.push(serde_json::json!({
                "name": binding.action,
                "kind": "client",
                "title": binding.action,
                "category": "App",
            }));
        }
        let mut entry = serde_json::json!({
            "keys": [binding.chord],
            "action": binding.action,
        });
        if let Some(arg) = binding.arg {
            entry["args"] = serde_json::json!({ "index": arg });
        }
        bindings.push(entry);
    }
    serde_json::json!({
        "actions": actions,
        "defaults": [{ "name": "default", "bindings": bindings }],
        "server_actions": "all",
    })
}

#[derive(Clone, Debug)]
pub struct OwnedBinding {
    pub chord: String,
    pub action: String,
    pub arg: Option<i32>,
}

pub fn parse_server_keymap_owned(payload: &serde_json::Value) -> Vec<OwnedBinding> {
    let Some(list) = payload.get("bindings").and_then(|value| value.as_array()) else {
        return Vec::new();
    };
    let mut bindings = Vec::new();
    for entry in list {
        let Some(keys) = entry.get("keys").and_then(|value| value.as_array()) else {
            continue;
        };
        if keys.len() != 1 {
            continue;
        }
        let Some(chord) = keys[0].as_str() else {
            continue;
        };
        let Some(action) = entry.get("action").and_then(|value| value.as_str()) else {
            continue;
        };
        let arg = entry
            .get("args")
            .and_then(|value| value.get("index"))
            .and_then(|value| value.as_i64())
            .map(|value| value as i32);
        bindings.push(OwnedBinding {
            chord: normalize_chord(chord),
            action: action.to_string(),
            arg,
        });
    }
    bindings
}

fn intern_action(action: &str) -> &'static str {
    for binding in default_binding_list() {
        if binding.action == action {
            return binding.action;
        }
    }
    if action == "client.key.forward" {
        return "client.key.forward";
    }
    // Unknown server actions are still consumed as a forwarded key so they do not type.
    "client.key.forward"
}

/// Apply a server keymap on top of the idea of "the server replaces defaults".
/// Chords the server still names keep their action. A chord absent from the server map is unbound.
pub fn keymap_from_server(payload: &serde_json::Value) -> Keymap {
    let owned = parse_server_keymap_owned(payload);
    let bindings = owned
        .into_iter()
        .map(|binding| Binding {
            chord: binding.chord,
            action: intern_action(&binding.action),
            arg: binding.arg,
        })
        .collect();
    Keymap::from_server(bindings)
}
