//! Facts worth having in a log when a game and the capture disagree: the
//! graphics cards with their drivers, the screens on them, and the session.

use std::path::Path;

fn read(p: &Path) -> Option<String> {
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
}

fn hex(p: &Path) -> u32 {
    read(p)
        .and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok())
        .unwrap_or(0)
}

fn vendor_name(id: u32) -> &'static str {
    match id {
        0x1002 => "AMD",
        0x10de => "NVIDIA",
        0x8086 => "Intel",
        0x1af4 => "virtio",
        0x15ad => "VMware",
        _ => "other",
    }
}

/// The card's marketing name from `lspci`, when it is installed.
fn lspci_name(slot: &str) -> Option<String> {
    let out = std::process::Command::new("lspci")
        .args(["-s", slot])
        .output()
        .ok()?;
    let line = String::from_utf8_lossy(&out.stdout);
    let name = line.split_once(": ")?.1.trim().to_string();
    (!name.is_empty()).then_some(name)
}

fn driver_version(driver: &str) -> Option<String> {
    if driver == "nvidia" {
        let v = read(Path::new("/proc/driver/nvidia/version"))?;
        return v
            .split_whitespace()
            .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()) && w.contains('.'))
            .map(str::to_string);
    }
    read(&Path::new("/sys/module").join(driver).join("version"))
}

/// One line for each graphics card and each connected screen on it, then one
/// for the kernel and the session.
pub fn graphics(monitor_id: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let Ok(dir) = std::fs::read_dir("/sys/class/drm") else {
        return vec!["graphics: /sys/class/drm is not readable".into()];
    };
    let mut entries: Vec<_> = dir.flatten().map(|e| e.file_name()).collect();
    entries.sort();
    let names: Vec<String> = entries
        .iter()
        .map(|n| n.to_string_lossy().into_owned())
        .collect();
    for card in names
        .iter()
        .filter(|n| n.starts_with("card") && !n.contains('-'))
    {
        let dev = Path::new("/sys/class/drm").join(card).join("device");
        let vendor = hex(&dev.join("vendor"));
        let device = hex(&dev.join("device"));
        let driver = std::fs::read_link(dev.join("driver"))
            .ok()
            .and_then(|p| p.file_name().map(|f| f.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "none".into());
        let slot = std::fs::canonicalize(&dev)
            .ok()
            .and_then(|p| p.file_name().map(|f| f.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let name = lspci_name(&slot).unwrap_or_else(|| vendor_name(vendor).to_string());
        let version = driver_version(&driver).unwrap_or_else(|| "built in".into());
        lines.push(format!(
            "{card}: {name} vendor={vendor:#06x} device={device:#06x} driver={driver} {version}"
        ));
        for out in names.iter().filter(|n| n.starts_with(&format!("{card}-"))) {
            let base = Path::new("/sys/class/drm").join(out);
            if read(&base.join("status")).as_deref() != Some("connected") {
                continue;
            }
            let mode = read(&base.join("modes"))
                .and_then(|m| m.lines().next().map(str::to_string))
                .unwrap_or_else(|| "?".into());
            lines.push(format!(
                "  screen {}: {mode}",
                out.trim_start_matches(&format!("{card}-"))
            ));
        }
    }
    if lines.is_empty() {
        lines.push("graphics: no cards found".into());
    }
    let kernel = read(Path::new("/proc/sys/kernel/osrelease")).unwrap_or_default();
    let session = sc_core::desktop::Session::detect();
    lines.push(format!(
        "kernel {kernel}, desktop {} ({:?}, {}), capture {}",
        session.name,
        session.desktop,
        if session.wayland { "Wayland" } else { "X11" },
        crate::Backend::choose(monitor_id).label()
    ));
    lines
}

/// The distribution's own name, from os-release.
pub fn os_name() -> String {
    let text = read(Path::new("/etc/os-release"))
        .or_else(|| read(Path::new("/usr/lib/os-release")))
        .unwrap_or_default();
    text.lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
        .map(|v| v.trim_matches('"').to_string())
        .unwrap_or_else(|| "Linux".into())
}
