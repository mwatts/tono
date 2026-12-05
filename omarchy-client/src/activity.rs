//! OSC 7501 program status, and when an unfocused tab asks for a notification and a sound.

/// What a program reports with OSC 7501, in the words the tab shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Idle,
    Working,
    /// `blocked`: the program is waiting for the user.
    Waiting,
    /// `error`.
    Failed,
    /// `done`.
    Finished,
}

impl Activity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Failed => "failed",
            Self::Finished => "finished",
        }
    }

    /// How much the tab should say. Waiting outranks a failure, which outranks work.
    pub fn rank(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Finished => 1,
            Self::Working => 2,
            Self::Failed => 3,
            Self::Waiting => 4,
        }
    }
}

/// Map one OSC 7501 `state` value. Unknown states are ignored.
pub fn map_state(state: &str) -> Option<Activity> {
    match state {
        "idle" => Some(Activity::Idle),
        "working" => Some(Activity::Working),
        "blocked" => Some(Activity::Waiting),
        "error" => Some(Activity::Failed),
        "done" => Some(Activity::Finished),
        "clear" => Some(Activity::Idle),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusRecord {
    pub id: String,
    pub activity: Activity,
    pub message: String,
}

/// Parse an OSC 7501 body (`state=working:app=brew:msg=...`). A query (`?`) is not a report.
pub fn parse_report(body: &str) -> Option<StatusRecord> {
    let body = body.trim();
    if body.is_empty() || body.starts_with('?') {
        return None;
    }
    if body.len() > 4096 {
        return None;
    }
    let mut state = None;
    let mut id = String::new();
    let mut message = String::new();
    for pair in body.split(':') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key.len() > 16 {
            return None;
        }
        match key {
            "state" => state = Some(value.to_string()),
            "id" => id = value.to_string(),
            "msg" => {
                if value.len() > 2732 {
                    return None;
                }
                message = decode_b64(value).unwrap_or_default();
                if message.chars().any(|ch| ch.is_control()) {
                    return None;
                }
            }
            _ => {}
        }
    }
    let activity = map_state(state.as_deref()?)?;
    Some(StatusRecord {
        id,
        activity,
        message,
    })
}

fn decode_b64(value: &str) -> Option<String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value)
        .ok()?;
    String::from_utf8(bytes).ok()
}

/// One desktop notification and one sound, or neither.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attention {
    pub notification: Option<Alert>,
    pub sound: Option<Sound>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sound {
    pub name: &'static str,
}

impl Attention {
    pub fn none() -> Self {
        Self {
            notification: None,
            sound: None,
        }
    }

    pub fn requests_one_of_each(&self) -> bool {
        self.notification.is_some() && self.sound.is_some()
    }
}

/// A wait, failure, or finish in a tab that is not focused asks for one notification and one
/// sound. The focused tab stays silent while the window is focused. Working and idle are quiet.
pub fn attention_for(
    activity: Activity,
    tab_focused: bool,
    window_focused: bool,
    title: &str,
    where_: &str,
) -> Attention {
    let news = matches!(
        activity,
        Activity::Waiting | Activity::Failed | Activity::Finished
    );
    if !news || (tab_focused && window_focused) {
        return Attention::none();
    }
    let word = match activity {
        Activity::Waiting => "Needs you",
        Activity::Failed => "Failed",
        Activity::Finished => "Done",
        _ => return Attention::none(),
    };
    let sound = match activity {
        Activity::Waiting => "dialog-warning",
        Activity::Failed => "dialog-error",
        Activity::Finished => "complete",
        _ => "complete",
    };
    Attention {
        notification: Some(Alert {
            title: format!("{title} · {word}"),
            body: where_.to_string(),
        }),
        sound: Some(Sound { name: sound }),
    }
}

/// The most urgent record on a tab.
pub fn strongest(records: &[StatusRecord]) -> Activity {
    records
        .iter()
        .map(|record| record.activity)
        .max_by_key(|activity| activity.rank())
        .unwrap_or(Activity::Idle)
}
