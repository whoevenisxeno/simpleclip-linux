//! The chime for a new version, played through whatever the desktop has
//! (PipeWire first), so the window never blocks on sound.

use std::path::PathBuf;
use std::process::{Command, Stdio};

static UPDATE_WAV: &[u8] = include_bytes!("../../../assets/sounds/update.wav");

/// The chime as a file players can open, written once.
fn update_file() -> Option<PathBuf> {
    let dir = sc_core::paths::dirs()?.data_local_dir().join("sounds");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("update.wav");
    if std::fs::metadata(&path).map(|m| m.len()).ok() != Some(UPDATE_WAV.len() as u64) {
        std::fs::write(&path, UPDATE_WAV).ok()?;
    }
    Some(path)
}

pub fn play_update() {
    let Some(path) = update_file() else { return };
    std::thread::spawn(move || {
        for (cmd, args) in [
            ("pw-play", &[][..]),
            ("paplay", &[][..]),
            ("aplay", &["-q"][..]),
        ] {
            let ran = Command::new(cmd)
                .args(args)
                .arg(&path)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if ran.is_ok_and(|s| s.success()) {
                return;
            }
        }
    });
}
