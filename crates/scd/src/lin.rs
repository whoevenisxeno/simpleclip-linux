//! Desktop glue for Linux: single instance, what is in front, autostart, the
//! sounds, update cards, and bringing the app window up.

use crate::state::Daemon;
use sc_core::config::GeneralSettings;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The runtime directory (`$XDG_RUNTIME_DIR/simpleclip`), made on demand.
pub fn runtime_dir() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("simpleclip");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Take the daemon's lock. Returns false when another daemon already holds it.
/// The lock lives as long as the process.
pub fn acquire_single_instance() -> bool {
    use std::os::fd::AsRawFd;
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(runtime_dir().join("scd.lock"))
    else {
        return true; // can't tell; let the IPC socket decide
    };
    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    if locked {
        std::mem::forget(file); // held until exit
    }
    locked
}

/// The program in front: its window class, its executable when it can be
/// found, and whether it fills the screen.
#[derive(Clone, Debug, Default)]
pub struct Foreground {
    pub class: String,
    pub pid: Option<u32>,
    pub exe: Option<PathBuf>,
    pub fullscreen: bool,
}

fn exe_of(pid: i64) -> Option<PathBuf> {
    (pid > 0)
        .then(|| std::fs::read_link(format!("/proc/{pid}/exe")).ok())
        .flatten()
}

fn run_json(cmd: &str, args: &[&str]) -> Option<serde_json::Value> {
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

/// What is in front right now. Wayland has no portable way to ask, so this
/// speaks Hyprland and sway; elsewhere it is `None` and clips are simply not
/// named after a game.
pub fn foreground() -> Option<Foreground> {
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        let v = run_json("hyprctl", &["activewindow", "-j"])?;
        let class = v["class"].as_str().filter(|c| !c.is_empty())?.to_string();
        let pid = v["pid"].as_i64().unwrap_or(0);
        return Some(Foreground {
            class,
            pid: u32::try_from(pid).ok().filter(|p| *p > 0),
            exe: exe_of(pid),
            // 0 = tiled/floating, 1 = maximized, 2 = fullscreen.
            fullscreen: v["fullscreen"].as_i64().unwrap_or(0) >= 2,
        });
    }
    if std::env::var_os("SWAYSOCK").is_some() {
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
        let tree = run_json("swaymsg", &["-t", "get_tree"])?;
        let n = focused(&tree)?;
        let class = n["app_id"]
            .as_str()
            .or_else(|| n["window_properties"]["class"].as_str())
            .filter(|c| !c.is_empty())?
            .to_string();
        let pid = n["pid"].as_i64().unwrap_or(0);
        return Some(Foreground {
            class,
            pid: u32::try_from(pid).ok().filter(|p| *p > 0),
            exe: exe_of(pid),
            fullscreen: n["fullscreen_mode"].as_i64().unwrap_or(0) > 0,
        });
    }
    None
}

/// The program that is really the game. Under Wine or Proton the process is
/// Wine's loader, and the game's own `.exe` is in its command line (as a
/// Windows path such as `Z:\home\...\game.exe` or `C:\...`).
pub fn game_program(fg: &Foreground) -> Option<PathBuf> {
    if let Some(pid) = fg.pid {
        if let Ok(raw) = std::fs::read(format!("/proc/{pid}/cmdline")) {
            let exe = raw
                .split(|b| *b == 0)
                .filter_map(|a| std::str::from_utf8(a).ok())
                .find(|a| a.to_ascii_lowercase().ends_with(".exe"));
            if let Some(exe) = exe {
                return Some(PathBuf::from(exe));
            }
        }
    }
    fg.exe.clone()
}

// ------------------------------------------------------------ the sound --

static SAVE_WAV: &[u8] = include_bytes!("../../../assets/sounds/save.wav");
static STACK_WAV: &[u8] = include_bytes!("../../../assets/sounds/stack.wav");
static UPDATE_WAV: &[u8] = include_bytes!("../../../assets/sounds/update.wav");

/// A built-in sound written out once as a file players can open.
fn builtin_sound(name: &str, bytes: &[u8]) -> Option<PathBuf> {
    let dir = sc_core::paths::dirs()?.data_local_dir().join("sounds");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(name);
    if std::fs::metadata(&path).map(|m| m.len()).ok() != Some(bytes.len() as u64) {
        std::fs::write(&path, bytes).ok()?;
    }
    Some(path)
}

