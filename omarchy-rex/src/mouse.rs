//! Mouse reports. Nothing is sent unless the program has turned tracking on.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MouseModes {
    pub tracking: bool,
    pub button_event: bool,
    pub any_event: bool,
    pub sgr: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    Release,
    Motion,
}

/// The bytes to send, or nothing when the program is not tracking the mouse.
pub fn mouse_report(
    modes: &MouseModes,
    button: MouseButton,
    column: u16,
    row: u16,
    pressed: bool,
) -> Option<Vec<u8>> {
    if !modes.tracking && !modes.button_event && !modes.any_event {
        return None;
    }
    if matches!(button, MouseButton::Motion) && !modes.any_event && !modes.button_event {
        return None;
    }
    let code: u16 = match button {
        MouseButton::Left | MouseButton::Release => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
        MouseButton::Motion => 32,
    };
    let column = column.max(1);
    let row = row.max(1);
    if modes.sgr {
        let action = if pressed && !matches!(button, MouseButton::Release) {
            'M'
        } else {
            'm'
        };
        Some(format!("\u{1b}[<{code};{column};{row}{action}").into_bytes())
    } else {
        if column > 223 || row > 223 {
            return None;
        }
        let mut bytes = vec![
            0x1b,
            b'[',
            b'M',
            32 + code as u8,
            32 + column as u8,
            32 + row as u8,
        ];
        if matches!(button, MouseButton::Release) {
            bytes[3] = 32 + 3;
        }
        Some(bytes)
    }
}

/// Apply a DEC private mode set or reset (`?1000`, `?1002`, `?1003`, `?1006`).
pub fn apply_mode(modes: &mut MouseModes, mode: u16, enable: bool) {
    match mode {
        1000 => modes.tracking = enable,
        1002 => {
            modes.button_event = enable;
            if enable {
                modes.tracking = true;
            }
        }
        1003 => {
            modes.any_event = enable;
            if enable {
                modes.tracking = true;
            }
        }
        1006 => modes.sgr = enable,
        _ => {}
    }
    if !enable && mode == 1000 {
        modes.button_event = false;
        modes.any_event = false;
    }
}
