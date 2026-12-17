use sc_share::app::{self, inbox};
use sc_share::{data, net};
use std::path::PathBuf;

fn start_window() -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    // Rust opens files close-on-exec and the window gets no pipes of ours, so
    // SimpleClip's read of our answer ends when we do.
    data::make_dir()?;
    Command::new(std::env::current_exe()?)
        .current_dir(data::dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

/// With `hosted`, SimpleClip shows the page itself, so no window is started.
fn button(request: inbox::Request, hosted: bool) {
    let what = if request.picked.is_empty() {
        "Opening Clip sharing"
    } else {
        "Choose where to send it in Clip sharing"
    };
    let done = inbox::post(&request).and_then(|()| {
        if hosted || inbox::window_open() {
            Ok(())
        } else {
            start_window().map_err(|e| e.to_string())
        }
    });
    let answer = match done {
        // Hosted, the page opens right there, so no message is needed.
        Ok(()) if hosted => serde_json::json!({}),
        Ok(()) => serde_json::json!({ "toast": what }),
        Err(e) => serde_json::json!({ "error": format!("Clip sharing couldn't open: {e}") }),
    };
    println!("{answer}");
}

/// SimpleClip asks this after a clip is edited: is there a vault to offer?
fn offer() {
    let settings = data::load();
    let connected = settings.terms >= data::TERMS && settings.vault.is_some();
    let answer = if connected {
        serde_json::json!({ "offer": true })
    } else {
        serde_json::json!({})
    };
    println!("{answer}");
}

/// SimpleClip calls this before deleting the add-on.
fn uninstall() {
    if let Some(port) = data::load().mapped_port {
        let _ = net::close_router(port);
    }
    let _ = data::wipe();
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let mut request = inbox::Request::default();
    let (mut parent, mut hosted, mut ask) = (None, false, false);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--uninstall") => return uninstall(),
            Some("--button") => {
                request.action = args
                    .next()
                    .and_then(|a| a.into_string().ok())
                    .unwrap_or_default()
            }
            Some("--clip") => request.picked.extend(args.next().map(PathBuf::from)),
            Some("--clips" | "--also") => request.clips.extend(args.next().map(PathBuf::from)),
            // SimpleClip 7.7.0 and later: show ourselves inside its window.
            // Windows only: a page inside SimpleClip's window. Linux shows
            // pages as windows of their own, so it is never passed.
            Some("--host") => parent = args.next().and_then(|a| a.to_str()?.parse::<isize>().ok()),
            Some("--hosted") => hosted = true,
            Some("--ask") => ask = true,
            Some("--set") => {
                args.next();
            }
            _ => {}
        }
    }
    if ask {
        return offer();
    }
    if parent.is_none() && !request.action.is_empty() {
        return button(request, hosted);
    }
    if let Err(e) = app::run(parent) {
        // A page reports a failure by stopping; SimpleClip says so.
        if parent.is_some() {
            std::process::exit(1);
        }
        rfd::MessageDialog::new()
            .set_title("Clip sharing")
            .set_description(format!("Clip sharing couldn't start: {e}"))
            .show();
    }
}
