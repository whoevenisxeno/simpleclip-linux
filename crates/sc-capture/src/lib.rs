//! Screen and audio capture on Linux.
//!
//! Video comes from one of three backends, picked by the session:
//! - wlr-screencopy (Hyprland, sway, niri and the like): one screen straight
//!   from the compositor, picked in the app. No dialog.
//! - Wayland (any compositor with a ScreenCast portal: Hyprland, niri, Sway,
//!   KDE Plasma, GNOME, COSMIC, ...): the xdg-desktop-portal ScreenCast session
//!   plus a PipeWire stream. The screen is chosen in the portal's dialog once
//!   and remembered with a restore token.
//! - X11 (any window manager): the X server's MIT-SHM extension, reading the
//!   chosen monitor directly. No dialog.
//!
//! Desktop sound and the microphone are PipeWire streams. Video, desktop sound
//! and microphone are stamped against one shared `Instant` epoch so they line
//! up in the replay buffer.

mod audio;
pub mod diag;
mod monitors;
mod portal;
mod screencopy;
mod stream;
mod x11;

pub use dma::read as read_dma;
mod dma;

pub use monitors::{list_audio_devices, list_monitors};
pub use portal::forget_token as forget_screen;
pub use screencopy::{available as picks_screens, picture as screen_picture};
pub use x11::{active_window, ActiveWindow};

use sc_core::audio::{AudioBuffer, AudioRole};
use sc_core::capture::{DmaFrame, FramePool, PixelFormat, VideoFrame};
use sc_core::time::Timestamp;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("portal: {0}")]
    Portal(String),
    #[error("pipewire: {0}")]
    Pipewire(String),
    #[error("x11: {0}")]
    X11(String),
    #[error("capture ended before a format was negotiated")]
    NoFormat,
    #[error("this screen can't be recorded directly")]
    Unsuited,
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone)]
pub struct Options {
    /// Which monitor to record. Empty for the first one, or on Wayland the
    /// one picked in the share dialog, if that was used.
    pub monitor_id: String,
    pub show_cursor: bool,
    /// Windows only (duplicating the screen for exclusive full screen games).
    /// Wayland and X11 have no exclusive full screen to work around.
    pub fullscreen_fallback: Option<bool>,
    pub fps: u32,
    pub desktop_audio: bool,
    pub audio_device: String,
    pub mic_enabled: bool,
    pub mic_device: String,
    /// Ask the compositor for DMA-BUFs, which stay on the graphics card. Only
    /// worth it when the encoder can read them (VA-API).
    pub dmabuf: bool,
}

/// Where the video comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Portal,
    Screencopy,
    X11,
}

impl Backend {
    /// The backend for this session. `SC_CAPTURE=portal|x11` overrides it.
    pub fn detect() -> Self {
        match std::env::var("SC_CAPTURE").as_deref() {
            Ok("x11") => return Self::X11,
            Ok("portal") => return Self::Portal,
            Ok("screencopy") => return Self::Screencopy,
            _ => {}
        }
        if sc_core::desktop::Session::detect().wayland {
            Self::Portal
        } else if std::env::var_os("DISPLAY").is_some() {
            Self::X11
        } else {
            Self::Portal
        }
    }

    /// The backend for recording `monitor_id`. On Wayland a screen picked in
    /// the app (or the first one) is read directly where the compositor allows
    /// it, so nothing is asked at start-up. The share dialog is only used when
    /// it was asked for.
    pub fn choose(monitor_id: &str) -> Self {
        match Self::detect() {
            Self::Portal
                if std::env::var_os("SC_CAPTURE").is_none()
                    && (!monitor_id.is_empty() || !portal::dialog_chosen())
                    && picks_screens() =>
            {
                Self::Screencopy
            }
            other => other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Screencopy => "wlr-screencopy",
            Self::Portal => "ScreenCast portal + PipeWire",
            Self::X11 => "X11 MIT-SHM",
        }
    }
}

/// The newest picture from the screen. The backend writes it, the pacer reads
/// it at the recording rate. `serial` goes up with every new picture, so a
/// still screen can be told apart from a moving one.
#[derive(Default)]
pub(crate) struct Slot {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub has_frame: bool,
    pub serial: u64,
    /// Set instead of `data` when the picture is a DMA-BUF.
    pub dma: Option<Arc<DmaFrame>>,
}

