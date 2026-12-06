//! Session and window shapes, as `session.list` and `session.view` return them.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug)]
pub struct SessionView {
    pub session_id: String,
    pub label: String,
    pub revision: i64,
    pub active_window_id: Option<String>,
    pub windows: Vec<WindowView>,
}

#[derive(Clone, Debug)]
pub struct WindowView {
    pub id: String,
    pub label: String,
    pub focused_block_id: Option<String>,
    pub panes: Vec<PaneView>,
}

#[derive(Clone, Debug)]
pub struct PaneView {
    pub block_id: String,
    pub is_terminal: bool,
    pub rect: (f64, f64, f64, f64),
}

pub fn parse_sessions(list: Option<&Value>) -> Vec<SessionSummary> {
    list.and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = item.get("session_id")?.as_str()?.to_string();
                    let label = item
                        .get("label")
                        .and_then(|value| value.as_str())
                        .unwrap_or(&id)
                        .to_string();
                    Some(SessionSummary { id, label })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_view(value: &Value) -> SessionView {
    let root = value.get("view").unwrap_or(value);
    SessionView {
        session_id: text(root, "session_id"),
        label: text(root, "label"),
        revision: root
            .get("revision")
            .and_then(|value| value.as_i64())
            .unwrap_or(0),
        active_window_id: root
            .get("active_window_id")
            .and_then(|value| value.as_str())
            .map(str::to_string),
        windows: root
            .get("windows")
            .and_then(|value| value.as_array())
            .map(|windows| windows.iter().filter_map(parse_window).collect())
            .unwrap_or_default(),
    }
}

fn parse_window(value: &Value) -> Option<WindowView> {
    let id = value.get("window_id")?.as_str()?.to_string();
    let mut panes = Vec::new();
    if let Some(layers) = value.get("layers").and_then(|item| item.as_array()) {
        for layer in layers {
            if layer.get("state").and_then(|item| item.as_str()) == Some("minimized") {
                continue;
            }
            let blocks = layer
                .get("blocks")
                .and_then(|item| item.as_array())
                .cloned()
                .unwrap_or_default();
            collect(layer.get("layout"), &blocks, &mut panes);
        }
    }
    Some(WindowView {
        id,
        label: value
            .get("label")
            .and_then(|item| item.as_str())
            .unwrap_or("")
            .to_string(),
        focused_block_id: value
            .get("focused_block_id")
            .and_then(|item| item.as_str())
            .map(str::to_string),
        panes,
    })
}

fn collect(node: Option<&Value>, blocks: &[Value], into: &mut Vec<PaneView>) {
    let Some(node) = node else { return };
    if let Some(block_id) = node.get("block_id").and_then(|value| value.as_str()) {
        let block = blocks
            .iter()
            .find(|item| item.get("block_id").and_then(|value| value.as_str()) == Some(block_id));
        let rect = rect_of(node.get("rect"));
        into.push(PaneView {
            block_id: block_id.to_string(),
            is_terminal: block
                .and_then(|item| item.get("creator_name"))
                .and_then(|value| value.as_str())
                == Some("com.superlogical.terminal"),
            rect,
        });
        return;
    }
    if let Some(split) = node.get("split") {
        collect(split.get("before"), blocks, into);
        collect(split.get("after"), blocks, into);
    }
}

fn rect_of(value: Option<&Value>) -> (f64, f64, f64, f64) {
    let Some(values) = value.and_then(|item| item.as_array()) else {
        return (0.0, 0.0, 1.0, 1.0);
    };
    if values.len() != 4 {
        return (0.0, 0.0, 1.0, 1.0);
    }
    let nums: Vec<f64> = values
        .iter()
        .map(|item| item.as_f64().unwrap_or(0.0))
        .collect();
    (nums[0], nums[1], nums[2], nums[3])
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .to_string()
}

pub const SHELL_LAYOUT: &str = "com.superlogical.terminal.shell";

pub fn shell_window() -> Value {
    serde_json::json!({ "layout": { "block": { "flavor": SHELL_LAYOUT } } })
}
