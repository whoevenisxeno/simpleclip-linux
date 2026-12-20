//! Global shortcuts, registered with the compositor itself so nothing needs
//! elevated permissions and the keys work with any window in front.
//!
//! - Hyprland: a SimpleClip-owned config snippet with one bind per action, which
//!   calls the `sc` client, and an `exec-once` that starts the daemon at login.
//!   It is sourced once from the main config and Hyprland is reloaded only when
//!   something actually changed.
//! - Everywhere else with the GlobalShortcuts portal (KDE, GNOME 48+, COSMIC):
//!   the shortcuts are registered over D-Bus and activations come back as signals.
//!
//! Where neither exists, bind a key to `sc save`, `sc screenshot` and `sc open`
//! (and `sc shortcut <n>` for your own shortcuts) in the compositor's settings.

use crate::state::Daemon;
use futures_util::StreamExt;
use sc_core::config::{Config, HotkeySettings};
use sc_core::keys::Shortcut;
use std::time::Duration;

/// The three built-in shortcuts: (config name, `sc` subcommand, label).
const ACTIONS: [(&str, &str, &str); 3] = [
    ("save", "save", "Save the last seconds as a clip"),
    ("screenshot", "screenshot", "Save a screenshot"),
    ("open", "open", "Open SimpleClip"),
];

fn spec_of<'a>(hk: &'a HotkeySettings, action: &str) -> &'a str {
    match action {
        "save" => &hk.save,
        "screenshot" => &hk.screenshot,
        _ => &hk.open,
    }
}

/// One key to register: what the portal calls it, the keys, what it does in
/// words, and the `sc` command a compositor bind runs.
#[derive(Debug, Clone, PartialEq)]
struct Binding {
    id: String,
    spec: String,
    label: String,
    command: String,
}

/// Every shortcut that is switched on: the three built-in ones, then the
/// user's own. A key already taken by an earlier one is skipped, as on Windows.
fn bindings(hk: &HotkeySettings) -> Vec<Binding> {
    let mut out: Vec<Binding> = Vec::new();
    let builtin = ACTIONS.iter().map(|(name, cmd, label)| Binding {
        id: name.to_string(),
        spec: spec_of(hk, name).to_string(),
        label: label.to_string(),
        command: cmd.to_string(),
    });
    let extra = hk.extra.iter().enumerate().map(|(i, h)| Binding {
        id: format!("extra-{i}"),
        spec: h.keys.clone(),
        label: h.describe(),
        command: format!("shortcut {i}"),
    });
    let mut taken: Vec<String> = Vec::new();
    for b in builtin.chain(extra) {
        let keys = b.spec.trim().to_ascii_uppercase();
        if keys.is_empty() || taken.contains(&keys) {
            continue;
        }
        taken.push(keys);
        out.push(b);
    }
    out
}

/// Start keeping the compositor's shortcuts in step with the config.
pub fn spawn(daemon: Daemon) {
    sync(&daemon.config.read().unwrap());
    if crate::hypr::running() {
        return; // binds live in the compositor; nothing to listen for
    }
    std::thread::Builder::new()
        .name("sc-hotkeys".into())
        .spawn(move || {
            if let Err(e) = pollster::block_on(portal_loop(daemon)) {
                tracing::warn!(
                    error = %e,
                    "no global shortcut support here; bind keys to `sc save`, `sc screenshot` and `sc open` in your compositor"
                );
            }
        })
        .ok();
}

/// Bring the compositor's binds in line with the config (called again on every
/// config reload).
pub fn sync(cfg: &Config) {
    if !crate::hypr::running() {
        return;
    }
    let mut binds = Vec::new();
    for b in bindings(&cfg.hotkeys) {
        let Some(s) = Shortcut::parse(&b.spec) else {
            tracing::warn!(
                shortcut = b.spec,
                what = b.id,
                "unrecognized shortcut; skipping"
            );
            crate::lin::notify(
                "SimpleClip",
                &format!(
                    "\"{}\" isn't a valid shortcut for \"{}\". Fix it in Settings.",
                    b.spec, b.label
                ),
            );
            continue;
        };
        binds.push(crate::hypr::Bind {
            mods: s.hypr_mods(),
            keysym: sc_core::keys::keysym(&s.key).unwrap_or(s.key.clone()),
            command: b.command,
        });
    }
    crate::hypr::sync(binds, cfg.general.autostart);
}

// ------------------------------------------------------------- portal --

async fn portal_loop(daemon: Daemon) -> Result<(), ashpd::Error> {
    use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
    let proxy = GlobalShortcuts::new().await?;
    let session = proxy.create_session(Default::default()).await?;
    let mut bound = daemon.config.read().unwrap().hotkeys.clone();
    let bind = |hk: &HotkeySettings| {
        bindings(hk)
            .into_iter()
            .map(|b| {
                let trigger = Shortcut::parse(&b.spec).map(|s| s.portal_trigger());
                NewShortcut::new(b.id, b.label).preferred_trigger(trigger.as_deref())
            })
            .collect::<Vec<_>>()
    };
    proxy
        .bind_shortcuts(&session, &bind(&bound), None, Default::default())
        .await?;
    tracing::info!("global shortcuts registered through the portal");
    let mut activated = proxy.receive_activated().await?;
    loop {
        let tick = async_io::Timer::after(Duration::from_secs(1));
        futures_util::pin_mut!(tick);
        match futures_util::future::select(activated.next(), tick).await {
            futures_util::future::Either::Left((Some(a), _)) => {
                let d = daemon.clone();
                let id = a.shortcut_id().to_string();
                std::thread::spawn(move || crate::actions::run(&d, &id));
            }
            futures_util::future::Either::Left((None, _)) => return Ok(()),
            futures_util::future::Either::Right(_) => {
                let now = daemon.config.read().unwrap().hotkeys.clone();
                if now != bound {
                    bound = now;
                    proxy
                        .bind_shortcuts(&session, &bind(&bound), None, Default::default())
                        .await?;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_core::config::{ExtraHotkey, HotkeyAction};

    fn settings() -> HotkeySettings {
        HotkeySettings {
            save: "Alt+F10".into(),
            screenshot: "".into(),
            open: "Alt+F8".into(),
            extra: vec![
                ExtraHotkey {
                    keys: "Ctrl+F1".into(),
                    action: HotkeyAction::SaveLast,
                    secs: 120,
                },
                // Taken already: skipped.
                ExtraHotkey {
                    keys: "alt+f10".into(),
                    action: HotkeyAction::Screenshot,
                    secs: 30,
                },
                ExtraHotkey {
                    keys: "Ctrl+F2".into(),
                    action: HotkeyAction::TogglePause,
                    secs: 30,
                },
            ],
        }
    }

    #[test]
    fn built_in_and_own_shortcuts_are_all_bound() {
        let ids: Vec<String> = bindings(&settings()).into_iter().map(|b| b.id).collect();
        assert_eq!(ids, ["save", "open", "extra-0", "extra-2"]);
    }

    #[test]
    fn own_shortcuts_run_through_sc() {
        let b = bindings(&settings());
        assert_eq!(b[2].command, "shortcut 0");
        assert_eq!(b[3].command, "shortcut 2");
        assert!(
            b[2].label.contains("2 min") || b[2].label.contains("120"),
            "{}",
            b[2].label
        );
    }
}
