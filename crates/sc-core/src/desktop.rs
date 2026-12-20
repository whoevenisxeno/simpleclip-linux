//! Which desktop SimpleClip is running in. Capture, shortcuts, the save card,
//! the tray and game detection all pick their best method from this.

/// The compositor or window manager, as far as it matters to SimpleClip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Desktop {
    Hyprland,
    Niri,
    Sway,
    Kde,
    Gnome,
    Cosmic,
    /// Another wlroots or smithay compositor (river, Wayfire, labwc, ...).
    OtherWayland,
    /// Any X11 window manager or desktop (i3, Openbox, XFCE, Cinnamon, ...).
    X11,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub desktop: Desktop,
    pub wayland: bool,
    /// `XDG_CURRENT_DESKTOP`, for the log and the debug report.
    pub name: String,
    /// There is an X server (XWayland, on a Wayland desktop) to ask.
    pub x11_games: bool,
}

fn var(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

impl Session {
    pub fn detect() -> Self {
        Self::from_env(&var)
    }

    pub fn from_env(get: &dyn Fn(&str) -> Option<String>) -> Self {
        let current = get("XDG_CURRENT_DESKTOP")
            .or_else(|| get("XDG_SESSION_DESKTOP"))
            .or_else(|| get("DESKTOP_SESSION"))
            .unwrap_or_default();
        let upper = current.to_ascii_uppercase();
        let has = |s: &str| upper.split(':').any(|p| p == s);
        let wayland = get("WAYLAND_DISPLAY").is_some()
            || get("XDG_SESSION_TYPE").as_deref() == Some("wayland");
        let desktop = if get("HYPRLAND_INSTANCE_SIGNATURE").is_some() || has("HYPRLAND") {
            Desktop::Hyprland
        } else if get("NIRI_SOCKET").is_some() || has("NIRI") {
            Desktop::Niri
        } else if get("SWAYSOCK").is_some() || has("SWAY") {
            Desktop::Sway
        } else if has("KDE") {
            if wayland {
                Desktop::Kde
            } else {
                Desktop::X11
            }
        } else if has("GNOME") || has("UBUNTU") || (has("POP") && !has("COSMIC")) {
            if wayland {
                Desktop::Gnome
            } else {
                Desktop::X11
            }
        } else if has("COSMIC") {
            Desktop::Cosmic
        } else if wayland {
            Desktop::OtherWayland
        } else if get("DISPLAY").is_some() {
            Desktop::X11
        } else {
            Desktop::Unknown
        };
        Self {
            desktop,
            wayland,
            name: if current.is_empty() {
                format!("{desktop:?}")
            } else {
                current
            },
            x11_games: get("DISPLAY").is_some(),
        }
    }

    /// Whether the compositor implements `wlr-layer-shell` (overlays such as
    /// the save card). Everything but GNOME does.
    pub fn has_layer_shell(&self) -> bool {
        self.wayland && self.desktop != Desktop::Gnome
    }

    /// Whether SimpleClip can ask which window is in front, which naming clips
    /// after the game, the Discord status and "record only while a game is
    /// open" all need.
    pub fn sees_front_window(&self) -> bool {
        self.x11_games || self.sees_every_window()
    }

    /// Whether native Wayland windows are seen too. Elsewhere (GNOME, COSMIC)
    /// only programs running through XWayland are, which is most games.
    pub fn sees_every_window(&self) -> bool {
        matches!(
            self.desktop,
            Desktop::Hyprland | Desktop::Sway | Desktop::Niri | Desktop::Kde | Desktop::X11
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(vars: &[(&str, &str)]) -> Session {
        let map: std::collections::HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Session::from_env(&move |k| map.get(k).cloned())
    }

    #[test]
    fn desktops_are_told_apart() {
        let w = ("WAYLAND_DISPLAY", "wayland-1");
        assert_eq!(
            with(&[w, ("HYPRLAND_INSTANCE_SIGNATURE", "x")]).desktop,
            Desktop::Hyprland
        );
        assert_eq!(with(&[w, ("NIRI_SOCKET", "/run/n")]).desktop, Desktop::Niri);
        assert_eq!(
            with(&[w, ("XDG_CURRENT_DESKTOP", "KDE")]).desktop,
            Desktop::Kde
        );
        assert_eq!(
            with(&[w, ("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")]).desktop,
            Desktop::Gnome
        );
        assert_eq!(
            with(&[("DISPLAY", ":0"), ("XDG_CURRENT_DESKTOP", "KDE")]).desktop,
            Desktop::X11
        );
        assert_eq!(
            with(&[("DISPLAY", ":0"), ("XDG_CURRENT_DESKTOP", "i3")]).desktop,
            Desktop::X11
        );
        assert_eq!(
            with(&[w, ("XDG_CURRENT_DESKTOP", "river")]).desktop,
            Desktop::OtherWayland
        );
        assert!(!with(&[w, ("XDG_CURRENT_DESKTOP", "GNOME")]).has_layer_shell());
        assert!(with(&[w, ("NIRI_SOCKET", "x")]).has_layer_shell());
    }

    #[test]
    fn who_says_what_is_in_front() {
        let w = ("WAYLAND_DISPLAY", "wayland-1");
        assert!(with(&[w, ("HYPRLAND_INSTANCE_SIGNATURE", "x")]).sees_front_window());
        assert!(with(&[w, ("SWAYSOCK", "/run/s")]).sees_front_window());
        assert!(with(&[w, ("XDG_CURRENT_DESKTOP", "KDE")]).sees_every_window());
        assert!(with(&[("DISPLAY", ":0")]).sees_every_window());
        // GNOME shows only what runs through XWayland.
        let gnome = with(&[w, ("DISPLAY", ":0"), ("XDG_CURRENT_DESKTOP", "GNOME")]);
        assert!(gnome.sees_front_window() && !gnome.sees_every_window());
        assert!(!with(&[w, ("XDG_CURRENT_DESKTOP", "GNOME")]).sees_front_window());
    }
}
