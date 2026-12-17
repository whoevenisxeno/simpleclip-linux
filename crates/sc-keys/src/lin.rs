//! Keys and mouse buttons on Linux, through X11's XInput2 raw events.
//!
//! Raw events reach any program without special rights. In an X11 session
//! they cover everything; in a Wayland session they cover programs that run
//! through XWayland, which is how Wine and Proton games and most native games
//! run. Reading keys from Wayland programs would need the input group, which
//! needs an administrator, so it is not done.
//!
//! The keys shown on screen, when switched on, are a click-through window
//! above the game.

use crate::parent;
use ab_glyph::FontVec;
use sc_core::store::{self, Manifest};
use sc_keys::draw;
use sc_keys::layout::Board;
use sc_keys::place::{self, Front, Rect};
use sc_keys::preview;
use sc_keys::settings::{self, Settings, Shape};
use sc_keys::tape::{self, Event, Input, State};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

const TICK: Duration = Duration::from_millis(100);
const ANIM: Duration = Duration::from_millis(15);

/// Windows virtual-key codes, which the layouts and the tape use, for the
/// Linux key codes (evdev) that X11 key codes are 8 above.
pub fn vk_of(x_keycode: u8) -> Option<u8> {
    let code = x_keycode.checked_sub(8)?;
    let row = |from: u8, letters: &[u8]| letters.get((code - from) as usize).copied();
    Some(match code {
        1 => 0x1B,
        2..=10 => b'1' + (code - 2),
        11 => b'0',
        12 => 0xBD,
        13 => 0xBB,
        14 => 0x08,
        15 => 0x09,
        16..=25 => row(16, b"QWERTYUIOP")?,
        26 => 0xDB,
        27 => 0xDD,
        28 | 96 => 0x0D,
        29 => 0xA2,
        30..=38 => row(30, b"ASDFGHJKL")?,
        39 => 0xBA,
        40 => 0xDE,
        41 => 0xC0,
        42 => 0xA0,
        43 => 0xDC,
        44..=50 => row(44, b"ZXCVBNM")?,
        51 => 0xBC,
        52 => 0xBE,
        53 => 0xBF,
        54 => 0xA1,
        55 => 0x6A,
        56 => 0xA4,
        57 => 0x20,
        58 => 0x14,
        59..=68 => 0x70 + (code - 59),
        71 => 0x67,
        72 => 0x68,
        73 => 0x69,
        74 => 0x6D,
        75 => 0x64,
        76 => 0x65,
        77 => 0x66,
        78 => 0x6B,
        79 => 0x61,
        80 => 0x62,
        81 => 0x63,
        82 => 0x60,
        83 => 0x6E,
        87 => 0x7A,
        88 => 0x7B,
        97 => 0xA3,
        98 => 0x6F,
        100 => 0xA5,
        102 => 0x24,
        103 => 0x26,
        104 => 0x21,
        105 => 0x25,
        106 => 0x27,
        107 => 0x23,
        108 => 0x28,
        109 => 0x22,
        110 => 0x2D,
        111 => 0x2E,
        125 => 0x5B,
        126 => 0x5C,
        127 => 0x5D,
        _ => return None,
    })
}

struct Held {
    want: [bool; 256],
    mouse: bool,
    state: State,
}

static HELD: Mutex<Held> = Mutex::new(Held {
    want: [false; 256],
    mouse: false,
    state: State::new(),
});

fn with<R>(f: impl FnOnce(&mut Held) -> R) -> Option<R> {
    HELD.lock().ok().map(|mut h| f(&mut h))
}

impl Held {
    fn feed(&mut self, input: Input, down: bool) -> bool {
        let e = Event {
            at: tape::now(),
            input,
            down,
        };
        if self.state.apply(&e) {
            tape::record(e);
            return true;
        }
        false
    }

    fn key(&mut self, vk: u8, down: bool) -> bool {
        self.want[vk as usize] && self.feed(Input::Key(vk), down)
    }

