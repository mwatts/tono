//! Omarchy 4.6 palette. The applied theme is `colors.toml` under the current theme directory.
//! A second write of that file is a change. A missing file uses the built-in palette.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    pub background: String,
    pub foreground: String,
    pub accent: String,
    pub cursor: String,
    pub selection: String,
    pub ansi: [String; 16],
    pub mode: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeSnapshot {
    pub palette: Palette,
    pub font: String,
    pub changed: bool,
    pub fallback: bool,
}

pub struct ThemeWatch {
    colors: Option<PathBuf>,
    last_colors: Option<String>,
    last_font: Option<String>,
    snapshot: ThemeSnapshot,
}

impl ThemeWatch {
    /// Watch the Omarchy theme `colors.toml`, or a fixture directory's `colors.toml`.
    pub fn open(theme_dir: &Path) -> Self {
        let colors = theme_dir.join("colors.toml");
        let mut watch = Self {
            colors: Some(colors),
            last_colors: None,
            last_font: None,
            snapshot: ThemeSnapshot {
                palette: fallback_palette(),
                font: fallback_font(),
                changed: false,
                fallback: true,
            },
        };
        watch.poll();
        watch
    }

    /// The live Omarchy path: `$XDG_STATE_HOME/omarchy/current/theme` when that is set,
    /// otherwise `~/.local/state/omarchy/current/theme`.
    pub fn system() -> Self {
        Self::open(&system_theme_dir())
    }

    pub fn snapshot(&self) -> &ThemeSnapshot {
        &self.snapshot
    }

    /// Read the theme again. `changed` is true when the file or the monospace font differs
    /// from the previous read.
    pub fn poll(&mut self) -> ThemeSnapshot {
        let font = read_monospace_font().unwrap_or_else(fallback_font);
        let text = self
            .colors
            .as_ref()
            .and_then(|path| fs::read_to_string(path).ok());
        let parsed = text.as_deref().and_then(parse_colors_toml);
        let fallback = parsed.is_none();
        let palette = parsed.unwrap_or_else(fallback_palette);
        let changed = self.last_colors.as_deref() != text.as_deref()
            || self.last_font.as_deref() != Some(font.as_str());
        // The first poll records a baseline. A later call reports a change only when the
        // bytes or the font moved, which is what a second write of colors.toml does.
        let report = if self.last_colors.is_none() && self.last_font.is_none() {
            false
        } else {
            changed
        };
        self.last_colors = text;
        self.last_font = Some(font.clone());
        self.snapshot = ThemeSnapshot {
            palette,
            font,
            changed: report,
            fallback,
        };
        self.snapshot.clone()
    }
}

pub fn fallback_font() -> String {
    "JetBrains Mono".to_string()
}

pub fn fallback_palette() -> Palette {
    palette_from_colors(
        "dark",
        &BTreeMap::from([
            ("background".to_string(), "#121212".to_string()),
            ("foreground".to_string(), "#eeeeee".to_string()),
            ("accent".to_string(), "#7aa2f7".to_string()),
        ]),
    )
}

pub fn system_theme_dir() -> PathBuf {
    if let Some(state) = std::env::var_os("XDG_STATE_HOME") {
        return PathBuf::from(state).join("omarchy/current/theme");
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".local/state/omarchy/current/theme")
}

pub fn parse_colors_toml(text: &str) -> Option<Palette> {
    let mut entries = BTreeMap::new();
    let mut mode = "dark".to_string();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim().trim_matches('"').trim();
        if key == "mode" {
            mode = value.to_string();
            continue;
        }
        if key.chars().all(|ch| ch.is_ascii_lowercase() || ch == '_') && is_hex(value) {
            entries.insert(key.to_string(), value.to_string());
        }
    }
    if !["background", "foreground", "accent"]
        .iter()
        .all(|name| entries.contains_key(*name))
    {
        return None;
    }
    Some(palette_from_colors(&mode, &entries))
}

fn palette_from_colors(mode: &str, colors: &BTreeMap<String, String>) -> Palette {
    let foreground = color(colors, &["foreground"]);
    let background = color(colors, &["background"]);
    let bright_foreground = color(colors, &["bright_foreground", "foreground"]);
    let normal = ["red", "green", "yellow", "blue", "magenta", "cyan"];
    let mut ansi = Vec::with_capacity(16);
    ansi.push(background.clone());
    for name in normal {
        ansi.push(color(colors, &[name, "accent"]));
    }
    ansi.push(foreground.clone());
    ansi.push(color(colors, &["muted", "dark_foreground"]));
    for name in normal {
        ansi.push(color(colors, &[&format!("bright_{name}"), name, "accent"]));
    }
    ansi.push(bright_foreground.clone());
    let ansi: [String; 16] = ansi.try_into().expect("16 ansi colors");
    Palette {
        background: background.clone(),
        foreground: foreground.clone(),
        accent: color(colors, &["accent"]),
        cursor: bright_foreground,
        selection: color(
            colors,
            &[
                "selection",
                "lighter_background",
                "muted",
                "dark_foreground",
            ],
        ),
        ansi,
        mode: mode.to_string(),
    }
}

fn color(colors: &BTreeMap<String, String>, names: &[&str]) -> String {
    for name in names {
        if let Some(value) = colors.get(*name) {
            return value.clone();
        }
    }
    colors
        .get("foreground")
        .cloned()
        .unwrap_or_else(|| "#eeeeee".to_string())
}

fn is_hex(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(|byte| byte.is_ascii_hexdigit())
}

pub fn read_monospace_font() -> Option<String> {
    let output = Command::new("fc-match")
        .args(["monospace", "-f", "%{family}"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let name = text.split(',').next().unwrap_or("").trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

pub fn read_monospace_file() -> Option<PathBuf> {
    let output = Command::new("fc-match")
        .args(["monospace", "-f", "%{file}"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let path = PathBuf::from(text.trim());
    if path.is_file() {
        Some(path)
    } else {
        None
    }
}

/// `#rrggbb` to `0xRRGGBB`.
pub fn hex_rgb(hex: &str) -> u32 {
    let hex = hex.trim().trim_start_matches('#');
    u32::from_str_radix(hex, 16).unwrap_or(0)
}
