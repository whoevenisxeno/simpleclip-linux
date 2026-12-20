//! Hyprland: the shortcuts, the rule that keeps the app window floating, and
//! showing or hiding that window.
//!
//! Hyprland reads either `hyprland.conf` or `hyprland.lua`, never both, and
//! `hyprctl dispatch` takes the language of the one in use. SimpleClip writes
//! its own small file in that language and has the main one load it.

use crate::front::run_json;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// The app window's Wayland app id.
const APP: &str = "simpleclip";
const APP_CLASS: &str = "class:^(simpleclip)$";
/// Add-on pages open in windows of their own, named after the app. Their class
/// is `simpleclip-<add-on>`, or empty: Sharing is built without one. The title
/// alone would also catch a browser showing a page about SimpleClip.
const ADDON_CLASS: &str = "^(simpleclip-.+)?$";
const ADDON_TITLE: &str = "^(SimpleClip - .+)$";
const HIDDEN: &str = "special:simpleclip";
/// The size the app opens at (see sc-gui).
const SIZE: (u32, u32) = (1080, 720);
const NOTE: &str = "Managed by SimpleClip. Set the shortcuts in the app, not here.";
const MARK: &str = "SimpleClip shortcuts (managed)";

pub fn running() -> bool {
    std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
}

/// Whether the running Hyprland reads `hyprland.lua`.
fn lua() -> bool {
    static LUA: OnceLock<bool> = OnceLock::new();
    *LUA.get_or_init(|| {
        Command::new("hyprctl")
            .arg("systeminfo")
            .output()
            .is_ok_and(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.replace(' ', "") == "configProvider:lua")
            })
    })
}

// --------------------------------------------------------- the shortcuts --

/// One key to bind.
pub struct Bind {
    /// Hyprland's modifiers, such as `CTRL ALT`.
    pub mods: String,
    pub keysym: String,
    /// The arguments for `sc`.
    pub command: String,
}

/// Keys that type accents on layouts with dead keys (US International and
/// many European ones) send another name there. A press only ever sends one of
/// the two, so both can be bound.
fn dead_twin(keysym: &str) -> Option<&'static str> {
    Some(match keysym {
        "grave" => "dead_grave",
        "apostrophe" => "dead_acute",
        "quotedbl" => "dead_diaeresis",
        "asciitilde" => "dead_tilde",
        "asciicircum" => "dead_circumflex",
        _ => return None,
    })
}

fn keysyms(b: &Bind) -> impl Iterator<Item = &str> {
    std::iter::once(b.keysym.as_str()).chain(dead_twin(&b.keysym))
}

/// Window rules changed their wording in 0.53.
fn new_rules(version: &str) -> bool {
    let mut n = version
        .trim_start_matches('v')
        .split('.')
        .map(|p| p.parse::<u32>().unwrap_or(0));
    (n.next().unwrap_or(0), n.next().unwrap_or(0)) >= (0, 53)
}

fn conf_file(binds: &[Bind], sc: &str, scd: Option<&str>, new_rules: bool) -> String {
    let (w, h) = SIZE;
    let mut out = format!("# {NOTE}\n");
    if let Some(scd) = scd {
        // A second daemon exits at once (it takes a lock), so this is safe even
        // though the config is sourced again on every reload.
        out.push_str(&format!("exec-once = {scd}\n"));
    }
    if new_rules {
        out.push_str(&format!(
            "windowrule = match:class ^({APP})$, float on, size {w} {h}, center on\n\
             windowrule = match:class {ADDON_CLASS}, match:title {ADDON_TITLE}, float on, center on\n"
        ));
    } else {
        for rule in ["float", &format!("size {w} {h}"), "center"] {
            out.push_str(&format!("windowrulev2 = {rule}, {APP_CLASS}\n"));
        }
        for rule in ["float", "center"] {
            out.push_str(&format!(
                "windowrulev2 = {rule}, class:{ADDON_CLASS}, title:{ADDON_TITLE}\n"
            ));
        }
    }
    for b in binds {
        for key in keysyms(b) {
            out.push_str(&format!(
                "bind = {}, {key}, exec, {sc} {}\n",
                b.mods, b.command
            ));
        }
    }
    out
}

