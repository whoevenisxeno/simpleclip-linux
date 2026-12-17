//! The desktop's own ways to open, show and copy a file, the same as
//! SimpleClip uses.

use std::path::Path;

pub fn open_path(path: &Path) {
    let _ = std::process::Command::new("xdg-open")
        .arg(path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

pub fn copy_file(path: &Path) -> Result<(), String> {
    let abs = std::path::absolute(path).map_err(|e| e.to_string())?;
    let uri = format!("file://{}", percent_encode(&abs.to_string_lossy()));
    // The two formats file managers put on the clipboard: a URI list, and the
    // GNOME/KDE "copied files" form that says it is a copy, not a cut.
    let list = format!("{uri}\r\n").into_bytes();
    let gnome = format!("copy\n{uri}").into_bytes();
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        use wl_clipboard_rs::copy::{MimeSource, MimeType, Options, Source};
        let sources = vec![
            MimeSource {
                source: Source::Bytes(list.into()),
                mime_type: MimeType::Specific("text/uri-list".into()),
            },
            MimeSource {
                source: Source::Bytes(gnome.into()),
                mime_type: MimeType::Specific("x-special/gnome-copied-files".into()),
            },
        ];
        return Options::new()
            .copy_multi(sources)
            .map_err(|e| format!("couldn’t copy the file: {e}"));
    }
    // X11: xclip can only offer one format per call; the URI list is the one
    // that pastes as a file nearly everywhere.
    let mut child = std::process::Command::new("xclip")
        .args(["-selection", "clipboard", "-t", "text/uri-list"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| "copying files needs wl-clipboard (Wayland) or xclip (X11)".to_string())?;
    use std::io::Write;
    child
        .stdin
        .take()
        .ok_or("couldn’t reach the clipboard")?
        .write_all(&list)
        .map_err(|e| format!("couldn’t copy the file: {e}"))
}

/// A path as it goes in a `file://` URI: everything but the plain characters escaped.
fn percent_encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Open the folder with the file selected, in file managers that can do that
/// (through the standard FileManager1 service); otherwise just the folder.
pub fn reveal(path: &Path) {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let uri = format!("file://{}", percent_encode(&abs.to_string_lossy()));
    let shown = std::process::Command::new("dbus-send")
        .args([
            "--session",
            "--print-reply",
            "--dest=org.freedesktop.FileManager1",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
        ])
        .arg(format!("array:string:{uri}"))
        .arg("string:")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !shown {
        if let Some(parent) = path.parent() {
            open_path(parent);
        }
    }
}
