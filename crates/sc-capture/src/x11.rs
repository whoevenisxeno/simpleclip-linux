//! Screen capture on X11 sessions: the chosen monitor's part of the root
//! window, read through MIT-SHM (plain `GetImage` when shared memory is not
//! available, as over a forwarded display). The cursor is drawn in from
//! XFixes, since the X server leaves it out of the picture.

use crate::{Error, Result, Slot};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, Window};
use x11rb::rust_connection::RustConnection;

fn xerr(e: impl std::fmt::Display) -> Error {
    Error::X11(e.to_string())
}

/// A rectangle of the root window, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: i16,
    pub y: i16,
    pub width: u16,
    pub height: u16,
}

/// Shared memory the X server writes the picture into.
struct Shm {
    id: i32,
    addr: *mut u8,
    size: usize,
    seg: u32,
}

impl Shm {
    fn new(conn: &RustConnection, size: usize) -> Option<Self> {
        conn.shm_query_version().ok()?.reply().ok()?;
        // SAFETY: plain SysV shared memory calls; the segment is removed as
        // soon as both sides have it attached, so it cannot leak.
        unsafe {
            let id = libc::shmget(libc::IPC_PRIVATE, size, libc::IPC_CREAT | 0o600);
            if id < 0 {
                return None;
            }
            let addr = libc::shmat(id, std::ptr::null(), 0);
            if addr as isize == -1 {
                libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
                return None;
            }
            let seg = conn.generate_id().ok()?;
            let attached = conn
                .shm_attach(seg, id as u32, false)
                .ok()
                .and_then(|c| c.check().ok())
                .is_some();
            libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
            if !attached {
                libc::shmdt(addr);
                return None;
            }
            Some(Self {
                id,
                addr: addr.cast(),
                size,
                seg,
            })
        }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: `addr` maps `size` bytes for as long as `self` lives.
        unsafe { std::slice::from_raw_parts(self.addr, self.size) }
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        // SAFETY: detaching the mapping made in `new`.
        unsafe {
            libc::shmdt(self.addr.cast());
        }
        let _ = self.id;
    }
}

// The mapping is only touched from the capture thread.
unsafe impl Send for Shm {}

pub struct Grabber {
    conn: RustConnection,
    root: Window,
    area: Area,
    cursor: bool,
}

/// The window in front on an X display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveWindow {
    /// Empty when the window has none.
    pub class: String,
    pub pid: Option<u32>,
    pub fullscreen: bool,
}

/// The X window in front. Also works for XWayland, where it is `None` while a
/// native Wayland window has the focus.
pub fn active_window() -> Option<ActiveWindow> {
    use x11rb::protocol::xproto::AtomEnum;
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let atom = |name: &str| {
        Some(
            conn.intern_atom(false, name.as_bytes())
                .ok()?
                .reply()
                .ok()?
                .atom,
        )
    };
    let longs = |window, prop, kind: u32| -> Option<Vec<u32>> {
        let r = conn
            .get_property(false, window, prop, kind, 0, 64)
            .ok()?
            .reply()
            .ok()?;
        let values = r.value32()?.collect();
        Some(values)
    };
    let window = *longs(root, atom("_NET_ACTIVE_WINDOW")?, AtomEnum::WINDOW.into())?.first()?;
    if window == 0 {
        return None;
    }
    let class = conn
        .get_property(false, window, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)
        .ok()?
        .reply()
        .ok()?;
    let class = class_of(&class.value).unwrap_or_default();
    let pid = longs(window, atom("_NET_WM_PID")?, AtomEnum::CARDINAL.into())
        .and_then(|v| v.first().copied())
        .filter(|p| *p > 0);
    let full = atom("_NET_WM_STATE_FULLSCREEN")?;
    let fullscreen = longs(window, atom("_NET_WM_STATE")?, AtomEnum::ATOM.into())
        .is_some_and(|v| v.contains(&full));
    Some(ActiveWindow {
        class,
        pid,
        fullscreen,
    })
}

/// The class half of `WM_CLASS` (`instance\0class\0`).
fn class_of(raw: &[u8]) -> Option<String> {
    raw.split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .take(2)
        .last()
        .map(|c| String::from_utf8_lossy(c).into_owned())
}

/// Monitors as RandR reports them: name (such as `DP-1`), area and primary.
pub fn monitors() -> Result<Vec<(String, Area, bool)>> {
    let (conn, screen) = x11rb::connect(None).map_err(xerr)?;
    let root = conn.setup().roots[screen].root;
    monitors_on(&conn, root)
}

fn monitors_on(conn: &RustConnection, root: Window) -> Result<Vec<(String, Area, bool)>> {
    let reply = conn
        .randr_get_monitors(root, true)
        .map_err(xerr)?
        .reply()
        .map_err(xerr)?;
    let mut out = Vec::new();
    for m in reply.monitors {
        let name = conn
            .get_atom_name(m.name)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.name).into_owned())
            .unwrap_or_default();
        out.push((
            name,
            Area {
                x: m.x,
                y: m.y,
                width: m.width,
                height: m.height,
            },
            m.primary,
        ));
    }
    Ok(out)
}