fn lua_file(binds: &[Bind], sc: &str, scd: Option<&str>) -> String {
    let (w, h) = SIZE;
    let mut out = format!("-- {NOTE}\n");
    if let Some(scd) = scd {
        out.push_str(&format!(
            "hl.on(\"hyprland.start\", function() hl.exec_cmd({scd:?}) end)\n"
        ));
    }
    out.push_str(&format!(
        "hl.window_rule({{ name = \"{APP}\", match = {{ class = \"^({APP})$\" }}, \
         float = true, size = {{ {w}, {h} }}, center = true }})\n\
         hl.window_rule({{ name = \"{APP}-addons\", match = {{ class = \"{ADDON_CLASS}\", title = \"{ADDON_TITLE}\" }}, \
         float = true, center = true }})\n"
    ));
    for b in binds {
        for key in keysyms(b) {
            let keys: Vec<&str> = b.mods.split_whitespace().chain([key]).collect();
            out.push_str(&format!(
                "hl.bind({:?}, hl.dsp.exec_cmd({:?}))\n",
                keys.join(" + "),
                format!("{sc} {}", b.command)
            ));
        }
    }
    out
}

/// Whether the user's own config already binds `sc <command>` by hand. Binding
/// it again would run it twice a press.
fn bound_by_hand(main: &str, command: &str) -> bool {
    main.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with("--") && !l.starts_with('#') && l.contains("bind"))
        .any(|l| {
            l.split(['"', '\'', ',', ']', ')']).any(|part| {
                part.trim().ends_with(&format!("/sc {command}"))
                    || part.trim() == format!("sc {command}")
            })
        })
}

fn dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.config_dir().join("hypr"))
}

/// Write SimpleClip's file, have the main config load it, and reload Hyprland
/// if anything changed.
pub fn sync(binds: Vec<Bind>, autostart: bool) {
    // A test copy must not take the real one's shortcuts.
    if sc_core::paths::sandboxed() {
        return;
    }
    let Some(dir) = dir() else { return };
    let (file, main, load) = if lua() {
        (
            dir.join("simpleclip.lua"),
            dir.join("hyprland.lua"),
            // pcall: a missing file (after uninstalling) is not an error.
            format!("\n-- {MARK}\npcall(require, \"simpleclip\")\n"),
        )
    } else {
        (
            dir.join("simpleclip.conf"),
            dir.join("hyprland.conf"),
            format!("\n# {MARK}\nsource = ~/.config/hypr/simpleclip.conf\n"),
        )
    };
    let text = std::fs::read_to_string(&main).unwrap_or_default();
    let binds: Vec<Bind> = binds
        .into_iter()
        .filter(|b| {
            let by_hand = bound_by_hand(&text, &b.command);
            if by_hand {
                tracing::info!(command = b.command, "already bound in your Hyprland config");
            }
            !by_hand
        })
        .collect();
    let path = |name: &str| crate::lin::sibling(name).display().to_string();
    let (sc, scd) = (path("sc"), path("scd"));
    let scd = autostart.then_some(scd.as_str());
    let content = if lua() {
        lua_file(&binds, &sc, scd)
    } else {
        let version = run_json("hyprctl", &["version", "-j"]);
        let version = version
            .as_ref()
            .and_then(|v| v["version"].as_str().or_else(|| v["tag"].as_str()))
            .unwrap_or_default();
        conf_file(&binds, &sc, scd, new_rules(version))
    };

    let loads = text.contains("require(\"simpleclip\")")
        || text.contains("require, \"simpleclip\"")
        || text.contains("simpleclip.conf\n") && !lua();
    let fresh = std::fs::read_to_string(&file).ok().as_deref() == Some(content.as_str());
    if fresh && (loads || text.is_empty()) {
        return; // up to date; don't reload the compositor needlessly
    }
    let _ = std::fs::create_dir_all(&dir);
    if let Err(e) = std::fs::write(&file, &content) {
        tracing::warn!(error = %e, "can't write the Hyprland shortcuts");
        return;
    }
    if !loads && !text.is_empty() {
        let _ = std::fs::write(&main, format!("{text}{load}"));
    }
    let _ = Command::new("hyprctl")
        .arg("reload")
        .stdout(Stdio::null())
        .spawn();
    tracing::info!(file = %file.display(), "Hyprland shortcuts synced");
}

// ------------------------------------------------------------ the window --

enum Step<'a> {
    MoveTo(&'a str),
    Focus,
    Raise,
}

