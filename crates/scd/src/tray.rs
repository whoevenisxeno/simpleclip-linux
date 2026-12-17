//! The tray icon (a StatusNotifierItem, so it works in KDE, GNOME with the
//! AppIndicator extension, waybar, and every other bar that has a tray).

use crate::state::Daemon;
use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};
use ksni::{Icon, Tray};
use sc_core::capture::CaptureState;
use sc_core::logo;
use sc_core::look::look;
use std::sync::mpsc::Sender;
use std::time::Duration;

/// What the icon shows; it is redrawn only when one of these changes.
#[derive(Clone, Copy, PartialEq)]
struct Shown {
    accent: [u8; 3],
    paused: bool,
    waiting: bool,
}

/// The logo at 32x32, drawn on the spot so it carries the current accent:
/// orange pause bars while paused, faded while waiting for a game. Returned as
/// the ARGB32 the tray protocol wants.
fn tray_icon_image(shown: Shown) -> Icon {
    const N: u32 = 32;
    let colors = logo::system(shown.accent);
    let rgba = if shown.paused {
        let glyph = logo::Glyph::Pause;
        logo::render_glyph(N, &logo::for_glyph(glyph, colors), glyph)
    } else if shown.waiting {
        logo::render(N, &logo::paused(colors))
    } else {
        logo::render(N, &colors)
    };
    let data = rgba
        .chunks(4)
        .flat_map(|px| [px[3], px[0], px[1], px[2]])
        .collect();
    Icon {
        width: N as i32,
        height: N as i32,
        data,
    }
}

fn shown_now(daemon: &Daemon) -> Shown {
    let accent = {
        let g = &daemon.config.read().unwrap().general;
        look(&g.theme, g.accent.as_deref(), true).accent
    };
    Shown {
        accent,
        paused: daemon.capture_state() == CaptureState::Paused,
        waiting: daemon.waiting(),
    }
}

struct SimpleClipTray {
    daemon: Daemon,
    shown: Shown,
    quit: Sender<()>,
}

impl SimpleClipTray {
    fn action(&self, id: &'static str) -> Box<dyn Fn(&mut Self) + Send + 'static> {
        Box::new(move |t: &mut Self| {
            let d = t.daemon.clone();
            std::thread::spawn(move || crate::actions::run(&d, id));
        })
    }
}

impl Tray for SimpleClipTray {
    fn id(&self) -> String {
        "simpleclip".into()
    }
    fn title(&self) -> String {
        "SimpleClip".into()
    }
    fn icon_pixmap(&self) -> Vec<Icon> {
        vec![tray_icon_image(self.shown)]
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: if self.shown.paused {
                "SimpleClip - paused"
            } else if self.shown.waiting {
                "SimpleClip - waiting for a game"
            } else {
                "SimpleClip - buffering"
            }
            .into(),
            ..Default::default()
        }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        let d = self.daemon.clone();
        std::thread::spawn(move || crate::actions::run(&d, "open"));
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem {
                label: "Save clip now".into(),
                activate: self.action("save"),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Take screenshot".into(),
                activate: self.action("screenshot"),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Open SimpleClip".into(),
                activate: self.action("open"),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Open clips folder".into(),
                activate: Box::new(|t: &mut Self| {
                    crate::lin::open_folder(&t.daemon.config.read().unwrap().save.resolve_dir());
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: if self.shown.paused {
                    "Resume buffering"
                } else {
                    "Pause buffering"
                }
                .into(),
                activate: Box::new(|t: &mut Self| {
                    let paused = t.daemon.capture_state() != CaptureState::Paused;
                    t.daemon.set_paused(paused);
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "Start at login".into(),
                checked: crate::lin::autostart_enabled(),
                activate: Box::new(|_t: &mut Self| {
                    // Persist through the config so the setting survives restarts
                    // (the daemon re-applies it from there).
                    let on = !crate::lin::autostart_enabled();
                    crate::lin::set_autostart(on);
                    if let Ok(path) = sc_core::config::Config::default_path() {
                        if let Ok(mut cfg) = sc_core::config::Config::load(&path) {
                            cfg.general.autostart = on;
                            let _ = cfg.save(&path);
                        }
                    }
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".into(),
                activate: Box::new(|t: &mut Self| {
                    let _ = t.quit.send(());
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// Run the tray icon until the user picks Quit. Returns when they do. Without a
/// tray host (no bar with a tray) the daemon just carries on without an icon,
/// and this blocks forever.
pub fn run(daemon: Daemon) {
    let (quit_tx, quit_rx) = std::sync::mpsc::channel();
    let mut shown = shown_now(&daemon);
    let tray = SimpleClipTray {
        daemon: daemon.clone(),
        shown,
        quit: quit_tx,
    };
    let handle = match tray.assume_sni_available(true).spawn() {
        Ok(h) => Some(h),
        Err(e) => {
            tracing::warn!(error = %e, "no tray available; running without an icon");
            None
        }
    };
    loop {
        match quit_rx.recv_timeout(Duration::from_millis(250)) {
            Ok(()) => return,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            // No tray: nothing can ever send Quit, so just keep the daemon alive.
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => loop {
                std::thread::sleep(Duration::from_secs(3600));
            },
        }
        // Reflect the state however it changed (menu, `sc pause`, the GUI, a
        // game opening or closing, a new accent colour).
        let now = shown_now(&daemon);
        if now != shown {
            shown = now;
            if let Some(h) = &handle {
                let _ = h.update(move |t: &mut SimpleClipTray| t.shown = now);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_state_has_its_own_icon() {
        let base = Shown {
            accent: [90, 140, 255],
            paused: false,
            waiting: false,
        };
        let icons = [
            tray_icon_image(base),
            tray_icon_image(Shown {
                paused: true,
                ..base
            }),
            tray_icon_image(Shown {
                waiting: true,
                ..base
            }),
            tray_icon_image(Shown {
                accent: [255, 90, 90],
                ..base
            }),
        ];
        for (i, a) in icons.iter().enumerate() {
            assert_eq!(a.data.len(), 32 * 32 * 4);
            for b in &icons[i + 1..] {
                assert_ne!(a.data, b.data);
            }
        }
    }
}
