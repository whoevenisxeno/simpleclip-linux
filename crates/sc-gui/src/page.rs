//! Add-on pages. An add-on with a "sidebar" button gets an entry under Clips.
//! On Windows its page is the add-on's window placed inside ours; Wayland does
//! not let one program put its window inside another's, so on Linux the page
//! is the add-on's own window. The sidebar entry opens it (or brings it up
//! again), and our page area says where it is. The add-on's code stays in its
//! own process: nothing here knows what the page does.

use crate::addon::{self, Home};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Where the page would go, in physical pixels inside our window. Unused on
/// Linux, kept so the callers read the same as on Windows.
pub type Spot = [i32; 4];

/// A second press of the entry within this time does not start it again.
const REOPEN_AFTER: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq)]
pub enum PageState {
    /// The page is open in the add-on's own window.
    Elsewhere,
    Failed(String),
}

#[derive(Default)]
pub struct Pages {
    /// The add-on whose window was opened, and when.
    opened: Option<(String, Instant)>,
    failed: Option<(String, String)>,
}

impl Pages {
    /// The add-on whose page was opened, if any.
    pub fn running(&self) -> Option<&str> {
        self.opened.as_ref().map(|(a, _)| a.as_str())
    }

    pub fn retry(&mut self) {
        self.failed = None;
        self.opened = None;
    }

    /// Open the add-on's window (or bring it up again): its page button, run
    /// the ordinary way, opens the window or hands over to the one that is open.
    fn open(&mut self, h: &Home, context: &addon::Context) -> Result<(), String> {
        let args = addon::button_args(&h.button.id, None, &context.clips, &[]);
        let mut cmd = Command::new(&h.exe);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(dir) = h.exe.parent() {
            cmd.current_dir(dir);
        }
        if let Some(dir) = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|p| p.to_path_buf()))
        {
            cmd.env("PATH", addon::path_with(&dir, std::env::var_os("PATH")));
        }
        context.apply(&mut cmd);
        let mut child = cmd.spawn().map_err(|_| "The add-on could not start")?;
        // The button answers and exits; reap it so it does not linger.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        self.opened = Some((h.addon.clone(), Instant::now()));
        Ok(())
    }

    /// Called every frame the page is on screen.
    pub fn show(&mut self, h: &Home, _spot: Spot, context: &addon::Context) -> PageState {
        if let Some((addon, why)) = &self.failed {
            if addon == &h.addon {
                return PageState::Failed(why.clone());
            }
            self.failed = None;
        }
        if self.running().is_some_and(|a| a != h.addon) {
            self.opened = None;
        }
        if self.opened.is_none() {
            if let Err(why) = self.open(h, context) {
                self.failed = Some((h.addon.clone(), why.clone()));
                return PageState::Failed(why);
            }
        }
        PageState::Elsewhere
    }

    /// Bring the add-on's window up again (the "Show it" button).
    pub fn raise(&mut self, h: &Home, context: &addon::Context) {
        let recent = self
            .opened
            .as_ref()
            .is_some_and(|(a, t)| a == &h.addon && t.elapsed() < REOPEN_AFTER);
        if !recent {
            if let Err(why) = self.open(h, context) {
                self.failed = Some((h.addon.clone(), why));
            }
        }
    }

    /// Nothing to put away: the add-on's window is its own.
    pub fn hide(&mut self) {}

    /// Forget the page. The add-on's window belongs to the add-on, which closes
    /// it itself (an add-on being updated or removed is told to finish).
    pub fn close(&mut self) {
        self.opened = None;
    }
}