fn dispatch(step: Step) {
    let args: Vec<String> = if lua() {
        vec![match step {
            Step::MoveTo(ws) => format!(
                "hl.dsp.window.move({{ workspace = \"{ws}\", follow = false, window = \"{APP_CLASS}\" }})"
            ),
            Step::Focus => format!("hl.dsp.focus({{ window = \"{APP_CLASS}\" }})"),
            Step::Raise => "hl.dsp.window.bring_to_top()".into(),
        }]
    } else {
        match step {
            Step::MoveTo(ws) => vec!["movetoworkspacesilent".into(), format!("{ws},{APP_CLASS}")],
            Step::Focus => vec!["focuswindow".into(), APP_CLASS.into()],
            Step::Raise => vec!["bringactivetotop".into()],
        }
    };
    // hyprctl reports a refused command in words, not in its exit code.
    match Command::new("hyprctl").arg("dispatch").args(&args).output() {
        Ok(o) if String::from_utf8_lossy(&o.stdout).trim() == "ok" => {}
        Ok(o) => tracing::warn!(
            command = args.join(" "),
            answer = %String::from_utf8_lossy(&o.stdout).trim(),
            "Hyprland refused"
        ),
        Err(e) => tracing::warn!(error = %e, "couldn't run hyprctl"),
    }
}

/// The open shortcut, with the window already there: put it away if it is in
/// front, else bring it here, over the other windows. It keeps running while
/// put away, so an edit in progress is not lost. False when there is no window.
pub fn toggle_window() -> bool {
    let Some(clients) = run_json("hyprctl", &["clients", "-j"]) else {
        return false;
    };
    let ours = clients
        .as_array()
        .and_then(|a| a.iter().find(|c| c["class"].as_str() == Some(APP)));
    let Some(ours) = ours else { return false };
    let front = run_json("hyprctl", &["activewindow", "-j"]);
    let in_front = front.is_some_and(|a| a["class"].as_str() == Some(APP));
    if in_front && ours["workspace"]["name"].as_str() != Some(HIDDEN) {
        dispatch(Step::MoveTo(HIDDEN));
        return true;
    }
    let here = run_json("hyprctl", &["activeworkspace", "-j"])
        .and_then(|w| w["id"].as_i64())
        .unwrap_or(1);
    if ours["workspace"]["id"].as_i64() != Some(here) {
        dispatch(Step::MoveTo(&here.to_string()));
    }
    dispatch(Step::Focus);
    dispatch(Step::Raise);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bind(mods: &str, keysym: &str, command: &str) -> Bind {
        Bind {
            mods: mods.into(),
            keysym: keysym.into(),
            command: command.into(),
        }
    }

    #[test]
    fn an_accent_key_is_bound_under_both_its_names() {
        let binds = [bind("", "grave", "open"), bind("CTRL ALT", "g", "save")];
        let lua = lua_file(&binds, "/bin/sc", Some("/bin/scd"));
        assert!(lua.contains(r#"hl.bind("grave", hl.dsp.exec_cmd("/bin/sc open"))"#));
        assert!(lua.contains(r#"hl.bind("dead_grave", hl.dsp.exec_cmd("/bin/sc open"))"#));
        assert!(lua.contains(r#"hl.bind("CTRL + ALT + g", hl.dsp.exec_cmd("/bin/sc save"))"#));
        assert_eq!(lua.matches("hl.bind(").count(), 3);
        assert!(lua.contains(r#"title = "^(SimpleClip - .+)$" }, float = true"#));
        let conf = conf_file(&binds, "/bin/sc", None, true);
        assert!(conf.contains("bind = , dead_grave, exec, /bin/sc open\n"));
        assert!(conf.contains("bind = CTRL ALT, g, exec, /bin/sc save\n"));
        assert!(!conf.contains("exec-once"));
    }

    #[test]
    fn rules_are_worded_for_the_version_running() {
        assert!(new_rules("0.57.2") && new_rules("v0.53.0") && new_rules("1.0"));
        assert!(!new_rules("v0.52.1"));
        assert!(conf_file(&[], "sc", None, false).contains("windowrulev2 = float, class:"));
        assert!(conf_file(&[], "sc", None, true).contains("match:class ^(simpleclip)$, float on"));
    }

    #[test]
    fn keys_bound_by_hand_are_left_alone() {
        let lua = "hl.bind(\"CTRL + g\", hl.dsp.exec_cmd(home .. \"/.local/bin/sc save\"))\n\
                   -- hl.bind(\"F1\", hl.dsp.exec_cmd(\"sc open\"))\n";
        assert!(bound_by_hand(lua, "save"));
        assert!(!bound_by_hand(lua, "open"));
        let conf = "bind = ALT, F10, exec, sc save\nbind = , F2, exec, /usr/bin/sc shortcut 1\n";
        assert!(bound_by_hand(conf, "save") && bound_by_hand(conf, "shortcut 1"));
        assert!(!bound_by_hand(conf, "shortcut 0") && !bound_by_hand(conf, "open"));
    }
}
