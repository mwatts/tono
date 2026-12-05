//! Wayland window. It reads the model the drive thread publishes and sends keys to `route`.

use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::keymap::KeyPress;
use crate::model::UiModel;
use crate::theme::{self, hex_rgb};

const BUILTIN_FONT: &[u8] =
    include_bytes!("../../tono/composeResources/font/jetbrains_mono_regular.ttf");

pub fn run(model: Arc<Mutex<UiModel>>, keys: Sender<KeyPress>) -> Result<(), String> {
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
    keys: Sender<KeyPress>,
    window: Option<Rc<Window>>,
    context: Option<softbuffer::Context<Rc<Window>>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    modifiers: ModifiersState,
    font: fontdue::Font,
    font_name: String,
    failed: Option<String>,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let mut attributes = Window::default_attributes()
            .with_title("Tono")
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
        eprintln!("tono-omarchy: window open");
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
                    let _ = self.keys.send(press);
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
    attributes.with_name("tono-omarchy", "Tono")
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
        for line in frame.terminal.lines().take(40) {
            draw_text(
                &mut buffer,
                width,
                height,
                &self.font,
                16.0,
                sidebar + 12,
                row,
                line,
                frame.foreground,
            );
            row += 20;
        }
        if frame.images > 0 {
            fill_rect(
                &mut buffer,
                width,
                height,
                sidebar + 12,
                row + 8,
                48,
                48,
                frame.accent,
            );
            draw_text(
                &mut buffer,
                width,
                height,
                &self.font,
                12.0,
                sidebar + 68,
                row + 24,
                &format!(
                    "{} inline image{}",
                    frame.images,
                    if frame.images == 1 { "" } else { "s" }
                ),
                frame.accent,
            );
        }
        if let Some(query) = &frame.palette {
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
                query,
                frame.foreground,
            );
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
    Frame {
        background: hex_rgb(&model.palette.background),
        foreground: hex_rgb(&model.palette.foreground),
        accent: hex_rgb(&model.palette.accent),
        sidebar: model.workspace.sidebar,
        lines: chrome_lines(model),
        terminal: model.terminal.text(),
        images: model.terminal.images().len(),
        palette: model
            .workspace
            .palette
            .is_some()
            .then(|| model.workspace.palette_query.clone()),
        title: window_title(model),
    }
}

struct Frame {
    background: u32,
    foreground: u32,
    accent: u32,
    sidebar: bool,
    lines: Vec<String>,
    terminal: String,
    images: usize,
    palette: Option<String>,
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
        None => "Tono".to_string(),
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