    /// X11 buttons: 1 left, 2 middle, 3 right, 4 and 5 the wheel.
    fn button(&mut self, b: u32, down: bool) -> bool {
        if !self.mouse {
            return false;
        }
        match b {
            1 => self.feed(Input::Button(0), down),
            2 => self.feed(Input::Button(1), down),
            3 => self.feed(Input::Button(2), down),
            4 | 5 if down => self.feed(Input::Wheel(b == 4), false),
            _ => false,
        }
    }

    fn clear(&mut self) {
        self.feed(Input::Clear, false);
    }

    /// Lets go of keys and buttons the tape still has down but that are not,
    /// such as when one was let go while another program had the keyboard.
    fn unstick(&mut self, keys: &[bool; 256], buttons: [bool; 3]) {
        for (vk, &held) in keys.iter().enumerate() {
            if self.state.down[vk] && !held {
                self.feed(Input::Key(vk as u8), false);
            }
        }
        for (i, now) in buttons.into_iter().enumerate() {
            if self.state.buttons[i] && !now {
                self.feed(Input::Button(i as u8), false);
            }
        }
    }
}

/// Reads raw key and button events for as long as the program runs, and says
/// when something changed.
fn listen(poke: mpsc::Sender<()>) -> Result<(), String> {
    let (conn, screen) = x11rb::connect(None).map_err(|e| e.to_string())?;
    let root = conn.setup().roots[screen].root;
    conn.xinput_xi_query_version(2, 0)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|_| "this X server has no XInput2".to_string())?;
    let mask = xinput::XIEventMask::RAW_KEY_PRESS
        | xinput::XIEventMask::RAW_KEY_RELEASE
        | xinput::XIEventMask::RAW_BUTTON_PRESS
        | xinput::XIEventMask::RAW_BUTTON_RELEASE;
    conn.xinput_xi_select_events(
        root,
        &[xinput::EventMask {
            deviceid: 1, // every master device
            mask: vec![mask],
        }],
    )
    .map_err(|e| e.to_string())?;
    conn.flush().map_err(|e| e.to_string())?;
    use x11rb::protocol::Event as X;
    loop {
        let event = conn.wait_for_event().map_err(|e| e.to_string())?;
        let changed = match event {
            X::XinputRawKeyPress(e) => key_event(e.detail, true),
            X::XinputRawKeyRelease(e) => key_event(e.detail, false),
            X::XinputRawButtonPress(e) => with(|h| h.button(e.detail, true)).unwrap_or(false),
            X::XinputRawButtonRelease(e) => with(|h| h.button(e.detail, false)).unwrap_or(false),
            _ => false,
        };
        if changed && poke.send(()).is_err() {
            return Ok(());
        }
    }
}

