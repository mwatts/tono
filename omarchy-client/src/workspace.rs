//! Machines, sessions, tabs, and panes. The last tab of a session closes the session.

use crate::activity::Activity;
use crate::keymap::{KeyPress, Keymap};

#[derive(Clone, Debug)]
pub struct Workspace {
    pub machines: Vec<Machine>,
    pub machine: usize,
    pub sidebar: bool,
    pub palette: Option<PaletteKind>,
    pub palette_query: String,
    pub palette_index: usize,
    pub font_px: u32,
    pub debug: bool,
    pub activity_only: bool,
    pub confirming: Option<PendingClose>,
    pub status: String,
}

#[derive(Clone, Debug)]
pub struct Machine {
    pub label: String,
    pub sessions: Vec<Session>,
    pub selected: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub label: String,
    pub tabs: Vec<Tab>,
    pub selected: usize,
}

#[derive(Clone, Debug)]
pub struct Tab {
    pub id: String,
    pub label: String,
    pub panes: Vec<Pane>,
    pub focused: usize,
    pub activity: Activity,
}

#[derive(Clone, Debug)]
pub struct Pane {
    pub id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteKind {
    Commands,
    Sessions,
    Machines,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingClose {
    Tab,
    Pane,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteEffect {
    Ignored,
    Consumed,
    Run(String, Option<i32>),
    Show {
        session_id: String,
        window_id: String,
        block_id: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseDecision {
    Ask,
    CloseTab,
    DestroySession,
}

impl Workspace {
    pub fn new(machine: &str) -> Self {
        Self {
            machines: vec![Machine {
                label: machine.to_string(),
                sessions: Vec::new(),
                selected: None,
            }],
            machine: 0,
            sidebar: true,
            palette: None,
            palette_query: String::new(),
            palette_index: 0,
            font_px: 16,
            debug: false,
            activity_only: false,
            confirming: None,
            status: String::new(),
        }
    }

    pub fn machine(&self) -> &Machine {
        &self.machines[self.machine]
    }

    pub fn machine_mut(&mut self) -> &mut Machine {
        &mut self.machines[self.machine]
    }

    pub fn focused_block_id(&self) -> Option<String> {
        let session = self.selected_session()?;
        let tab = session.tabs.get(session.selected)?;
        tab.panes.get(tab.focused).map(|pane| pane.id.clone())
    }

    pub fn focused_window_id(&self) -> Option<String> {
        let session = self.selected_session()?;
        session.tabs.get(session.selected).map(|tab| tab.id.clone())
    }

    pub fn focused_session_id(&self) -> Option<String> {
        self.selected_session().map(|session| session.id.clone())
    }

    /// Keys while the palette is open. Enter runs the highlighted entry.
    pub fn palette_input(&mut self, key: &KeyPress, keymap: &Keymap) -> PaletteEffect {
        if self.palette.is_none() {
            return PaletteEffect::Ignored;
        }
        match key.key.as_str() {
            "escape" => {
                self.close_palette();
                PaletteEffect::Consumed
            }
            "backspace" => {
                self.palette_query.pop();
                self.palette_index = 0;
                PaletteEffect::Consumed
            }
            "up" => {
                self.palette_index = self.palette_index.saturating_sub(1);
                PaletteEffect::Consumed
            }
            "down" => {
                let count = self.palette_entries(keymap).len();
                if count > 0 {
                    self.palette_index = (self.palette_index + 1).min(count - 1);
                }
                PaletteEffect::Consumed
            }
            "enter" => self.activate_palette(keymap),
            _ if key.key.chars().count() == 1 && !key.ctrl && !key.alt => {
                self.palette_query.push_str(&key.text);
                self.palette_index = 0;
                PaletteEffect::Consumed
            }
            _ => PaletteEffect::Consumed,
        }
    }

    fn close_palette(&mut self) {
        self.palette = None;
        self.palette_query.clear();
        self.palette_index = 0;
    }

    fn activate_palette(&mut self, keymap: &Keymap) -> PaletteEffect {
        let entries = self.palette_entries(keymap);
        let Some(entry) = entries.get(self.palette_index).cloned() else {
            self.close_palette();
            return PaletteEffect::Consumed;
        };
        self.close_palette();
        if let Some(action) = entry.strip_prefix("command ") {
            let arg = keymap
                .bindings()
                .find(|binding| binding.action == action)
                .and_then(|binding| binding.arg);
            return PaletteEffect::Run(action.to_string(), arg);
        }
        if let Some(label) = entry.strip_prefix("session ") {
            self.select_session_label(label);
            return self.show_focused();
        }
        if let Some(label) = entry.strip_prefix("tab ") {
            self.select_tab_label(label);
            return self.show_focused();
        }
        if let Some(label) = entry.strip_prefix("machine ") {
            if let Some(index) = self
                .machines
                .iter()
                .position(|machine| machine.label == label)
            {
                self.machine = index;
            }
            return self.show_focused();
        }
        PaletteEffect::Consumed
    }

    fn show_focused(&self) -> PaletteEffect {
        match (
            self.focused_session_id(),
            self.focused_window_id(),
            self.focused_block_id(),
        ) {
            (Some(session_id), Some(window_id), Some(block_id)) => PaletteEffect::Show {
                session_id,
                window_id,
                block_id,
            },
            _ => PaletteEffect::Consumed,
        }
    }

    fn select_session_label(&mut self, label: &str) {
        let Some(index) = self
            .machine()
            .sessions
            .iter()
            .position(|session| session.label == label)
        else {
            return;
        };
        self.machine_mut().selected = Some(index);
    }

    fn select_tab_label(&mut self, label: &str) {
        let Some(session_index) = self.machine().selected else {
            return;
        };
        let Some(tab) = self.machine().sessions[session_index]
            .tabs
            .iter()
            .position(|tab| tab.label == label)
        else {
            return;
        };
        self.machine_mut().sessions[session_index].selected = tab;
    }

    pub fn selected_session(&self) -> Option<&Session> {
        let machine = self.machine();
        machine
            .selected
            .and_then(|index| machine.sessions.get(index))
    }

    pub fn apply(&mut self, action: &str, arg: Option<i32>) {
        match action {
            "palette" => {
                self.palette = if self.palette == Some(PaletteKind::Commands) {
                    None
                } else {
                    Some(PaletteKind::Commands)
                }
            }
            "change_session" => self.palette = Some(PaletteKind::Sessions),
            "switch_machine" => self.palette = Some(PaletteKind::Machines),
            "sidebar" => self.sidebar = !self.sidebar,
            "activity_filter" => self.activity_only = !self.activity_only,
            "debug_log" => self.debug = !self.debug,
            "font_larger" => self.font_px = (self.font_px + 1).min(32),
            "font_smaller" => self.font_px = self.font_px.saturating_sub(1).max(8),
            "font_reset" => self.font_px = 16,
            "new_session" => self.new_session(),
            "new_tab" => self.new_tab(),
            "close_tab" => self.confirm_or(PendingClose::Tab),
            "close_pane" => self.confirm_or(PendingClose::Pane),
            "split_right" | "split_down" => self.split(),
            "next_tab" => self.step_tab(1),
            "previous_tab" => self.step_tab(-1),
            "goto_tab" => self.goto_tab(arg.unwrap_or(1)),
            "focus_next_pane" => self.step_pane(1),
            "focus_previous_pane" => self.step_pane(-1),
            "focus_left" | "focus_right" | "focus_up" | "focus_down" => {
                self.step_pane(if action.ends_with("left") || action.ends_with("up") {
                    -1
                } else {
                    1
                })
            }
            "move_left" | "move_right" | "move_up" | "move_down" => {
                self.swap_focused(if action.ends_with("left") || action.ends_with("up") {
                    -1
                } else {
                    1
                })
            }
            "zoom" => self.status = "zoomed".into(),
            "pane_menu" => self.status = "pane menu".into(),
            "move_tab_up" | "move_tab_down" => self.status = action.into(),
            _ => self.status = action.into(),
        }
    }

    fn confirm_or(&mut self, pending: PendingClose) {
        if self.confirming.as_ref() == Some(&pending) {
            self.confirm();
        } else {
            self.confirming = Some(pending);
            self.status = "press the shortcut again to confirm".into();
        }
    }

    pub fn confirm(&mut self) {
        let Some(pending) = self.confirming.take() else {
            return;
        };
        match pending {
            PendingClose::Tab => {
                let tabs = self
                    .selected_session()
                    .map(|session| session.tabs.len())
                    .unwrap_or(0);
                match close_decision(tabs, true) {
                    CloseDecision::DestroySession => self.destroy_selected_session(),
                    CloseDecision::CloseTab => self.close_selected_tab(),
                    CloseDecision::Ask => {}
                }
            }
            PendingClose::Pane => self.close_focused_pane(),
        }
    }

    pub fn new_session(&mut self) {
        let machine = self.machine_mut();
        let index = machine.sessions.len() + 1;
        machine.sessions.push(Session {
            id: format!("session-local-{index}"),
            label: format!("session {index}"),
            tabs: vec![Tab::shell(format!("tab-{index}-1"))],
            selected: 0,
        });
        machine.selected = Some(machine.sessions.len() - 1);
    }

    pub fn new_tab(&mut self) {
        let Some(index) = self.machine().selected else {
            self.new_session();
            return;
        };
        let session = &mut self.machine_mut().sessions[index];
        let id = format!("tab-{}-{}", session.id, session.tabs.len() + 1);
        session.tabs.push(Tab::shell(id));
        session.selected = session.tabs.len() - 1;
    }

    fn destroy_selected_session(&mut self) {
        let Some(index) = self.machine().selected else {
            return;
        };
        self.machine_mut().sessions.remove(index);
        let len = self.machine().sessions.len();
        self.machine_mut().selected = if len == 0 {
            None
        } else {
            Some(index.min(len - 1))
        };
    }

    fn close_selected_tab(&mut self) {
        let Some(session_index) = self.machine().selected else {
            return;
        };
        let session = &mut self.machine_mut().sessions[session_index];
        if session.tabs.len() <= 1 {
            return;
        }
        let tab = session.selected;
        session.tabs.remove(tab);
        session.selected = tab.min(session.tabs.len() - 1);
    }

    fn close_focused_pane(&mut self) {
        let Some(session_index) = self.machine().selected else {
            return;
        };
        let Some(tab_index) = self
            .machine()
            .sessions
            .get(session_index)
            .map(|session| session.selected)
        else {
            return;
        };
        let Some(tab) = self.machine().sessions[session_index].tabs.get(tab_index) else {
            return;
        };
        let pane_count = tab.panes.len();
        let tab_count = self.machine().sessions[session_index].tabs.len();
        if pane_count <= 1 {
            if close_decision(tab_count, true) == CloseDecision::DestroySession {
                self.destroy_selected_session();
            }
            return;
        }
        let tab = &mut self.machine_mut().sessions[session_index].tabs[tab_index];
        let focused = tab.focused.min(tab.panes.len() - 1);
        tab.panes.remove(focused);
        tab.focused = focused.min(tab.panes.len() - 1);
    }

    fn split(&mut self) {
        let Some(session_index) = self.machine().selected else {
            return;
        };
        let session = &mut self.machine_mut().sessions[session_index];
        let Some(tab) = session.tabs.get_mut(session.selected) else {
            return;
        };
        let id = format!("{}-pane-{}", tab.id, tab.panes.len() + 1);
        tab.panes.push(Pane { id });
        tab.focused = tab.panes.len() - 1;
    }

    fn step_tab(&mut self, delta: isize) {
        let Some(session_index) = self.machine().selected else {
            return;
        };
        let session = &mut self.machine_mut().sessions[session_index];
        if session.tabs.is_empty() {
            return;
        }
        let next = session.selected as isize + delta;
        let next = if next < 0 {
            session.tabs.len() - 1
        } else {
            next as usize % session.tabs.len()
        };
        session.selected = next;
    }

    fn goto_tab(&mut self, index: i32) {
        let tabs = self.flat_tabs();
        if tabs.is_empty() {
            return;
        }
        let chosen = if index < 0 {
            tabs.len() - 1
        } else {
            (index as usize).saturating_sub(1).min(tabs.len() - 1)
        };
        let (machine, session, tab) = tabs[chosen];
        self.machine = machine;
        self.machine_mut().selected = Some(session);
        self.machine_mut().sessions[session].selected = tab;
    }

    fn flat_tabs(&self) -> Vec<(usize, usize, usize)> {
        let mut tabs = Vec::new();
        for (machine_index, machine) in self.machines.iter().enumerate() {
            for (session_index, session) in machine.sessions.iter().enumerate() {
                for tab_index in 0..session.tabs.len() {
                    if self.activity_only && session.tabs[tab_index].activity == Activity::Idle {
                        continue;
                    }
                    tabs.push((machine_index, session_index, tab_index));
                }
            }
        }
        tabs
    }

    fn step_pane(&mut self, delta: isize) {
        let Some(session_index) = self.machine().selected else {
            return;
        };
        let session = &mut self.machine_mut().sessions[session_index];
        let Some(tab) = session.tabs.get_mut(session.selected) else {
            return;
        };
        if tab.panes.len() < 2 {
            return;
        }
        let next = tab.focused as isize + delta;
        let next = if next < 0 {
            tab.panes.len() - 1
        } else {
            next as usize % tab.panes.len()
        };
        tab.focused = next;
    }

    fn swap_focused(&mut self, delta: isize) {
        let Some(session_index) = self.machine().selected else {
            return;
        };
        let session = &mut self.machine_mut().sessions[session_index];
        let Some(tab) = session.tabs.get_mut(session.selected) else {
            return;
        };
        if tab.panes.len() < 2 {
            return;
        }
        let next = tab.focused as isize + delta;
        if next < 0 || next as usize >= tab.panes.len() {
            return;
        }
        tab.panes.swap(tab.focused, next as usize);
        tab.focused = next as usize;
    }

    pub fn palette_entries(&self, keymap: &Keymap) -> Vec<String> {
        let mut entries = Vec::new();
        match self.palette {
            Some(PaletteKind::Commands) | None => {
                let mut seen = Vec::new();
                for binding in keymap.bindings() {
                    if binding.chord.starts_with("mouse:") || seen.contains(&binding.action) {
                        continue;
                    }
                    seen.push(binding.action);
                    entries.push(format!("command {}", binding.action));
                }
                for machine in &self.machines {
                    entries.push(format!("machine {}", machine.label));
                    for session in &machine.sessions {
                        entries.push(format!("session {}", session.label));
                        for tab in &session.tabs {
                            entries.push(format!("tab {}", tab.label));
                        }
                    }
                }
            }
            Some(PaletteKind::Sessions) => {
                for session in &self.machine().sessions {
                    entries.push(format!("session {}", session.label));
                }
            }
            Some(PaletteKind::Machines) => {
                for machine in &self.machines {
                    entries.push(format!("machine {}", machine.label));
                }
            }
        }
        let query = self.palette_query.to_lowercase();
        if query.is_empty() {
            entries
        } else {
            entries
                .into_iter()
                .filter(|entry| entry.to_lowercase().contains(&query))
                .collect()
        }
    }
}

impl Tab {
    fn shell(id: String) -> Self {
        Self {
            id: id.clone(),
            label: id,
            panes: vec![Pane {
                id: "pane-1".into(),
            }],
            focused: 0,
            activity: Activity::Idle,
        }
    }
}

/// Closing a tab asks first. Once confirmed, the last tab closes the whole session.
pub fn close_decision(tab_count: usize, confirmed: bool) -> CloseDecision {
    if !confirmed {
        return CloseDecision::Ask;
    }
    if tab_count <= 1 {
        CloseDecision::DestroySession
    } else {
        CloseDecision::CloseTab
    }
}
