//! Wayland window. It reads the model the drive thread publishes and sends keys to `route`.

use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton as WinitButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::drive::{self, ClientEvent};
use crate::keymap::KeyPress;
use crate::kitty::InlineImage;
use crate::model::UiModel;
use crate::mouse::{self, MouseButton, MouseModes};
use crate::terminal::{Ink, Terminal};
use crate::theme::{self, hex_rgb, Palette};

const BUILTIN_FONT: &[u8] =
    include_bytes!("../../tono/composeResources/font/jetbrains_mono_regular.ttf");

pub fn run(model: Arc<Mutex<UiModel>>, keys: Sender<ClientEvent>) -> Result<(), String> {
    let event_loop = EventLoop::new().map_err(|error| error.to_string())?;
    event_loop.set_control_flow(ControlFlow::WaitUntil(
        Instant::now() + Duration::from_millis(32),
    ));
    let mut app = App {
        model,
        keys,
        window: None,
        context: None,
        surface: None,
        modifiers: ModifiersState::empty(),
        font: load_font(),
        font_name: String::new(),
        failed: None,
        cursor: (0.0, 0.0),
    };
    event_loop
        .run_app(&mut app)
        .map_err(|error| error.to_string())?;
    if let Some(error) = app.failed {
        return Err(error);
    }
    Ok(())
}

struct App {
    model: Arc<Mutex<UiModel>>,
    keys: Sender<ClientEvent>,
    window: Option<Rc<Window>>,
    context: Option<softbuffer::Context<Rc<Window>>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    modifiers: ModifiersState,
    font: fontdue::Font,
    font_name: String,
    failed: Option<String>,
    cursor: (f64, f64),
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let mut attributes = Window::default_attributes()
            .with_title("omarchy-rex")
            .with_inner_size(LogicalSize::new(1100.0, 720.0));
        attributes = wayland_name(attributes);
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Rc::new(window),
            Err(error) => {
                self.failed = Some(error.to_string());
                event_loop.exit();
                return;
            }
        };
        let context = match softbuffer::Context::new(Rc::clone(&window)) {
            Ok(context) => context,
            Err(error) => {
                self.failed = Some(error.to_string());
                event_loop.exit();
                return;
            }
        };
        let surface = match softbuffer::Surface::new(&context, Rc::clone(&window)) {
            Ok(surface) => surface,
            Err(error) => {
                self.failed = Some(error.to_string());
                event_loop.exit();
                return;
            }
        };
        eprintln!("omarchy-rex: window open");
        self.window = Some(window);
        self.context = Some(context);
        self.surface = Some(surface);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                if let Some(press) = key_press(&event, self.modifiers) {
                    let _ = self.keys.send(ClientEvent::Key(press));
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x, position.y);
                self.send_pointer(PointerKind::Move);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let Some(button) = winit_button(button) else {
                    return;
                };
                let kind = if state == ElementState::Pressed {
                    PointerKind::Down(button)
                } else {
                    PointerKind::Up(button)
                };
                self.send_pointer(kind);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let up = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y > 0.0,
                    MouseScrollDelta::PixelDelta(offset) => offset.y > 0.0,
                };
                self.send_pointer(if up {
                    PointerKind::WheelUp
                } else {
                    PointerKind::WheelDown
                });
            }
            WindowEvent::Focused(focused) => {
                if let Ok(mut model) = self.model.lock() {
                    model.window_focused = focused;
                    if let Some(block) = model.workspace.focused_block_id() {
                        drive::prepare_feed(&mut model, &block);
                    } else {
                        model.terminal.set_focus(true, focused);
                    }
                }
            }
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(32),
        ));
    }
}

fn wayland_name(attributes: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    use winit::platform::wayland::WindowAttributesExtWayland;
    attributes.with_name("omarchy-rex", "omarchy-rex")
}

fn load_font() -> fontdue::Font {
    let settings = fontdue::FontSettings::default();
    if let Some(path) = theme::read_monospace_file() {
        if let Ok(bytes) = std::fs::read(path) {
            if let Ok(font) = fontdue::Font::from_bytes(bytes, settings) {
                return font;
            }
        }
    }
    fontdue::Font::from_bytes(BUILTIN_FONT, fontdue::FontSettings::default())
        .expect("the built-in monospace font decodes")
}