fn key_event(keycode: u32, down: bool) -> bool {
    let Some(vk) = u8::try_from(keycode).ok().and_then(vk_of) else {
        return false;
    };
    with(|h| h.key(vk, down)).unwrap_or(false)
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Target {
    work: Rect,
    dpi: f32,
}

struct Atoms {
    active: xproto::Atom,
    pid: xproto::Atom,
    name: xproto::Atom,
    utf8: xproto::Atom,
    state: xproto::Atom,
    hidden: xproto::Atom,
}

impl Atoms {
    fn new(conn: &RustConnection) -> Option<Self> {
        let get = |n: &str| -> Option<xproto::Atom> {
            Some(
                conn.intern_atom(false, n.as_bytes())
                    .ok()?
                    .reply()
                    .ok()?
                    .atom,
            )
        };
        Some(Self {
            active: get("_NET_ACTIVE_WINDOW")?,
            pid: get("_NET_WM_PID")?,
            name: get("_NET_WM_NAME")?,
            utf8: get("UTF8_STRING")?,
            state: get("_NET_WM_STATE")?,
            hidden: get("_NET_WM_STATE_HIDDEN")?,
        })
    }
}

/// The overlay window: 32-bit, so it can be see-through, never takes a click.
struct Surface {
    window: xproto::Window,
    gc: xproto::Gcontext,
    w: i32,
    h: i32,
}

struct Screen {
    conn: RustConnection,
    root: xproto::Window,
    atoms: Atoms,
    /// A 32-bit visual and its colour map, for a see-through window.
    argb: Option<(xproto::Visualid, xproto::Colormap)>,
}

impl Screen {
    fn open() -> Option<Self> {
        let (conn, n) = x11rb::connect(None).ok()?;
        let screen = conn.setup().roots[n].clone();
        let atoms = Atoms::new(&conn)?;
        let visual = screen
            .allowed_depths
            .iter()
            .filter(|d| d.depth == 32)
            .flat_map(|d| d.visuals.iter())
            .find(|v| v.class == xproto::VisualClass::TRUE_COLOR)
            .map(|v| v.visual_id);
        let argb = visual.and_then(|v| {
            let map = conn.generate_id().ok()?;
            conn.create_colormap(xproto::ColormapAlloc::NONE, map, screen.root, v)
                .ok()?;
            Some((v, map))
        });
        Some(Self {
            conn,
            root: screen.root,
            atoms,
            argb,
        })
    }

    /// Every monitor as (area, primary, scale).
    fn monitors(&self) -> Vec<(Rect, bool, f32)> {
        let Some(reply) = self
            .conn
            .randr_get_monitors(self.root, true)
            .ok()
            .and_then(|c| c.reply().ok())
        else {
            return Vec::new();
        };
        reply
            .monitors
            .iter()
            .map(|m| {
                let r = Rect::new(
                    m.x as i32,
                    m.y as i32,
                    m.x as i32 + m.width as i32,
                    m.y as i32 + m.height as i32,
                );
                (
                    r,
                    m.primary,
                    scale_of(m.width as u32, m.width_in_millimeters),
                )
            })
            .collect()
    }

    fn primary(&self) -> Option<Target> {
        let all = self.monitors();
        all.iter()
            .find(|m| m.1)
            .or(all.first())
            .map(|&(work, _, dpi)| Target { work, dpi })
    }

    fn property(&self, w: xproto::Window, prop: xproto::Atom, kind: xproto::Atom) -> Vec<u8> {
        self.conn
            .get_property(false, w, prop, kind, 0, 1024)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.value)
            .unwrap_or_default()
    }

    fn word(&self, w: xproto::Window, prop: xproto::Atom, kind: xproto::Atom) -> Option<u32> {
        let v = self.property(w, prop, kind);
        Some(u32::from_ne_bytes(v.get(..4)?.try_into().ok()?))
    }

    /// The window in front, when it is a game filling its monitor.
    fn game(&self, parent: Option<u32>) -> Option<Target> {
        let a = &self.atoms;
        let fg = self.word(self.root, a.active, xproto::AtomEnum::WINDOW.into())?;
        if fg == 0 {
            return None;
        }
        let geo = self.conn.get_geometry(fg).ok()?.reply().ok()?;
        let at = self
            .conn
            .translate_coordinates(fg, self.root, 0, 0)
            .ok()?
            .reply()
            .ok()?;
        let rect = Rect::new(
            at.dst_x as i32,
            at.dst_y as i32,
            at.dst_x as i32 + geo.width as i32,
            at.dst_y as i32 + geo.height as i32,
        );
        let centre = ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
        let (monitor, _, dpi) = self.monitors().into_iter().find(|(m, _, _)| {
            centre.0 >= m.left && centre.0 < m.right && centre.1 >= m.top && centre.1 < m.bottom
        })?;
        let class_raw = self.property(
            fg,
            xproto::AtomEnum::WM_CLASS.into(),
            xproto::AtomEnum::STRING.into(),
        );
        let class = class_raw
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .nth(1)
            .map(|s| String::from_utf8_lossy(s).to_string())
            .unwrap_or_default();
        let title = String::from_utf8_lossy(&self.property(fg, a.name, a.utf8)).to_string();
        let pid = self.word(fg, a.pid, xproto::AtomEnum::CARDINAL.into());
        let states = self.property(fg, a.state, xproto::AtomEnum::ATOM.into());
        let minimized = states
            .as_chunks::<4>()
            .0
            .iter()
            .any(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]) == a.hidden);
        let front = Front {
            rect,
            monitor,
            class: &class,
            title: &title,
            ours: pid == Some(std::process::id()) || (pid.is_some() && pid == parent),
            minimized,
            framed: false,
        };
        place::is_game(&front).then_some(Target { work: monitor, dpi })
    }

    /// Which keys (as virtual-key codes) and buttons are down right now.
    fn held(&self) -> Option<([bool; 256], [bool; 3])> {
        let map = self.conn.query_keymap().ok()?.reply().ok()?.keys;
        let mut keys = [false; 256];
        for (i, byte) in map.iter().enumerate() {
            for bit in 0..8 {
                if byte & (1 << bit) != 0 {
                    if let Some(vk) = vk_of((i * 8 + bit) as u8) {
                        keys[vk as usize] = true;
                    }
                }
            }
        }
        let mask = u16::from(self.conn.query_pointer(self.root).ok()?.reply().ok()?.mask);
        let b = |m: xproto::KeyButMask| mask & u16::from(m) != 0;
        let buttons = [
            b(xproto::KeyButMask::BUTTON1),
            b(xproto::KeyButMask::BUTTON2),
            b(xproto::KeyButMask::BUTTON3),
        ];
        Some((keys, buttons))
    }

    fn surface(&self, w: i32, h: i32) -> Option<Surface> {
        let (visual, map) = self.argb?;
        let c = &self.conn;
        let window = c.generate_id().ok()?;
        let values = xproto::CreateWindowAux::new()
            .background_pixel(0)
            .border_pixel(0)
            .override_redirect(1)
            .colormap(map);
        c.create_window(
            32,
            window,
            self.root,
            0,
            0,
            w as u16,
            h as u16,
            0,
            xproto::WindowClass::INPUT_OUTPUT,
            visual,
            &values,
        )
        .ok()?;
        // Clicks go straight through to the game.
        c.shape_rectangles(
            shape::SO::SET,
            shape::SK::INPUT,
            xproto::ClipOrdering::UNSORTED,
            window,
            0,
            0,
            &[],
        )
        .ok()?;
        let _ = c.change_property8(
            xproto::PropMode::REPLACE,
            window,
            xproto::AtomEnum::WM_NAME,
            xproto::AtomEnum::STRING,
            b"SimpleClip keys",
        );
        let gc = c.generate_id().ok()?;
        c.create_gc(gc, window, &xproto::CreateGCAux::new()).ok()?;
        Some(Surface { window, gc, w, h })
    }

    fn drop_surface(&self, s: &Surface) {
        let _ = self.conn.free_gc(s.gc);
        let _ = self.conn.destroy_window(s.window);
        let _ = self.conn.flush();
    }
}