/// A running capture. Dropping it stops video and audio and joins the threads.
pub struct CaptureHandle {
    pub width: u32,
    pub height: u32,
    pub backend: Backend,
    fps: u32,
    epoch: Instant,
    stop: Arc<AtomicBool>,
    slot: Arc<Mutex<Slot>>,
    video_stop: Option<pipewire::channel::Sender<()>>,
    video_thread: Option<JoinHandle<()>>,
    pacer: Option<JoinHandle<()>>,
    audio_stops: Vec<pipewire::channel::Sender<()>>,
    audio_threads: Vec<JoinHandle<()>>,
}

impl CaptureHandle {
    /// Sends frames in ordinary memory at the recording rate.
    pub fn feed_memory(&mut self, frames: crossbeam_channel::Sender<VideoFrame>) -> Result<()> {
        let (slot, stop) = (self.slot.clone(), self.stop.clone());
        let (epoch, fps, width, height) = (self.epoch, self.fps, self.width, self.height);
        self.pacer = Some(
            std::thread::Builder::new()
                .name("sc-capture-pacer".into())
                .spawn(move || pace_memory(slot, frames, stop, epoch, fps, width, height))
                .map_err(|e| Error::Other(e.to_string()))?,
        );
        Ok(())
    }

    /// The newest picture, for a screenshot or a game check.
    pub fn latest_frame(&self) -> Option<VideoFrame> {
        let s = self.slot.lock().unwrap();
        if !s.has_frame {
            return None;
        }
        let (width, height) = (s.width & !1, s.height & !1);
        let (data, stride) = match &s.dma {
            Some(d) => {
                let d = d.clone();
                drop(s);
                (dma::read(&d)?, d.width * 4)
            }
            None => (
                s.data.get(..(s.stride * height) as usize)?.to_vec(),
                s.stride,
            ),
        };
        Some(VideoFrame {
            width,
            height,
            stride,
            format: PixelFormat::Bgra8,
            timestamp: Timestamp::from_nanos(0),
            data: data.into(),
            dma: None,
        })
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(s) = &self.video_stop {
            let _ = s.send(());
        }
        for s in &self.audio_stops {
            let _ = s.send(());
        }
        if let Some(t) = self.pacer.take() {
            let _ = t.join();
        }
        if let Some(t) = self.video_thread.take() {
            let _ = t.join();
        }
        for t in self.audio_threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// Start capturing and send frames in memory to `frames`.
pub fn start(
    frames: crossbeam_channel::Sender<VideoFrame>,
    audio: Option<crossbeam_channel::Sender<AudioBuffer>>,
    opts: &Options,
) -> Result<CaptureHandle> {
    let mut handle = start_idle(audio, opts)?;
    handle.feed_memory(frames)?;
    Ok(handle)
}

/// Starts capturing without choosing yet where the frames go. With the portal
/// this pops the share dialog the first time (afterwards the remembered choice
/// is reused). Blocks until the first frame fixes the picture size.
pub fn start_idle(
    audio: Option<crossbeam_channel::Sender<AudioBuffer>>,
    opts: &Options,
) -> Result<CaptureHandle> {
    let backend = Backend::choose(&opts.monitor_id);
    match start_with(backend, audio.clone(), opts) {
        // The compositor can't hand this screen over directly (it is rotated,
        // or in HDR): the share dialog can.
        Err(Error::Unsuited) => start_with(Backend::Portal, audio, opts),
        r => r,
    }
}

fn start_with(
    backend: Backend,
    audio: Option<crossbeam_channel::Sender<AudioBuffer>>,
    opts: &Options,
) -> Result<CaptureHandle> {
    let slot = Arc::new(Mutex::new(Slot::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = crossbeam_channel::bounded::<()>(1);

    let (video_stop, video_thread) = match backend {
        Backend::Portal => {
            let (stop_tx, stop_rx) = pipewire::channel::channel::<()>();
            let (slot, show_cursor, offer_dmabuf) = (slot.clone(), opts.show_cursor, opts.dmabuf);
            let t = std::thread::Builder::new()
                .name("sc-capture-video".into())
                .spawn(move || {
                    if let Err(e) = pollster::block_on(portal::run(
                        slot,
                        ready_tx,
                        stop_rx,
                        show_cursor,
                        offer_dmabuf,
                    )) {
                        tracing::error!(error = %e, "video capture ended with error");
                    }
                })
                .map_err(|e| Error::Other(e.to_string()))?;
            (Some(stop_tx), t)
        }
        Backend::Screencopy => {
            let (slot, stop) = (slot.clone(), stop.clone());
            let want = screencopy::Wanted {
                id: opts.monitor_id.clone(),
                cursor: opts.show_cursor,
                fps: opts.fps.clamp(1, 240),
                dmabuf: opts.dmabuf,
            };
            let t = std::thread::Builder::new()
                .name("sc-capture-video".into())
                .spawn(move || {
                    if let Err(e) = screencopy::run(want, slot, ready_tx, stop) {
                        tracing::warn!(error = %e, "direct screen capture ended");
                    }
                })
                .map_err(|e| Error::Other(e.to_string()))?;
            (None, t)
        }
        Backend::X11 => {
            let (slot, stop) = (slot.clone(), stop.clone());
            let x = x11::Grabber::open(&opts.monitor_id, opts.show_cursor)?;
            let fps = opts.fps.clamp(1, 240);
            let t = std::thread::Builder::new()
                .name("sc-capture-video".into())
                .spawn(move || {
                    if let Err(e) = x.run(slot, ready_tx, stop, fps) {
                        tracing::error!(error = %e, "video capture ended with error");
                    }
                })
                .map_err(|e| Error::Other(e.to_string()))?;
            (None, t)
        }
    };
    let fail = |video_stop: &Option<pipewire::channel::Sender<()>>, t: JoinHandle<()>| {
        stop.store(true, Ordering::Relaxed);
        if let Some(s) = video_stop {
            let _ = s.send(());
        }
        let _ = t.join();
    };

    // The portal dialog waits for a person, so allow for that.
    let patience = match backend {
        Backend::Portal => 120,
        // A screen that is asleep sends nothing; the caller tries again.
        _ => 10,
    };
    if let Err(e) = ready_rx.recv_timeout(Duration::from_secs(patience)) {
        fail(&video_stop, video_thread);
        return Err(match (backend, e) {
            (Backend::Screencopy, crossbeam_channel::RecvTimeoutError::Disconnected) => {
                Error::Unsuited
            }
            _ => Error::NoFormat,
        });
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    let (width, height) = loop {
        {
            let s = slot.lock().unwrap();
            if s.has_frame {
                break (s.width & !1, s.height & !1);
            }
        }
        if Instant::now() > deadline {
            fail(&video_stop, video_thread);
            return Err(Error::NoFormat);
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    tracing::info!(backend = backend.label(), width, height, "capture started");

    let epoch = Instant::now();
    let mut audio_stops = Vec::new();
    let mut audio_threads = Vec::new();
    if let Some(tx) = audio {
        let mut sources = Vec::new();
        if opts.desktop_audio {
            sources.push((AudioRole::Desktop, opts.audio_device.clone()));
        }
        if opts.mic_enabled {
            sources.push((AudioRole::Microphone, opts.mic_device.clone()));
        }
        for (role, device) in sources {
            let (stop_tx, stop_rx) = pipewire::channel::channel::<()>();
            let tx = tx.clone();
            audio_threads.push(
                std::thread::Builder::new()
                    .name(format!("sc-capture-{role:?}").to_lowercase())
                    .spawn(move || {
                        if let Err(e) = audio::run(tx, epoch, stop_rx, role, &device) {
                            tracing::warn!(error = %e, ?role, "audio capture ended with error");
                        }
                    })
                    .map_err(|e| Error::Other(e.to_string()))?,
            );
            audio_stops.push(stop_tx);
        }
    }

    Ok(CaptureHandle {
        width,
        height,
        backend,
        fps: opts.fps.clamp(1, 240),
        epoch,
        stop,
        slot,
        video_stop,
        video_thread: Some(video_thread),
        pacer: None,
        audio_stops,
        audio_threads,
    })
}

/// Runs `tick` `fps` times a second until told to stop.
fn ticks(stop: &AtomicBool, fps: u32, mut tick: impl FnMut()) {
    let period = Duration::from_nanos(1_000_000_000 / fps as u64);
    let mut next = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        next += period;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else if now - next > period * 4 {
            // Fell far behind (system sleep, debugger): don't burst.
            next = now;
        }
        tick();
    }
}

/// A still screen is only encoded this often.
const STILL_EVERY: Duration = Duration::from_millis(500);

/// Decides whether a tick of the clock has anything worth encoding.
struct Changes {
    seen: u64,
    sent: Option<Instant>,
    still_every: Duration,
}

impl Changes {
    fn new(fps: u32) -> Self {
        Self {
            seen: 0,
            sent: None,
            // Half a period early, so the tick it falls on is not missed.
            still_every: STILL_EVERY
                .saturating_sub(Duration::from_nanos(500_000_000 / u64::from(fps.max(1)))),
        }
    }

    fn due(&mut self, slot: &Mutex<Slot>) -> bool {
        let serial = slot.lock().unwrap().serial;
        self.take(serial, Instant::now())
    }

    fn take(&mut self, serial: u64, now: Instant) -> bool {
        let changed = serial != self.seen;
        let stale = self
            .sent
            .is_none_or(|at| now.duration_since(at) >= self.still_every);
        if changed || stale {
            self.seen = serial;
            self.sent = Some(now);
        }
        changed || stale
    }
}

fn same_size(slot: &Mutex<Slot>, width: u32, height: u32, warned: &mut bool) -> bool {
    let s = slot.lock().unwrap();
    let same = s.width & !1 == width && s.height & !1 == height;
    if !same && !*warned {
        tracing::warn!(
            "capture size changed ({}x{} -> {}x{}); frames paused until restart",
            width,
            height,
            s.width,
            s.height
        );
        *warned = true;
    }
    same
}

fn pace_memory(
    slot: Arc<Mutex<Slot>>,
    tx: crossbeam_channel::Sender<VideoFrame>,
    stop: Arc<AtomicBool>,
    epoch: Instant,
    fps: u32,
    width: u32,
    height: u32,
) {
    let pool = FramePool::new(1);
    let mut warned = false;
    let mut changes = Changes::new(fps);
    let (mut sent, mut dropped, mut report) = (0u32, 0u32, Instant::now());
    ticks(&stop, fps, || {
        if !same_size(&slot, width, height, &mut warned) || !changes.due(&slot) {
            return;
        }
        let frame = {
            let s = slot.lock().unwrap();
            let timestamp = Timestamp::from_nanos(epoch.elapsed().as_nanos() as i64);
            if let Some(dma) = &s.dma {
                VideoFrame {
                    width,
                    height,
                    stride: dma.stride,
                    format: PixelFormat::Bgra8,
                    timestamp,
                    data: Vec::new().into(),
                    dma: Some(dma.clone()),
                }
            } else {
                let Some(data) = s.data.get(..(s.stride * height) as usize) else {
                    return;
                };
                VideoFrame {
                    width,
                    height,
                    stride: s.stride,
                    format: PixelFormat::Bgra8,
                    timestamp,
                    data: pool.copy_of(data),
                    dma: None,
                }
            }
        };
        match tx.try_send(frame) {
            Ok(()) => sent += 1,
            Err(_) => dropped += 1,
        }
        if report.elapsed() >= Duration::from_secs(5) {
            tracing::debug!(sent, dropped, "capture pacer, last 5s");
            (sent, dropped, report) = (0, 0, Instant::now());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_screen_is_sent_twice_a_second_and_a_moving_one_every_tick() {
        let mut c = Changes::new(60);
        let t0 = Instant::now();
        assert!(c.take(1, t0));
        assert!(!c.take(1, t0 + Duration::from_millis(16)));
        assert!(c.take(2, t0 + Duration::from_millis(33)));
        assert!(!c.take(2, t0 + Duration::from_millis(300)));
        assert!(c.take(2, t0 + Duration::from_millis(530)));
    }
}