fn key_press(event: &winit::event::KeyEvent, modifiers: ModifiersState) -> Option<KeyPress> {
    let PhysicalKey::Code(code) = event.physical_key else {
        return None;
    };
    let name = named_code(code)?;
    let text = event
        .text
        .as_ref()
        .map(|text| text.to_string())
        .unwrap_or_default();
    Some(KeyPress::new(
        name,
        &text,
        modifiers.control_key(),
        modifiers.alt_key(),
        modifiers.shift_key(),
    ))
}

fn named_code(code: KeyCode) -> Option<&'static str> {
    Some(match code {
        KeyCode::KeyA => "a",
        KeyCode::KeyB => "b",
        KeyCode::KeyC => "c",
        KeyCode::KeyD => "d",
        KeyCode::KeyE => "e",
        KeyCode::KeyF => "f",
        KeyCode::KeyG => "g",
        KeyCode::KeyH => "h",
        KeyCode::KeyI => "i",
        KeyCode::KeyJ => "j",
        KeyCode::KeyK => "k",
        KeyCode::KeyL => "l",
        KeyCode::KeyM => "m",
        KeyCode::KeyN => "n",
        KeyCode::KeyO => "o",
        KeyCode::KeyP => "p",
        KeyCode::KeyQ => "q",
        KeyCode::KeyR => "r",
        KeyCode::KeyS => "s",
        KeyCode::KeyT => "t",
        KeyCode::KeyU => "u",
        KeyCode::KeyV => "v",
        KeyCode::KeyW => "w",
        KeyCode::KeyX => "x",
        KeyCode::KeyY => "y",
        KeyCode::KeyZ => "z",
        KeyCode::Digit0 => "0",
        KeyCode::Digit1 => "1",
        KeyCode::Digit2 => "2",
        KeyCode::Digit3 => "3",
        KeyCode::Digit4 => "4",
        KeyCode::Digit5 => "5",
        KeyCode::Digit6 => "6",
        KeyCode::Digit7 => "7",
        KeyCode::Digit8 => "8",
        KeyCode::Digit9 => "9",
        KeyCode::Enter => "enter",
        KeyCode::Tab => "tab",
        KeyCode::Backspace => "backspace",
        KeyCode::Escape => "escape",
        KeyCode::Space => "space",
        KeyCode::ArrowUp => "up",
        KeyCode::ArrowDown => "down",
        KeyCode::ArrowLeft => "left",
        KeyCode::ArrowRight => "right",
        KeyCode::PageUp => "pageup",
        KeyCode::PageDown => "pagedown",
        KeyCode::Minus => "-",
        KeyCode::Equal => "=",
        KeyCode::Slash => "/",
        KeyCode::Period => ".",
        KeyCode::Backquote => "`",
        KeyCode::BracketLeft => "[",
        KeyCode::BracketRight => "]",
        _ => return None,
    })
}