/// Screen scale from a monitor's width in pixels and millimetres, in steps
/// of a quarter, as desktops offer.
fn scale_of(px: u32, mm: u32) -> f32 {
    if mm == 0 {
        return 1.0;
    }
    let dpi = px as f32 / (mm as f32 / 25.4);
    ((dpi / 96.0) * 4.0).round().clamp(4.0, 12.0) / 4.0
}

struct App {
    dir: PathBuf,
    manifest: Manifest,
    parent: Option<u32>,
    settings: Settings,
    board: Board,
    font: Option<FontVec>,
    screen: Screen,
    listening: bool,
    target: Option<Target>,
    shown: Option<(Target, Settings)>,
    surface: Option<Surface>,
    mapped: bool,
    anim: bool,
    reloaded: Instant,
    checked: Instant,
    told: Instant,
    looked: Instant,
}

impl App {
    fn arm(&self) {
        let mut want = [false; 256];
        for c in &self.board.caps {
            for &v in c.vks {
                want[v as usize] = true;
            }
        }
        let mouse = self.board.mouse.is_some();
        with(|h| {
            h.want = want;
            h.mouse = mouse;
            h.clear();
        });
    }

    fn write_preview(&self) {
        match preview::write(&self.dir, &self.settings.shape(), self.font.as_ref()) {
            Ok(()) => tracing::info!("preview written"),
            Err(e) => tracing::warn!(error = %e, "could not write the preview"),
        }
    }

