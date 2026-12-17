//! The things a shortcut, a tray entry or the CLI can ask the daemon to do.

use crate::state::Daemon;
use sc_core::capture::CaptureState;
use sc_core::config::HotkeyAction;

/// Run the action with this id: `save`, `screenshot`, `open`, or `extra-<n>`
/// for the n-th of the user's own shortcuts.
pub fn run(daemon: &Daemon, id: &str) {
    match id {
        "save" => save(daemon, None),
        "screenshot" => screenshot(daemon),
        "open" => open(),
        other => {
            if let Some(n) = other
                .strip_prefix("extra-")
                .and_then(|n| n.parse::<usize>().ok())
            {
                shortcut(daemon, n);
            }
        }
    }
}

/// Run the n-th of the user's own shortcuts (Settings > Hotkeys > More shortcuts).
pub fn shortcut(daemon: &Daemon, index: usize) {
    let chosen = daemon
        .config
        .read()
        .unwrap()
        .hotkeys
        .extra
        .get(index)
        .cloned();
    match chosen {
        Some(h) => run_action(daemon, h.action, h.secs),
        None => tracing::warn!(index, "no such shortcut"),
    }
}

pub fn run_action(daemon: &Daemon, action: HotkeyAction, secs: u32) {
    match action {
        HotkeyAction::SaveLast => save(daemon, Some(secs)),
        HotkeyAction::Screenshot => screenshot(daemon),
        HotkeyAction::TogglePause => {
            let paused = daemon.capture_state() != CaptureState::Paused;
            daemon.set_paused(paused);
            // Pausing shows its own card.
            if !paused {
                crate::lin::notify("SimpleClip", "Recording resumed");
            }
        }
        HotkeyAction::OpenApp => open(),
        HotkeyAction::OpenFolder => {
            crate::lin::open_folder(&daemon.config.read().unwrap().save.resolve_dir())
        }
    }
}

fn open() {
    if !crate::lin::open_gui() {
        crate::lin::notify(
            "SimpleClip",
            "Couldn't find the SimpleClip window program (sc-gui).",
        );
    }
}

/// Save the last `last_secs` (or the replay length). While paused nothing is
/// saved; the paused card says so instead.
pub fn save(daemon: &Daemon, last_secs: Option<u32>) {
    if daemon.capture_state() == CaptureState::Paused {
        crate::notify::buffering_paused(&daemon.config.read().unwrap());
        return;
    }
    if let Err(e) = daemon.save_clip(last_secs) {
        tracing::warn!(error = %e, "save failed");
        crate::lin::notify("SimpleClip", &format!("Couldn't save clip: {e}"));
    }
}

pub fn screenshot(daemon: &Daemon) {
    if let Err(e) = daemon.screenshot() {
        tracing::warn!(error = %e, "screenshot failed");
        crate::lin::notify("SimpleClip", &format!("Couldn't take screenshot: {e}"));
    }
}