impl App {
    fn redraw(&mut self) {
        let Some(frame) = self.frame() else { return };
        let Some(window) = self.window.clone() else {
            return;
        };
        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        let size = window.inner_size();
        let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return;
        };
        if surface.resize(width, height).is_err() {
            return;
        }
        let mut buffer = match surface.buffer_mut() {
            Ok(buffer) => buffer,
            Err(_) => return,
        };
        window.set_title(&frame.title);
        let width = buffer.width().get() as usize;
        let height = buffer.height().get() as usize;
        buffer.fill(frame.background);
        let mut y = 8i32;
        let sidebar = if frame.sidebar { 280 } else { 0 };
        if sidebar > 0 {
            fill_rect(
                &mut buffer,
                width,
                height,
                0,
                0,
                sidebar,
                height as i32,
                shade(frame.background),
            );
        }
        for (index, line) in frame.lines.iter().enumerate() {
            let color = if index == 0 {
                frame.accent
            } else {
                frame.foreground
            };
            draw_text(
                &mut buffer,
                width,
                height,
                &self.font,
                12.0,
                8,
                y,
                line,
                color,
            );
            y += 18;
            if y > height as i32 - 28 {
                break;
            }
        }
        let mut row = 8i32;
        for line in frame.rows.iter().take(40) {
            let mut column = sidebar + 12;
            for glyph in line {
                if glyph.bg != frame.background {
                    fill_rect(&mut buffer, width, height, column, row, 9, 20, glyph.bg);
                }
                if glyph.ch != ' ' {
                    draw_text(
                        &mut buffer,
                        width,
                        height,
                        &self.font,
                        16.0,
                        column,
                        row,
                        &glyph.ch.to_string(),
                        glyph.fg,
                    );
                }
                column += 9;
            }
            row += 20;
        }
        for image in &frame.images {
            blit_rgba(
                &mut buffer,
                width,
                height,
                sidebar + 12,
                row + 8,
                &image.rgba,
                image.width,
                image.height,
            );
            row += image.height.min(160) as i32 + 8;
        }
        if let Some(palette) = &frame.palette {
            fill_rect(
                &mut buffer,
                width,
                height,
                sidebar + 40,
                48,
                (width as i32 - sidebar - 80).max(40),
                280,
                shade(frame.background),
            );
            draw_text(
                &mut buffer,
                width,
                height,
                &self.font,
                18.0,
                sidebar + 52,
                64,
                "Command palette",
                frame.accent,
            );
            draw_text(
                &mut buffer,
                width,
                height,
                &self.font,
                16.0,
                sidebar + 52,
                92,
                &palette.query,
                frame.foreground,
            );
            let mut entry_y = 120i32;
            for (index, entry) in palette.entries.iter().take(12).enumerate() {
                let color = if index == palette.selected {
                    frame.accent
                } else {
                    frame.foreground
                };
                draw_text(
                    &mut buffer,
                    width,
                    height,
                    &self.font,
                    15.0,
                    sidebar + 52,
                    entry_y,
                    entry,
                    color,
                );
                entry_y += 20;
            }
        }
        let status = frame.lines.last().map(String::as_str).unwrap_or("");
        draw_text(
            &mut buffer,
            width,
            height,
            &self.font,
            13.0,
            8,
            height as i32 - 22,
            status,
            frame.accent,
        );
        let _ = buffer.present();
    }

    fn frame(&mut self) -> Option<Frame> {
        let model = self.model.lock().ok()?;
        if model.font_name != self.font_name {
            drop(model);
            self.font = load_font();
            let model = self.model.lock().ok()?;
            self.font_name = model.font_name.clone();
            return Some(frame_from(&model));
        }
        Some(frame_from(&model))
    }
}

fn frame_from(model: &UiModel) -> Frame {
    let palette = model.workspace.palette.map(|_| PaletteView {
        query: model.workspace.palette_query.clone(),
        entries: palette_lines(model),
        selected: model.workspace.palette_index,
    });
    Frame {
        background: hex_rgb(&model.palette.background),
        foreground: hex_rgb(&model.palette.foreground),
        accent: hex_rgb(&model.palette.accent),
        sidebar: model.workspace.sidebar,
        lines: chrome_lines(model),
        rows: paint_cells(&model.terminal, &model.palette),
        images: model.terminal.images().to_vec(),
        palette,
        title: window_title(model),
    }
}

struct PaletteView {
    query: String,
    entries: Vec<String>,
    selected: usize,
}

struct Frame {
    background: u32,
    foreground: u32,
    accent: u32,
    sidebar: bool,
    lines: Vec<String>,
    rows: Vec<Vec<Glyph>>,
    images: Vec<InlineImage>,
    palette: Option<PaletteView>,
    title: String,
}

