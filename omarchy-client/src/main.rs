//! Launch the native Omarchy client. The window is Wayland-only.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;

use tono_omarchy::drive::{self, DriveConfig};
use tono_omarchy::model::UiModel;

fn main() {
    // Wayland only. The crate is built without the X11 backend, so this cannot attach to display :0.
    std::env::set_var("WINIT_UNIX_BACKEND", "wayland");
    let mut server = None;
    let mut type_text = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--server" => server = args.next(),
            "--type" => type_text = args.next(),
            "--help" | "-h" => {
                println!("tono-omarchy --server unix:///path/rex.sock [--type TEXT]");
                println!("State is kept under $XDG_STATE_HOME/tono-omarchy, not under tono.");
                return;
            }
            other => {
                eprintln!("tono-omarchy: unknown argument {other}");
                std::process::exit(2);
            }
        }
    }
    let server = match drive::server_path(server.as_deref()) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("tono-omarchy: {error}");
            std::process::exit(2);
        }
    };
    let state_dir = drive::state_dir();
    let _ = std::fs::create_dir_all(drive::config_dir());
    drive::remember_state(&state_dir);
    let model = Arc::new(Mutex::new(UiModel::new()));
    let (keys_tx, keys_rx) = mpsc::channel();
    let drive_model = Arc::clone(&model);
    thread::spawn(move || {
        drive::drive(
            DriveConfig {
                server,
                type_text,
                state_dir,
            },
            drive_model,
            keys_rx,
        );
    });
    if let Err(error) = tono_omarchy::ui::run(model, keys_tx) {
        eprintln!("tono-omarchy: {error}");
        std::process::exit(1);
    }
}