/// Play a sound file with whatever player is installed (PipeWire first).
pub fn play_file(path: &Path) {
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        for (cmd, args) in [
            ("pw-play", &[][..]),
            ("paplay", &[][..]),
            ("aplay", &["-q"][..]),
            (
                "ffplay",
                &["-nodisp", "-autoexit", "-loglevel", "quiet"][..],
            ),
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

/// Play the save sound: the user's own file if one is set and exists, else the
/// chosen built-in one. Async; returns immediately.
pub fn play_save_sound(g: &GeneralSettings) {
    if let Some(file) = g.save_sound_file.as_ref().filter(|f| f.exists()) {
        play_file(file);
        return;
    }
    let built_in = match g.save_sound_style {
        sc_core::config::SaveSound::Shutter => builtin_sound("save.wav", SAVE_WAV),
        sc_core::config::SaveSound::Stack => builtin_sound("stack.wav", STACK_WAV),
    };
    if let Some(file) = built_in {
        play_file(&file);
    }
}

/// The short two-tone chime for a new version.
pub fn play_update_sound() {
    if let Some(file) = builtin_sound("update.wav", UPDATE_WAV) {
        play_file(&file);
    }
}

// ------------------------------------------------------------ autostart --

fn autostart_file() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.config_dir().join("autostart/simpleclip.desktop"))
}

pub fn autostart_enabled() -> bool {
    autostart_file().is_some_and(|p| p.exists())
}

/// Keep the XDG autostart entry in step with the setting.
pub fn set_autostart(on: bool) {
    let Some(path) = autostart_file() else { return };
    if !on {
        let _ = std::fs::remove_file(path);
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=SimpleClip\n\
         Comment=Instant replay: saves the last seconds of your screen\n\
         Exec={} --foreground\nIcon=simpleclip\nTerminal=false\n\
         X-GNOME-Autostart-enabled=true\n",
        exe.display()
    );
    if std::fs::read_to_string(&path).ok().as_deref() == Some(entry.as_str()) {
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, entry);
}

// ----------------------------------------------------------- the window --

/// A program installed next to this one (or on PATH).
pub fn sibling(name: &str) -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(name)))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from(name))
}

/// The app window's Wayland app id / X11 class.
const GUI_CLASS: &str = "simpleclip";

/// Bring the SimpleClip window up (a new window if none is open). Returns
/// false if it could not be started.
pub fn open_gui() -> bool {
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        let class_re = format!("class:^({GUI_CLASS})$");
        if let Some(clients) = run_json("hyprctl", &["clients", "-j"]) {
            let ours = clients
                .as_array()
                .and_then(|a| a.iter().find(|c| c["class"].as_str() == Some(GUI_CLASS)));
            if let Some(win) = ours {
                let focused = run_json("hyprctl", &["activewindow", "-j"])
                    .is_some_and(|a| a["class"].as_str() == Some(GUI_CLASS));
                let on_special = win["workspace"]["name"]
                    .as_str()
                    .is_some_and(|n| n.starts_with("special:"));
                // Already in front: pressing the shortcut again tucks it away.
                if focused && !on_special {
                    let _ = Command::new("hyprctl")
                        .args([
                            "dispatch",
                            "movetoworkspacesilent",
                            &format!("special:simpleclip,{class_re}"),
                        ])
                        .status();
                } else if on_special {
                    let ws = run_json("hyprctl", &["activeworkspace", "-j"])
                        .and_then(|w| w["id"].as_i64())
                        .unwrap_or(1);
                    let _ = Command::new("hyprctl")
                        .args([
                            "dispatch",
                            "movetoworkspacesilent",
                            &format!("{ws},{class_re}"),
                        ])
                        .status();
                    let _ = Command::new("hyprctl")
                        .args(["dispatch", "focuswindow", &class_re])
                        .status();
                } else {
                    let _ = Command::new("hyprctl")
                        .args(["dispatch", "focuswindow", &class_re])
                        .status();
                }
                return true;
            }
        }
    }
    Command::new(sibling("sc-gui"))
        .stdin(Stdio::null())
        .spawn()
        .is_ok()
}

/// Open a folder in the file manager.
pub fn open_folder(path: &Path) {
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("xdg-open")
        .arg(path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Show a short card (errors, hotkey problems).
pub fn notify(title: &str, body: &str) {
    let kind = if title.to_ascii_lowercase().contains("couldn")
        || body.to_ascii_lowercase().contains("couldn")
    {
        crate::popup::Kind::Error
    } else {
        crate::popup::Kind::Info
    };
    crate::popup::show(crate::popup::Popup::simple(kind, title, body));
}

// ---------------------------------------------------------------- theme --

/// Whether the desktop prefers dark, for the "Auto" theme. Asks the
/// freedesktop Settings portal; with no answer (or no preference) it is dark,
/// SimpleClip's own default.
pub fn system_dark() -> bool {
    use ashpd::desktop::settings::{ColorScheme, Settings};
    let asked = pollster::block_on(async {
        let settings = Settings::new().await.ok()?;
        settings.color_scheme().await.ok()
    });
    !matches!(asked, Some(ColorScheme::PreferLight))
}

// ------------------------------------------------------------- processes --

/// Whether a process is still alive (and not a zombie).
pub fn is_running(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| {
            // The state follows the command name, which is in parentheses and
            // may itself contain spaces or parentheses.
            let after = &s[s.rfind(')')? + 1..];
            after
                .split_whitespace()
                .next()
                .map(|st| st != "Z" && st != "X")
        })
        .unwrap_or(false)
}

// --------------------------------------------------------------- machine --

/// The distribution's name and version, from os-release.
pub fn os_version() -> String {
    let text = std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .unwrap_or_default();
    text.lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
        .map(|v| v.trim_matches('"').to_string())
        .unwrap_or_else(|| "Linux".into())
}

pub fn kernel_version() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unknown".into())
}