    fn reload(&mut self) {
        let next = Settings::read(&self.manifest, &store::read_settings(&self.dir));
        if next == self.settings {
            return;
        }
        let old: Shape = self.settings.shape();
        self.settings = next;
        if next.shape() != old {
            self.board = Board::new(next.layout, next.mouse);
            self.arm();
            self.write_preview();
        }
        self.check();
    }

    fn check(&mut self) {
        let s = self.settings;
        self.target = if !s.enabled {
            None
        } else if s.games {
            self.screen.game(self.parent)
        } else {
            self.screen.primary()
        };
        if self.target.is_some() {
            if let Some((keys, buttons)) = self.screen.held() {
                with(|h| h.unstick(&keys, buttons));
            }
        } else {
            with(|h| h.clear());
        }
        match self.target.filter(|_| s.screen) {
            Some(t) => {
                if self.shown != Some((t, s)) {
                    self.shown = Some((t, s));
                    self.draw();
                }
            }
            None => {
                if self.shown.take().is_some() {
                    self.hide();
                }
                self.anim = false;
            }
        }
    }

    fn hide(&mut self) {
        if let Some(sf) = &self.surface {
            if self.mapped {
                let _ = self.screen.conn.unmap_window(sf.window);
                let _ = self.screen.conn.flush();
            }
        }
        self.mapped = false;
    }

    fn draw(&mut self) {
        let Some(t) = self.target.filter(|_| self.shown.is_some()) else {
            self.anim = false;
            return;
        };
        let Some((lit, busy)) = with(|h| h.state.lit(&self.board, tape::now())) else {
            return;
        };
        self.anim = busy;
        let s = self.settings;
        let unit = draw::unit_for(s.layout, s.size, t.dpi);
        let img = draw::render(
            &self.board,
            s.theme,
            unit,
            s.opacity as f32 / 100.0,
            self.font.as_ref(),
            &lit,
        );
        let fits = self
            .surface
            .as_ref()
            .is_some_and(|f| f.w == img.w && f.h == img.h);
        if !fits {
            if let Some(old) = self.surface.take() {
                self.screen.drop_surface(&old);
            }
            self.mapped = false;
            self.surface = self.screen.surface(img.w, img.h);
        }
        let Some(sf) = &self.surface else { return };
        let (x, y) = place::place(t.work, (img.w, img.h), s.at);
        let c = &self.screen.conn;
        let px = img.bgra();
        let _ = c.configure_window(
            sf.window,
            &xproto::ConfigureWindowAux::new()
                .x(x)
                .y(y)
                .stack_mode(xproto::StackMode::ABOVE),
        );
        if !self.mapped {
            let _ = c.map_window(sf.window);
            self.mapped = true;
        }
        let _ = c.put_image(
            xproto::ImageFormat::Z_PIXMAP,
            sf.window,
            sf.gc,
            img.w as u16,
            img.h as u16,
            0,
            0,
            0,
            32,
            &px,
        );
        let _ = c.flush();
    }

    fn status(&self) {
        let line = if !self.settings.enabled {
            "Off".to_string()
        } else if !self.listening {
            "Can't see key presses here. It needs X11 or XWayland".to_string()
        } else if let Some(note) = crate::watch::note() {
            note
        } else if self.target.is_none() {
            "Waiting for a game".to_string()
        } else if self.settings.screen {
            "Showing your keys, and adding them to clips".to_string()
        } else {
            "Adding your keys to clips".to_string()
        };
        let _ = store::write_status(&self.dir, &line);
    }

    fn tick(&mut self) -> bool {
        let now = Instant::now();
        if now.duration_since(self.looked) >= Duration::from_secs(1) {
            self.looked = now;
            if let Some(pid) = self.parent {
                if !parent::alive(pid) {
                    return false;
                }
            }
        }
        if now.duration_since(self.reloaded) >= Duration::from_secs(1) {
            self.reloaded = now;
            self.reload();
        }
        if now.duration_since(self.checked) >= Duration::from_millis(500) {
            self.checked = now;
            self.check();
        }
        if now.duration_since(self.told) >= Duration::from_secs(2) {
            self.told = now;
            self.status();
        }
        true
    }
}

