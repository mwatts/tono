//! Desktop notification and sound. Each request runs one command.

use std::process::Command;

use crate::activity::Attention;

/// Run the one notification and the one sound an attention value asks for.
/// A focused tab passes an empty attention, so nothing is started.
pub fn present(attention: &Attention) {
    if let Some(alert) = &attention.notification {
        let _ = Command::new("notify-send")
            .args(["--app-name", "omarchy-rex", &alert.title, &alert.body])
            .status();
    }
    if let Some(sound) = &attention.sound {
        if let Some(path) = sound_file(sound.name) {
            let _ = Command::new("mpv")
                .args(["--no-terminal", "--no-video", path.to_str().unwrap_or("")])
                .status();
        }
    }
}

fn sound_file(name: &str) -> Option<std::path::PathBuf> {
    let candidates = [
        format!("/usr/share/sounds/freedesktop/stereo/{name}.oga"),
        format!("/usr/share/sounds/freedesktop/stereo/{name}.ogg"),
        format!("/usr/share/omarchy/sounds/{name}.ogg"),
        format!("/usr/share/omarchy/sounds/{name}.mp3"),
    ];
    candidates
        .into_iter()
        .map(std::path::PathBuf::from)
        .find(|path| path.is_file())
}
