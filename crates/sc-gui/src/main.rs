mod addon;
mod app;
mod config_io;
mod daemon;
mod dialogs;
mod dupes;
mod hostapi;
mod lengths;
mod library;
mod page;
mod place;
mod player;
mod presets;
mod report;
mod screens;
mod screenshot;
mod sound;
mod star;
mod stats;
#[cfg(test)]
mod testkit;
mod theme;
mod themes;
mod thumbs;
mod update;
mod widgets;

use app::ScApp;
use sc_core::logo;
use sc_core::look::look;

/// The window's title.
pub const TITLE: &str = "SimpleClip";

/// The window's Wayland app id and X11 class. The compositor matches it to the
/// desktop entry (icon, taskbar grouping) and the daemon finds the window by it.
pub const APP_ID: &str = "simpleclip";

/// The icon of the running window, in the accent of the chosen theme.
pub fn window_colors(g: &sc_core::config::GeneralSettings) -> logo::Colors {
    logo::system(look(&g.theme, g.accent.as_deref(), true).accent)
}

pub const ICON_SIZE: u32 = 64;

pub fn window_icon(colors: logo::Colors) -> egui::IconData {
    egui::IconData {
        rgba: logo::render(ICON_SIZE, &colors),
        width: ICON_SIZE,
        height: ICON_SIZE,
    }
}

/// Only one SimpleClip window at a time: the first instance keeps an exclusive
/// lock on a file for as long as it runs, and a second one exits straight away.
/// Returns `false` when another window already holds the lock.
fn claim_single_instance() -> (bool, Option<std::fs::File>) {
    use std::os::fd::AsRawFd;
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("simpleclip");
    let _ = std::fs::create_dir_all(&dir);
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("gui.lock"))
    else {
        return (true, None);
    };
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        (true, Some(file))
    } else {
        (false, None)
    }
}

fn main() -> eframe::Result<()> {
    // (The design-review run opens its own windows and must not be blocked.)
    let _instance = if std::env::var_os("SC_GUI_SHOTS").is_some() {
        None
    } else {
        let (first, lock) = claim_single_instance();
        if !first {
            return Ok(());
        }
        lock
    };
    let general = sc_core::config::Config::default_path()
        .and_then(|p| sc_core::config::Config::load(&p))
        .map(|c| c.general)
        .unwrap_or_default();
    let viewport = egui::ViewportBuilder::default()
        .with_inner_size([1080.0, 720.0])
        .with_min_inner_size([820.0, 560.0])
        .with_title(TITLE)
        .with_app_id(APP_ID)
        .with_icon(window_icon(window_colors(&general)));
    let options = eframe::NativeOptions {
        viewport,
        // See `app::pace`: a vsynced swap can block for good on a hidden
        // workspace.
        vsync: false,
        ..Default::default()
    };
    eframe::run_native(TITLE, options, Box::new(|cc| Ok(Box::new(ScApp::new(cc)))))
}