impl Grabber {
    /// Open the display and find the monitor `id` (its RandR name, or an index),
    /// falling back to the primary monitor and then the whole screen.
    pub fn open(id: &str, cursor: bool) -> Result<Self> {
        let (conn, screen) = x11rb::connect(None).map_err(xerr)?;
        let s = &conn.setup().roots[screen];
        let root = s.root;
        let whole = Area {
            x: 0,
            y: 0,
            width: s.width_in_pixels,
            height: s.height_in_pixels,
        };
        let list = monitors_on(&conn, root).unwrap_or_default();
        let id = id.trim();
        let area = list
            .iter()
            .find(|(n, _, _)| !id.is_empty() && n == id)
            .or_else(|| id.parse::<usize>().ok().and_then(|i| list.get(i)))
            .or_else(|| list.iter().find(|(_, _, p)| *p))
            .or_else(|| list.first())
            .map(|(_, a, _)| *a)
            .unwrap_or(whole);
        if cursor {
            let _ = conn.xfixes_query_version(5, 0).map(|c| c.reply());
        }
        Ok(Self {
            conn,
            root,
            area,
            cursor,
        })
    }

    pub fn run(
        self,
        slot: Arc<Mutex<Slot>>,
        ready: crossbeam_channel::Sender<()>,
        stop: Arc<AtomicBool>,
        fps: u32,
    ) -> Result<()> {
        let Area {
            x,
            y,
            width,
            height,
        } = self.area;
        let (w, h) = (u32::from(width), u32::from(height));
        let size = (w * h * 4) as usize;
        let shm = Shm::new(&self.conn, size);
        tracing::info!(
            x,
            y,
            width = w,
            height = h,
            shm = shm.is_some(),
            "X11 capture started"
        );
        let mut ready = Some(ready);
        let period = Duration::from_nanos(1_000_000_000 / u64::from(fps.max(1)));
        let mut next = Instant::now();
        let mut frame = vec![0u8; size];
        let mut prev: Vec<u8> = Vec::new();
        let mut cursor_at = None;
        while !stop.load(Ordering::Relaxed) {
            let pixels: &[u8] = if let Some(shm) = &shm {
                self.conn
                    .shm_get_image(
                        self.root,
                        x,
                        y,
                        width,
                        height,
                        !0,
                        ImageFormat::Z_PIXMAP.into(),
                        shm.seg,
                        0,
                    )
                    .map_err(xerr)?
                    .reply()
                    .map_err(xerr)?;
                shm.bytes()
            } else {
                let r = self
                    .conn
                    .get_image(ImageFormat::Z_PIXMAP, self.root, x, y, width, height, !0)
                    .map_err(xerr)?
                    .reply()
                    .map_err(xerr)?;
                frame.clear();
                frame.extend_from_slice(&r.data);
                &frame
            };
            let mut changed = prev.as_slice() != pixels;
            if changed {
                prev.clear();
                prev.extend_from_slice(pixels);
            }
            let cursor = if self.cursor {
                self.cursor_image()
            } else {
                None
            };
            let at = cursor.as_ref().map(|c| (c.x, c.y, c.cursor_serial));
            if at != cursor_at {
                cursor_at = at;
                changed = true;
            }
            {
                let mut s = slot.lock().unwrap();
                if changed || !s.has_frame {
                    s.data.clear();
                    s.data.extend_from_slice(pixels);
                    if let Some(c) = &cursor {
                        self.draw_cursor(c, &mut s.data, w, h);
                    }
                    s.serial += 1;
                }
                s.width = w;
                s.height = h;
                s.stride = w * 4;
                s.has_frame = true;
            }
            if let Some(tx) = ready.take() {
                let _ = tx.send(());
            }
            next += period;
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            } else {
                next = now;
            }
        }
        Ok(())
    }

    fn cursor_image(&self) -> Option<x11rb::protocol::xfixes::GetCursorImageReply> {
        self.conn
            .xfixes_get_cursor_image()
            .ok()
            .and_then(|c| c.reply().ok())
    }

    fn draw_cursor(
        &self,
        c: &x11rb::protocol::xfixes::GetCursorImageReply,
        data: &mut [u8],
        w: u32,
        h: u32,
    ) {
        let left = i32::from(c.x) - i32::from(c.xhot) - i32::from(self.area.x);
        let top = i32::from(c.y) - i32::from(c.yhot) - i32::from(self.area.y);
        for cy in 0..i32::from(c.height) {
            let py = top + cy;
            if py < 0 || py >= h as i32 {
                continue;
            }
            for cx in 0..i32::from(c.width) {
                let px = left + cx;
                if px < 0 || px >= w as i32 {
                    continue;
                }
                let argb = c.cursor_image[(cy * i32::from(c.width) + cx) as usize];
                let a = argb >> 24;
                if a == 0 {
                    continue;
                }
                let i = ((py as u32 * w + px as u32) * 4) as usize;
                // XFixes gives premultiplied ARGB.
                for (k, shift) in [(0usize, 0u32), (1, 8), (2, 16)] {
                    let src = (argb >> shift) & 0xff;
                    let dst = u32::from(data[i + k]);
                    data[i + k] = (src + dst * (255 - a) / 255).min(255) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::class_of;

    #[test]
    fn the_class_is_the_second_name() {
        assert_eq!(class_of(b"gl\0GLXgears\0").as_deref(), Some("GLXgears"));
        assert_eq!(class_of(b"only\0").as_deref(), Some("only"));
        assert_eq!(class_of(b""), None);
    }
}