pub fn run(dir: &Path, parent: Option<u32>) {
    let Some(screen) = Screen::open() else {
        tracing::warn!("no X11 display, so key presses can't be seen");
        let _ = store::write_status(dir, "Can't see key presses here. It needs X11 or XWayland");
        // Stay, so SimpleClip does not keep restarting us; leave with it.
        while parent.is_none_or(parent::alive) {
            std::thread::sleep(Duration::from_secs(2));
        }
        return;
    };
    let (poke, poked) = mpsc::channel();
    std::thread::spawn(move || {
        if let Err(e) = listen(poke) {
            tracing::warn!(error = %e, "stopped listening for keys");
        }
    });
    let manifest = settings::manifest();
    let s = Settings::read(&manifest, &store::read_settings(dir));
    let long_ago = Instant::now() - Duration::from_secs(3600);
    let mut app = App {
        dir: dir.to_path_buf(),
        manifest,
        parent,
        settings: s,
        board: Board::new(s.layout, s.mouse),
        font: draw::font(),
        screen,
        listening: true,
        target: None,
        shown: None,
        surface: None,
        mapped: false,
        anim: false,
        reloaded: Instant::now(),
        checked: long_ago,
        told: long_ago,
        looked: long_ago,
    };
    app.arm();
    app.write_preview();
    crate::watch::spawn(dir.to_path_buf());
    let mut ticked = long_ago;
    loop {
        let wait = if app.anim { ANIM } else { TICK };
        match poked.recv_timeout(wait) {
            Ok(()) => {
                while poked.try_recv().is_ok() {}
                app.draw();
            }
            Err(mpsc::RecvTimeoutError::Timeout) if app.anim => app.draw(),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if app.listening {
                    app.listening = false;
                    app.told = long_ago;
                }
                std::thread::sleep(TICK);
            }
        }
        if ticked.elapsed() >= TICK {
            ticked = Instant::now();
            if !app.tick() {
                break;
            }
        }
    }
    if let Some(sf) = app.surface.take() {
        app.screen.drop_surface(&sf);
    }
    let _ = store::write_status(dir, "Off");
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_keys::layout::Layout;

    #[test]
    fn linux_key_codes_become_the_keys_the_layouts_use() {
        // X11 codes are the kernel's plus 8.
        let x = |evdev: u8| vk_of(evdev + 8);
        assert_eq!(x(17), Some(b'W'));
        assert_eq!(x(30), Some(b'A'));
        assert_eq!(x(31), Some(b'S'));
        assert_eq!(x(32), Some(b'D'));
        assert_eq!(x(57), Some(0x20));
        assert_eq!(x(42), Some(0xA0));
        assert_eq!(x(29), Some(0xA2));
        assert_eq!(x(2), Some(b'1'));
        assert_eq!(x(11), Some(b'0'));
        assert_eq!(x(59), Some(0x70));
        assert_eq!(x(88), Some(0x7B));
        assert_eq!(x(103), Some(0x26));
        assert_eq!(vk_of(3), None);
        assert_eq!(x(200), None);
    }

    #[test]
    fn every_key_on_every_layout_can_be_seen() {
        let seen: std::collections::HashSet<u8> = (8..=255u8).filter_map(vk_of).collect();
        for layout in Layout::ALL {
            let b = Board::new(layout, true);
            for c in &b.caps {
                for v in c.vks {
                    assert!(seen.contains(v), "{layout:?} {} 0x{v:02X}", c.label);
                }
            }
        }
    }

    #[test]
    fn the_scale_follows_the_screen_density() {
        assert_eq!(scale_of(1920, 527), 1.0);
        assert_eq!(scale_of(3840, 600), 1.75);
        assert_eq!(scale_of(1920, 0), 1.0);
    }

    #[test]
    fn wheel_and_buttons_need_the_mouse_shown() {
        let mut h = Held {
            want: [false; 256],
            mouse: false,
            state: State::new(),
        };
        assert!(!h.button(1, true));
        h.mouse = true;
        assert!(h.button(1, true));
        assert!(h.button(1, false));
        assert!(h.button(4, true));
        assert!(!h.button(4, false));
        assert!(!h.button(9, true));
    }
}