// --------------------------------------------------------------- updates --

/// How often a running SimpleClip looks for a new version.
const UPDATE_EVERY: std::time::Duration = std::time::Duration::from_secs(6 * 60);

/// The version the chime last played for, so it plays once per version while
/// the card can show at every check.
static LAST_ANNOUNCED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn first_time_for(last: &mut Option<String>, version: &str) -> bool {
    if last.as_deref() == Some(version) {
        return false;
    }
    *last = Some(version.to_string());
    true
}

pub fn announce_update(daemon: &Daemon, version: &str, with_card: bool) {
    let first = first_time_for(&mut LAST_ANNOUNCED.lock().unwrap(), version);
    let cfg = daemon.config.read().unwrap().clone();
    if with_card && cfg.general.notify {
        crate::popup::configure(&cfg.general);
        crate::popup::show(crate::popup::Popup {
            kind: crate::popup::Kind::Info,
            compact: false,
            title: format!("SimpleClip {version} is available"),
            lines: vec![
                "Open SimpleClip to update. It only takes a moment.".to_string(),
                format!("You have {}", env!("CARGO_PKG_VERSION")),
            ],
        });
    }
    if first && cfg.general.update_sound {
        play_update_sound();
    }
}

/// Look for a new version every few minutes while the daemon runs.
pub fn watch_updates(daemon: Daemon) {
    std::thread::Builder::new()
        .name("sc-update-watch".into())
        .spawn(move || loop {
            std::thread::sleep(UPDATE_EVERY);
            if !daemon.config.read().unwrap().general.update_check {
                continue;
            }
            if let Ok(Some(release)) = sc_core::update::fetch_latest(env!("CARGO_PKG_VERSION")) {
                announce_update(&daemon, &release.version, true);
            }
        })
        .ok();
}

/// A card shortly after start-up: SimpleClip is running in the background, and
/// whether a newer version is out. Waits a little for the network at login.
pub fn announce_startup(daemon: Daemon) {
    std::thread::Builder::new()
        .name("sc-startup-card".into())
        .spawn(move || {
            let (notify_on, check, hotkey, secs) = {
                let c = daemon.config.read().unwrap();
                (
                    c.general.notify,
                    c.general.update_check,
                    c.hotkeys.save.clone(),
                    c.buffer.replay_duration_secs,
                )
            };
            if !notify_on {
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(3));
            let mut title = "SimpleClip is running".to_string();
            let mut lines = vec![format!("{hotkey} saves the last {secs}s")];
            if check {
                let current = env!("CARGO_PKG_VERSION");
                let mut result = Err(String::new());
                for attempt in 0..4 {
                    result = sc_core::update::fetch_latest(current);
                    if result.is_ok() {
                        break;
                    }
                    if attempt < 3 {
                        std::thread::sleep(std::time::Duration::from_secs(3));
                    }
                }
                match result {
                    Ok(Some(r)) => {
                        title = format!("SimpleClip {} is available", r.version);
                        if first_time_for(&mut LAST_ANNOUNCED.lock().unwrap(), &r.version)
                            && daemon.config.read().unwrap().general.update_sound
                        {
                            play_update_sound();
                        }
                        lines.insert(
                            0,
                            "Open SimpleClip to update. It only takes a moment.".to_string(),
                        );
                    }
                    Ok(None) => lines.push(format!("You are up to date ({current})")),
                    Err(_) => lines.push("Couldn't check for updates".to_string()),
                }
            }
            crate::popup::show(crate::popup::Popup {
                kind: crate::popup::Kind::Info,
                compact: false,
                title,
                lines,
            });
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chime_plays_once_per_version() {
        let mut last = None;
        assert!(first_time_for(&mut last, "9.0.0"));
        assert!(!first_time_for(&mut last, "9.0.0"));
        assert!(first_time_for(&mut last, "9.1.0"));
    }

    #[test]
    fn this_process_is_running() {
        assert!(is_running(std::process::id()));
        assert!(!is_running(u32::MAX - 1));
    }
}
