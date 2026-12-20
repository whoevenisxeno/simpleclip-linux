//! Which program is in front, one way per desktop:
//! - Hyprland, sway and niri answer through their own command line tools;
//! - KDE Plasma runs a tiny KWin script that tells us over D-Bus;
//! - X11 sessions are asked directly;
//! - GNOME and other Wayland desktops tell nobody, but games that run through
//!   XWayland (most Steam, Proton and Wine games) can still be seen there.

use sc_core::desktop::{Desktop, Session};
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The program in front: its window class, its executable when it can be
/// found, and whether it fills the screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Foreground {
    pub class: String,
    pub pid: Option<u32>,
    pub exe: Option<PathBuf>,
    pub fullscreen: bool,
}

impl Foreground {
    fn new(class: &str, pid: i64, fullscreen: bool) -> Option<Self> {
        let pid = u32::try_from(pid).ok().filter(|p| *p > 0);
        let exe = pid.and_then(|p| std::fs::read_link(format!("/proc/{p}/exe")).ok());
        // Some games leave their window without a class; the program's name
        // has to do.
        let class = match class {
            "" => exe.as_deref()?.file_stem()?.to_string_lossy().into_owned(),
            c => c.to_string(),
        };
        Some(Self {
            class,
            pid,
            exe,
            fullscreen,
        })
    }
}

pub fn run_json(cmd: &str, args: &[&str]) -> Option<serde_json::Value> {
    let out = Command::new(cmd)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| serde_json::from_slice(&out.stdout).ok())
        .flatten()
}

/// What is in front right now. `None` when nothing is, or the desktop doesn't
/// say; clips are then simply not named after a game.
pub fn foreground() -> Option<Foreground> {
    match Session::detect().desktop {
        Desktop::Hyprland => hyprland(&run_json("hyprctl", &["activewindow", "-j"])?),
        Desktop::Sway => sway(&run_json("swaymsg", &["-t", "get_tree"])?),
        Desktop::Niri => niri(
            &run_json("niri", &["msg", "--json", "focused-window"])?,
            run_json("niri", &["msg", "--json", "focused-output"]).as_ref(),
        ),
        Desktop::Kde => kwin::front(),
        Desktop::X11 => x11(),
        _ => xwayland_running().then(x11).flatten(),
    }
}

fn hyprland(v: &serde_json::Value) -> Option<Foreground> {
    // 0 = tiled/floating, 1 = maximized, 2 = fullscreen.
    let fullscreen = v["fullscreen"].as_i64().unwrap_or(0) >= 2;
    Foreground::new(
        v["class"].as_str().unwrap_or_default(),
        v["pid"].as_i64().unwrap_or(0),
        fullscreen,
    )
}

fn sway(tree: &serde_json::Value) -> Option<Foreground> {
    fn focused(n: &serde_json::Value) -> Option<&serde_json::Value> {
        if n["focused"].as_bool() == Some(true) && n["pid"].as_i64().is_some() {
            return Some(n);
        }
        ["nodes", "floating_nodes"]
            .iter()
            .filter_map(|k| n[*k].as_array())
            .flatten()
            .find_map(focused)
    }
    let n = focused(tree)?;
    let class = n["app_id"]
        .as_str()
        .or_else(|| n["window_properties"]["class"].as_str())
        .unwrap_or_default();
    Foreground::new(
        class,
        n["pid"].as_i64().unwrap_or(0),
        n["fullscreen_mode"].as_i64().unwrap_or(0) > 0,
    )
}

/// niri doesn't say "full screen", but a window as large as its screen is.
fn niri(window: &serde_json::Value, output: Option<&serde_json::Value>) -> Option<Foreground> {
    let size = &window["layout"]["window_size"];
    let fills = output.is_some_and(|o| {
        let screen = &o["logical"];
        size[0].as_i64().is_some()
            && size[0].as_i64() == screen["width"].as_i64()
            && size[1].as_i64() == screen["height"].as_i64()
    });
    Foreground::new(
        window["app_id"].as_str().unwrap_or_default(),
        window["pid"].as_i64().unwrap_or(0),
        fills,
    )
}

fn x11() -> Option<Foreground> {
    let w = sc_capture::active_window()?;
    Foreground::new(&w.class, w.pid.map_or(0, i64::from), w.fullscreen)
}

/// Some compositors start XWayland when a program first connects, so look for
/// it before connecting rather than waking it up.
fn xwayland_running() -> bool {
    let Ok(all) = std::fs::read_dir("/proc") else {
        return false;
    };
    all.flatten().any(|p| {
        std::fs::read_to_string(p.path().join("comm")).is_ok_and(|c| c.trim() == "Xwayland")
    })
}

/// KDE Plasma. KWin only tells its own scripts which window is active, so a
/// small one is loaded that passes it on whenever it changes.
mod kwin {
    use super::Foreground;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use zbus::blocking::Connection;