fn chrome_lines(model: &UiModel) -> Vec<String> {
    let mut lines = Vec::new();
    let machine = model.workspace.machine();
    lines.push(machine.label.clone());
    for (index, session) in machine.sessions.iter().enumerate() {
        let mark = if machine.selected == Some(index) {
            ">"
        } else {
            " "
        };
        lines.push(format!("{mark} {}", session.label));
        if machine.selected == Some(index) {
            for (tab_index, tab) in session.tabs.iter().enumerate() {
                let mark = if session.selected == tab_index {
                    "*"
                } else {
                    " "
                };
                lines.push(format!("  {mark} {} {}", tab.label, tab.activity.label()));
            }
        }
    }
    if model.workspace.debug {
        lines.extend(model.log.iter().rev().take(6).cloned());
    }
    let session = model
        .workspace
        .selected_session()
        .map(|session| session.label.as_str())
        .unwrap_or("no session");
    let tab = model
        .workspace
        .selected_session()
        .and_then(|session| session.tabs.get(session.selected))
        .map(|tab| format!("{} {}", tab.label, tab.activity.label()))
        .unwrap_or_else(|| "no tab".into());
    lines.push(format!(
        "{}  {session}  {tab}  {}  {}",
        if model.connected {
            "connected"
        } else {
            "connecting"
        },
        model.font_name,
        if model.typed_marker { "typed" } else { "" }
    ));
    lines
}

fn window_title(model: &UiModel) -> String {
    let session = model.workspace.selected_session();
    match session {
        Some(session) => {
            let tab = session
                .tabs
                .get(session.selected)
                .map(|tab| tab.label.as_str())
                .unwrap_or("tab");
            format!(
                "{tab} - {} · {}",
                session.label,
                model.workspace.machine().label
            )
        }
        None => "omarchy-rex".to_string(),
    }
}

