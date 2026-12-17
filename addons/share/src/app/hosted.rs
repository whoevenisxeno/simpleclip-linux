//! The window as a page inside SimpleClip (docs/ADDONS.md, "A page of your
//! own"). On Windows the window moves into SimpleClip's. Linux desktops do
//! not let one program's window into another's, so SimpleClip shows pages as
//! windows of their own and never passes `--host`. What stays is the badge and
//! the requests, written where SimpleClip reads them.

use crate::{data, safe};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub const TITLE: &str = "SimpleClip - Clip sharing";
/// Where a hosted window would wait off screen. Unused on Linux.
pub const AWAY: i32 = -32000;
const REPORT_EVERY: Duration = Duration::from_secs(2);

/// Whether the process `pid` still runs.
fn alive(pid: isize) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

/// If SimpleClip vanishes without closing us, an opened router port must not
/// stay behind.
fn watch(parent: isize) {
    std::thread::spawn(move || {
        while alive(parent) {
            std::thread::sleep(Duration::from_secs(1));
        }
        std::thread::sleep(Duration::from_secs(6));
        if let Some(port) = data::load().mapped_port {
            if crate::net::close_router(port).is_ok() {
                let mut settings = data::load();
                settings.mapped_port = None;
                let _ = data::save(&settings);
            }
        }
        std::process::exit(0);
    });
}

pub struct Host {
    folder: PathBuf,
    reported: Option<(Instant, String)>,
}

impl Host {
    /// `parent` is SimpleClip's process id.
    pub fn new(parent: isize) -> Self {
        watch(parent);
        let folder = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(PathBuf::from))
            .unwrap_or_else(data::dir);
        Self {
            folder,
            reported: None,
        }
    }

    pub fn step(&mut self, _ctx: &egui::Context) {}

    /// Whether typing goes to the page: the window's own focus decides.
    pub fn has_keyboard(&self) -> Option<bool> {
        None
    }

    /// A window of its own is in sight whenever it is open.
    pub fn on_screen(&self) -> bool {
        true
    }

    /// Writes the badge SimpleClip shows beside the sidebar entry.
    pub fn report(&mut self, badge: &str) {
        let same = self
            .reported
            .as_ref()
            .is_some_and(|(at, last)| last == badge && at.elapsed() < REPORT_EVERY);
        if same {
            return;
        }
        self.reported = Some((Instant::now(), badge.to_string()));
        let updated = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let text = serde_json::json!({ "line": badge, "updated": updated }).to_string();
        let tmp = self.folder.join("status.json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(tmp, self.folder.join("status.json"));
        }
    }

    pub fn ask(&self, request: serde_json::Value) {
        let folder = self.folder.join("host");
        let name = format!("{:016x}", safe::random_u64());
        let tmp = folder.join(format!("{name}.tmp"));
        if std::fs::create_dir_all(&folder).is_ok()
            && std::fs::write(&tmp, request.to_string()).is_ok()
        {
            let _ = std::fs::rename(tmp, folder.join(format!("{name}.json")));
        }
    }

    pub fn toast(&self, text: &str, warn: bool) {
        self.ask(serde_json::json!({ "do": "toast", "text": text, "warn": warn }));
    }
}