    const NAME: &str = "simpleclip-front";
    const PATH: &str = "/cc/thisis98k/SimpleClip/Front";
    const SCRIPT: &str = include_str!("kwin_front.js");

    static FRONT: Mutex<Option<Foreground>> = Mutex::new(None);

    struct Receiver;

    #[zbus::interface(name = "cc.thisis98k.SimpleClip.Front")]
    impl Receiver {
        fn tell(&self, window: &str) {
            *FRONT.lock().unwrap() = parse(window);
        }
    }

    pub fn parse(window: &str) -> Option<Foreground> {
        let v: serde_json::Value = serde_json::from_str(window).ok()?;
        Foreground::new(
            v["class"].as_str()?,
            v["pid"].as_i64().unwrap_or(0),
            v["full"].as_bool().unwrap_or(false),
        )
    }

    fn call<A: serde::Serialize + zbus::zvariant::DynamicType>(
        bus: &Connection,
        method: &str,
        args: &A,
    ) -> zbus::Result<zbus::Message> {
        bus.call_method(
            Some("org.kde.KWin"),
            "/Scripting",
            Some("org.kde.kwin.Scripting"),
            method,
            args,
        )
    }

    fn load(bus: &Connection) -> Result<(), Box<dyn std::error::Error>> {
        let me = bus.unique_name().ok_or("no bus name")?.to_string();
        let file = crate::lin::runtime_dir().join("kwin-front.js");
        std::fs::write(
            &file,
            SCRIPT.replace("@SERVICE@", &me).replace("@PATH@", PATH),
        )?;
        // One left by an earlier run talks to nobody.
        let _ = call(bus, "unloadScript", &(NAME,));
        call(bus, "loadScript", &(file.to_string_lossy().as_ref(), NAME))?;
        call(bus, "start", &())?;
        tracing::info!("asking KWin which window is in front");
        Ok(())
    }

    /// Connects on first use, and loads the script again if KWin restarted.
    pub fn front() -> Option<Foreground> {
        static BUS: OnceLock<Option<Connection>> = OnceLock::new();
        static CHECKED: Mutex<Option<Instant>> = Mutex::new(None);
        let bus = BUS
            .get_or_init(|| {
                zbus::blocking::connection::Builder::session()
                    .and_then(|b| b.serve_at(PATH, Receiver))
                    .and_then(|b| b.build())
                    .map_err(|e| tracing::warn!(error = %e, "no session bus"))
                    .ok()
            })
            .as_ref()?;
        let mut checked = CHECKED.lock().unwrap();
        let first = checked.is_none();
        if checked.is_none_or(|t| t.elapsed() > Duration::from_secs(20)) {
            *checked = Some(Instant::now());
            let loaded = !first
                && call(bus, "isScriptLoaded", &(NAME,))
                    .and_then(|m| m.body().deserialize::<bool>())
                    .unwrap_or(false);
            if !loaded {
                *FRONT.lock().unwrap() = None;
                if let Err(e) = load(bus) {
                    tracing::warn!(error = %e, "KWin wouldn't say what is in front");
                }
                // It answers as soon as it starts.
                std::thread::sleep(Duration::from_millis(150));
            }
        }
        drop(checked);
        FRONT.lock().unwrap().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_desktops_answer_is_understood() {
        let f = hyprland(&json!({"class": "cs2", "pid": 0, "fullscreen": 2})).unwrap();
        assert_eq!((f.class.as_str(), f.fullscreen), ("cs2", true));
        let tree = json!({"nodes": [{"nodes": [], "floating_nodes": [
            {"focused": true, "pid": 4_000_000_000i64 - 1, "app_id": null,
             "window_properties": {"class": "steam_app_570"}, "fullscreen_mode": 1}]}]});
        let f = sway(&tree).unwrap();
        assert_eq!((f.class.as_str(), f.fullscreen), ("steam_app_570", true));
        let f = kwin::parse(r#"{"class":"dota2","pid":12.0,"full":false}"#).unwrap();
        assert_eq!((f.class.as_str(), f.fullscreen), ("dota2", false));
        assert!(kwin::parse(r#"{"class":"","pid":0,"full":false}"#).is_none());
    }

    #[test]
    fn a_niri_window_the_size_of_its_screen_is_full_screen() {
        let w = json!({"app_id": "game", "pid": 0, "layout": {"window_size": [1920, 1080]}});
        let screen = |h| json!({"logical": {"width": 1920, "height": h}});
        assert!(niri(&w, Some(&screen(1080))).unwrap().fullscreen);
        assert!(!niri(&w, Some(&screen(1200))).unwrap().fullscreen);
        assert!(!niri(&json!({"app_id": "x"}), None).unwrap().fullscreen);
        assert!(niri(&serde_json::Value::Null, None).is_none());
    }

    /// For trying a desktop by hand: prints what is in front for a few seconds.
    ///   cargo test -p scd front::tests::live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live() {
        for _ in 0..8 {
            eprintln!("{:?}", foreground());
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}