/// What the pointer did. The window turns this into a mouse report when tracking is on.
#[derive(Clone, Copy, Debug)]
pub enum PointerKind {
    Move,
    Down(MouseButton),
    Up(MouseButton),
    WheelUp,
    WheelDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Glyph {
    pub ch: char,
    pub fg: u32,
    pub bg: u32,
}

/// The command list the palette panel draws. Empty when the palette is closed.
pub fn palette_lines(model: &UiModel) -> Vec<String> {
    if model.workspace.palette.is_none() {
        return Vec::new();
    }
    model.workspace.palette_entries(&model.keymap)
}

/// One cell of the terminal, with ANSI colors taken from the palette at draw time.
pub fn paint_cells(terminal: &Terminal, palette: &Palette) -> Vec<Vec<Glyph>> {
    let (cols, rows, cells) = terminal.grid();
    let mut painted = Vec::with_capacity(rows);
    for row in 0..rows {
        let start = row * cols;
        let mut line = Vec::with_capacity(cols);
        for cell in &cells[start..start + cols] {
            line.push(Glyph {
                ch: cell.ch,
                fg: resolve_ink(cell.fg, palette, true),
                bg: resolve_ink(cell.bg, palette, false),
            });
        }
        painted.push(line);
    }
    painted
}

pub fn resolve_ink(ink: Ink, palette: &Palette, foreground: bool) -> u32 {
    match ink {
        Ink::Default => hex_rgb(if foreground {
            &palette.foreground
        } else {
            &palette.background
        }),
        Ink::Ansi(index) => hex_rgb(&palette.ansi[index as usize % 16]),
        Ink::Rgb(rgb) => rgb,
    }
}

/// Encode a pointer event. Nothing is returned until the program enables tracking.
pub fn pointer_report(
    modes: &MouseModes,
    kind: PointerKind,
    column: u16,
    row: u16,
) -> Option<Vec<u8>> {
    let (button, pressed) = match kind {
        PointerKind::Move => (MouseButton::Motion, true),
        PointerKind::Down(button) => (button, true),
        PointerKind::Up(_) => (MouseButton::Release, false),
        PointerKind::WheelUp => (MouseButton::WheelUp, true),
        PointerKind::WheelDown => (MouseButton::WheelDown, true),
    };
    mouse::mouse_report(modes, button, column, row, pressed)
}

/// Map a window pixel to a 1-based terminal cell. `origin` is the top-left of the grid.
pub fn cell_of(x: f64, y: f64, origin_x: f64, origin_y: f64) -> (u16, u16) {
    let column = ((x - origin_x) / 9.0).floor().max(0.0) as u16;
    let row = ((y - origin_y) / 20.0).floor().max(0.0) as u16;
    (column.min(499) + 1, row.min(499) + 1)
}

/// Copy decoded RGBA into the window buffer. A zero alpha pixel is left alone.
pub fn blit_rgba(
    buffer: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    rgba: &[u8],
    img_w: u32,
    img_h: u32,
) {
    let img_w = img_w as usize;
    let img_h = img_h as usize;
    if img_w == 0 || img_h == 0 || width == 0 || height == 0 {
        return;
    }
    for row in 0..img_h {
        for col in 0..img_w {
            let pixel = (row * img_w + col) * 4;
            if pixel + 3 >= rgba.len() {
                return;
            }
            if rgba[pixel + 3] == 0 {
                continue;
            }
            let px = x + col as i32;
            let py = y + row as i32;
            if px < 0 || py < 0 || px as usize >= width || py as usize >= height {
                continue;
            }
            let index = py as usize * width + px as usize;
            if index >= buffer.len() {
                continue;
            }
            let red = rgba[pixel] as u32;
            let green = rgba[pixel + 1] as u32;
            let blue = rgba[pixel + 2] as u32;
            buffer[index] = (red << 16) | (green << 8) | blue;
        }
    }
}

impl App {
    fn send_pointer(&mut self, kind: PointerKind) {
        let (modes, sidebar) = {
            let Ok(model) = self.model.lock() else {
                return;
            };
            (model.terminal.mouse.clone(), model.workspace.sidebar)
        };
        let origin_x = if sidebar { 292.0 } else { 12.0 };
        let (column, row) = cell_of(self.cursor.0, self.cursor.1, origin_x, 8.0);
        if let Some(bytes) = pointer_report(&modes, kind, column, row) {
            let _ = self.keys.send(ClientEvent::Write(bytes));
        }
    }
}

fn winit_button(button: WinitButton) -> Option<MouseButton> {
    match button {
        WinitButton::Left => Some(MouseButton::Left),
        WinitButton::Middle => Some(MouseButton::Middle),
        WinitButton::Right => Some(MouseButton::Right),
        _ => None,
    }
}

fn shade(color: u32) -> u32 {
    let r = ((color >> 16) & 0xff).saturating_add(18);
    let g = ((color >> 8) & 0xff).saturating_add(18);
    let b = (color & 0xff).saturating_add(18);
    (r << 16) | (g << 8) | b
}

fn fill_rect(
    buffer: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
) {
    for row in y..y + h {
        if row < 0 || row as usize >= height {
            continue;
        }
        for col in x..x + w {
            if col < 0 || col as usize >= width {
                continue;
            }
            buffer[row as usize * width + col as usize] = color;
        }
    }
}

fn draw_text(
    buffer: &mut [u32],
    width: usize,
    height: usize,
    font: &fontdue::Font,
    px: f32,
    mut x: i32,
    y: i32,
    text: &str,
    color: u32,
) {
    for ch in text.chars().take(120) {
        if ch == '\n' {
            break;
        }
        let (metrics, bitmap) = font.rasterize(ch, px);
        let top = y + (px as i32 - metrics.height as i32 - metrics.ymin);
        for row in 0..metrics.height {
            for col in 0..metrics.width {
                let coverage = bitmap[row * metrics.width + col];
                blend_px(
                    buffer,
                    width,
                    height,
                    x + metrics.xmin + col as i32,
                    top + row as i32,
                    color,
                    coverage,
                );
            }
        }
        x += metrics.advance_width.round() as i32;
        if x > width as i32 {
            break;
        }
    }
}

fn blend_px(
    buffer: &mut [u32],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    color: u32,
    coverage: u8,
) {
    if coverage == 0 || x < 0 || y < 0 || x as usize >= width || y as usize >= height {
        return;
    }
    let index = y as usize * width + x as usize;
    buffer[index] = blend(buffer[index], color, coverage);
}

fn blend(dst: u32, src: u32, coverage: u8) -> u32 {
    let alpha = coverage as u32;
    let inverse = 255 - alpha;
    let mix = |shift: u32| {
        let from = (dst >> shift) & 0xff;
        let to = (src >> shift) & 0xff;
        (to * alpha + from * inverse) / 255
    };
    (mix(16) << 16) | (mix(8) << 8) | mix(0)
}
