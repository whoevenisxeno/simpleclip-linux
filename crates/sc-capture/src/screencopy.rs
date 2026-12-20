//! One screen straight from the compositor, through `wlr-screencopy`: Hyprland,
//! sway, niri, river, Wayfire and other wlroots-style compositors. No share
//! dialog, so the screen can be picked inside the app.
//!
//! The compositor copies each changed picture into a buffer of ours: a linear
//! DMA-BUF when the encoder can read one (nothing passes through memory), else
//! shared memory.

use crate::{Error, Result, Slot};
use sc_core::capture::DmaFrame;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1 as params_v1, zwp_linux_dmabuf_v1 as dmabuf_v1,
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1 as frame_v1, zwlr_screencopy_manager_v1 as manager_v1,
};

/// Enough for the one shown, those being encoded, and the one being filled.
const MAX_BUFFERS: usize = 6;

struct Output {
    global: u32,
    proxy: wl_output::WlOutput,
    name: String,
    rotated: bool,
}

/// What the compositor said about the frame in flight.
#[derive(Default)]
struct Frame {
    shm: Option<(wl_shm::Format, u32, u32, u32)>,
    dma: Option<(u32, u32, u32)>,
    described: bool,
    upside_down: bool,
    ready: bool,
    failed: bool,
}

#[derive(Default)]
struct State {
    outputs: Vec<Output>,
    manager: Option<(manager_v1::ZwlrScreencopyManagerV1, u32)>,
    shm: Option<wl_shm::WlShm>,
    dmabuf: Option<dmabuf_v1::ZwpLinuxDmabufV1>,
    frame: Frame,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => match interface.as_str() {
                "wl_output" => state.outputs.push(Output {
                    global: name,
                    proxy: registry.bind(name, version.min(4), qh, ()),
                    name: String::new(),
                    rotated: false,
                }),
                "wl_shm" => state.shm = Some(registry.bind(name, 1, qh, ())),
                "zwp_linux_dmabuf_v1" if version >= 3 => {
                    state.dmabuf = Some(registry.bind(name, 3, qh, ()));
                }
                "zwlr_screencopy_manager_v1" => {
                    let v = version.min(3);
                    state.manager = Some((registry.bind(name, v, qh, ()), v));
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                state.outputs.retain(|o| o.global != name);
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(
        state: &mut Self,
        output: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.outputs.iter_mut().find(|o| o.proxy == *output) else {
            return;
        };
        match event {
            wl_output::Event::Geometry { transform, .. } => {
                o.rotated = transform != WEnum::Value(wl_output::Transform::Normal);
            }
            wl_output::Event::Name { name } => o.name = name,
            _ => {}
        }
    }
}

impl Dispatch<frame_v1::ZwlrScreencopyFrameV1, u32> for State {
    fn event(
        state: &mut Self,
        _: &frame_v1::ZwlrScreencopyFrameV1,
        event: frame_v1::Event,
        version: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let f = &mut state.frame;
        match event {
            frame_v1::Event::Buffer {
                format: WEnum::Value(format),
                width,
                height,
                stride,
            } => {
                f.shm = Some((format, width, height, stride));
                // Before version 3 this is the only description there is.
                f.described |= *version < 3;
            }
            frame_v1::Event::LinuxDmabuf {
                format,
                width,
                height,
            } => f.dma = Some((format, width, height)),
            frame_v1::Event::BufferDone => f.described = true,
            frame_v1::Event::Flags {
                flags: WEnum::Value(flags),
            } => f.upside_down = flags.contains(frame_v1::Flags::YInvert),
            frame_v1::Event::Ready { .. } => f.ready = true,
            frame_v1::Event::Failed => f.failed = true,
            _ => {}
        }
    }
}

delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore manager_v1::ZwlrScreencopyManagerV1);
delegate_noop!(State: ignore dmabuf_v1::ZwpLinuxDmabufV1);
delegate_noop!(State: ignore params_v1::ZwpLinuxBufferParamsV1);

fn werr(e: impl std::fmt::Display) -> Error {
    Error::Other(format!("wayland: {e}"))
}

struct Client {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
}

impl Client {
    fn connect() -> Result<Self> {
        let conn = Connection::connect_to_env().map_err(werr)?;
        let queue = conn.new_event_queue();
        let _ = conn.display().get_registry(&queue.handle(), ());
        let mut me = Self {
            conn,
            queue,
            state: State::default(),
        };
        // Once for the globals, once for what the outputs say about themselves.
        for _ in 0..2 {
            me.queue.roundtrip(&mut me.state).map_err(werr)?;
        }
        Ok(me)
    }

    /// Handle events for up to `wait`, returning sooner when some arrive.
    fn pump(&mut self, wait: Duration) -> Result<()> {
        if self.queue.dispatch_pending(&mut self.state).map_err(werr)? > 0 {
            return Ok(());
        }
        self.conn.flush().map_err(werr)?;
        let Some(guard) = self.queue.prepare_read() else {
            return Ok(());
        };
        let mut p = libc::pollfd {
            fd: guard.connection_fd().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // Safety: one valid pollfd.
        let n = unsafe { libc::poll(&mut p, 1, wait.as_millis() as i32) };
        if n > 0 {
            guard.read().map_err(werr)?;
        } else {
            drop(guard);
        }
        self.queue.dispatch_pending(&mut self.state).map_err(werr)?;
        Ok(())
    }

    /// Wait until `done`, or give up when told to stop or out of time.
    fn until(
        &mut self,
        stop: &AtomicBool,
        limit: Option<Duration>,
        done: impl Fn(&Frame) -> bool,
    ) -> Result<bool> {
        let start = Instant::now();
        while !done(&self.state.frame) {
            if stop.load(Ordering::Relaxed) || limit.is_some_and(|l| start.elapsed() > l) {
                return Ok(false);
            }
            self.pump(Duration::from_millis(100))?;
        }
        Ok(true)
    }

    /// The output called `id`, or the first one.
    fn output(&self, id: &str) -> Option<&Output> {
        let all = &self.state.outputs;
        all.iter().find(|o| o.name == id).or_else(|| all.first())
    }

    fn ask(
        &mut self,
        output: &wl_output::WlOutput,
        cursor: bool,
    ) -> Result<frame_v1::ZwlrScreencopyFrameV1> {
        let (manager, version) = self
            .state
            .manager
            .clone()
            .ok_or_else(|| Error::Other("the compositor has no screencopy".into()))?;
        self.state.frame = Frame::default();
        Ok(manager.capture_output(i32::from(cursor), output, &self.queue.handle(), version))
    }
}

/// Whether this session lets a program read a screen without a share dialog.
pub fn available() -> bool {
    static YES: OnceLock<bool> = OnceLock::new();
    *YES.get_or_init(|| {
        Client::connect().is_ok_and(|c| c.state.manager.is_some() && c.state.shm.is_some())
    })
}

// ---------------------------------------------------------------- memory --

struct Shm {
    map: *mut u8,
    len: usize,
    buffer: wl_buffer::WlBuffer,
    key: (wl_shm::Format, u32, u32, u32),
}

impl Shm {
    fn new(c: &Client, key: (wl_shm::Format, u32, u32, u32)) -> Result<Self> {
        let (format, w, h, stride) = key;
        let len = stride as usize * h as usize;
        let shm = c.state.shm.as_ref().ok_or_else(|| werr("no wl_shm"))?;
        // Safety: a fresh anonymous file, sized and then mapped whole.
        let (fd, map) = unsafe {
            let raw = libc::memfd_create(c"simpleclip".as_ptr(), libc::MFD_CLOEXEC);
            if raw < 0 {
                return Err(Error::Other("memfd_create failed".into()));
            }
            let fd = OwnedFd::from_raw_fd(raw);
            if len == 0 || libc::ftruncate(raw, len as libc::off_t) != 0 {
                return Err(Error::Other("couldn't size the picture buffer".into()));
            }
            let map = libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_SHARED,
                raw,
                0,
            );
            if map == libc::MAP_FAILED {
                return Err(Error::Other("couldn't map the picture buffer".into()));
            }
            (fd, map.cast())
        };
        let qh = c.queue.handle();
        let pool = shm.create_pool(fd.as_fd(), len as i32, &qh, ());
        let buffer = pool.create_buffer(0, w as i32, h as i32, stride as i32, format, &qh, ());
        pool.destroy();
        Ok(Self {
            map,
            len,
            buffer,
            key,
        })
    }

    fn bytes(&self) -> &[u8] {
        // Safety: `map` covers `len` bytes for as long as `self` lives.
        unsafe { std::slice::from_raw_parts(self.map, self.len) }
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        self.buffer.destroy();
        // Safety: the mapping made in `new`.
        unsafe { libc::munmap(self.map.cast(), self.len) };
    }
}

/// Whether the red and blue bytes must be swapped to get BGRA; `None` for a
/// format that isn't 8 bits a channel.
fn swaps(format: wl_shm::Format) -> Option<bool> {
    use wl_shm::Format as F;
    match format {
        F::Xrgb8888 | F::Argb8888 => Some(false),
        F::Xbgr8888 | F::Abgr8888 => Some(true),
        _ => None,
    }
}

/// Copy rows into `out` as BGRA, top row first.
fn rows(src: &[u8], stride: usize, swap: bool, upside_down: bool, out: &mut Vec<u8>) {
    out.clear();
    if upside_down {
        for row in src.chunks_exact(stride).rev() {
            out.extend_from_slice(row);
        }
    } else {
        out.extend_from_slice(src);
    }
    if swap {
        for px in out.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
    }
}

// --------------------------------------------------------- graphics card --

/// The few calls needed from libgbm, found when the program runs so a machine
/// without it only loses the fast path.
#[derive(Clone, Copy)]
struct Gbm {
    create_device: unsafe extern "C" fn(i32) -> *mut libc::c_void,
    device_destroy: unsafe extern "C" fn(*mut libc::c_void),
    bo_create: unsafe extern "C" fn(*mut libc::c_void, u32, u32, u32, u32) -> *mut libc::c_void,
    bo_destroy: unsafe extern "C" fn(*mut libc::c_void),
    bo_get_fd: unsafe extern "C" fn(*mut libc::c_void) -> i32,
    bo_get_stride: unsafe extern "C" fn(*mut libc::c_void) -> u32,
}

const GBM_BO_USE_RENDERING: u32 = 1 << 2;
const GBM_BO_USE_LINEAR: u32 = 1 << 4;

impl Gbm {
    #[allow(clippy::missing_transmute_annotations)] // the struct's fields say it
    fn load() -> Option<Self> {
        static LIB: OnceLock<Option<Gbm>> = OnceLock::new();
        *LIB.get_or_init(|| {
            // Safety: the library stays loaded for the life of the program, and
            // each symbol has the signature gbm.h gives it.
            unsafe {
                let lib = libc::dlopen(c"libgbm.so.1".as_ptr(), libc::RTLD_NOW);
                if lib.is_null() {
                    return None;
                }
                macro_rules! sym {
                    ($name:literal) => {{
                        let p = libc::dlsym(lib, $name.as_ptr());
                        if p.is_null() {
                            return None;
                        }
                        std::mem::transmute(p)
                    }};
                }
                Some(Gbm {
                    create_device: sym!(c"gbm_create_device"),
                    device_destroy: sym!(c"gbm_device_destroy"),
                    bo_create: sym!(c"gbm_bo_create"),
                    bo_destroy: sym!(c"gbm_bo_destroy"),
                    bo_get_fd: sym!(c"gbm_bo_get_fd"),
                    bo_get_stride: sym!(c"gbm_bo_get_stride"),
                })
            }
        })
    }
}

/// A graphics card to make buffers on.
struct Card {
    gbm: Gbm,
    device: *mut libc::c_void,
    _node: std::fs::File,
}

impl Card {
    fn open(node: &std::path::Path) -> Option<Self> {
        let gbm = Gbm::load()?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(node)
            .ok()?;
        // Safety: the descriptor outlives the device (see the field order in Drop).
        let device = unsafe { (gbm.create_device)(file.as_raw_fd()) };
        (!device.is_null()).then_some(Self {
            gbm,
            device,
            _node: file,
        })
    }

    /// A linear buffer: every encoder and the memory fallback can read it.
    fn buffer(&self, fourcc: u32, w: u32, h: u32) -> Option<(OwnedFd, u32)> {
        // Safety: the buffer object is released once its descriptor, which
        // keeps the memory alive, has been taken.
        unsafe {
            let bo = (self.gbm.bo_create)(
                self.device,
                w,
                h,
                fourcc,
                GBM_BO_USE_RENDERING | GBM_BO_USE_LINEAR,
            );
            if bo.is_null() {
                return None;
            }
            let (fd, stride) = ((self.gbm.bo_get_fd)(bo), (self.gbm.bo_get_stride)(bo));
            (self.gbm.bo_destroy)(bo);
            (fd >= 0).then(|| (OwnedFd::from_raw_fd(fd), stride))
        }
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        // Safety: made in `open`, and the node is closed after this.
        unsafe { (self.gbm.device_destroy)(self.device) };
    }
}

fn render_nodes() -> Vec<std::path::PathBuf> {
    let mut nodes: Vec<_> = std::fs::read_dir("/dev/dri")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().contains("renderD"))
        .collect();
    nodes.sort();
    nodes
}

struct DmaBuffer {
    fd: OwnedFd,
    stride: u32,
    buffer: wl_buffer::WlBuffer,
    /// The picture last handed out from this buffer. It may be drawn over
    /// again once nobody holds that any more.
    out: Weak<DmaFrame>,
}

impl Drop for DmaBuffer {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

/// The buffers pictures are copied into, all of one size and format.
struct Pool {
    card: Card,
    key: (u32, u32, u32),
    buffers: Vec<DmaBuffer>,
}

impl Pool {
    fn free(&mut self, c: &Client) -> Option<usize> {
        if let Some(i) = self.buffers.iter().position(|b| b.out.strong_count() == 0) {
            return Some(i);
        }
        if self.buffers.len() >= MAX_BUFFERS {
            return None;
        }
        let (fourcc, w, h) = self.key;
        let (fd, stride) = self.card.buffer(fourcc, w, h)?;
        let dmabuf = c.state.dmabuf.as_ref()?;
        let qh = c.queue.handle();
        let params = dmabuf.create_params(&qh, ());
        // Modifier 0 is linear.
        params.add(fd.as_fd(), 0, 0, stride, 0, 0);
        let buffer = params.create_immed(
            w as i32,
            h as i32,
            fourcc,
            params_v1::Flags::empty(),
            &qh,
            (),
        );
        params.destroy();
        self.buffers.push(DmaBuffer {
            fd,
            stride,
            buffer,
            out: Weak::new(),
        });
        Some(self.buffers.len() - 1)
    }

    fn picture(&mut self, i: usize) -> Option<Arc<DmaFrame>> {
        let (fourcc, width, height) = self.key;
        let b = &mut self.buffers[i];
        let frame = Arc::new(DmaFrame {
            fd: b.fd.try_clone().ok()?,
            fourcc,
            modifier: 0,
            offset: 0,
            stride: b.stride,
            size: b.stride * height,
            width,
            height,
        });
        b.out = Arc::downgrade(&frame);
        Some(frame)
    }
}

fn card_format(fourcc: u32) -> bool {
    [b"XR24", b"AR24", b"XB24", b"AB24"]
        .iter()
        .any(|f| u32::from_le_bytes(**f) == fourcc)
}

// --------------------------------------------------------------- running --

pub struct Wanted {
    /// The output's name, such as `DP-1`; empty for the first one.
    pub id: String,
    pub cursor: bool,
    pub fps: u32,
    pub dmabuf: bool,
}

/// Record one screen into `slot` until told to stop. An error before the first
/// picture means this way of capturing doesn't work here.
pub fn run(
    want: Wanted,
    slot: Arc<Mutex<Slot>>,
    ready: crossbeam_channel::Sender<()>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    let mut c = Client::connect()?;
    let mut ready = Some(ready);
    // Cards still to try, last first.
    let mut cards = if want.dmabuf && c.state.dmabuf.is_some() {
        render_nodes()
    } else {
        Vec::new()
    };
    cards.reverse();
    let mut pool: Option<Pool> = None;
    let mut shm: Option<Shm> = None;
    let mut on = String::new();
    let mut failures = 0u32;
    let period = Duration::from_nanos(1_000_000_000 / u64::from(want.fps.max(1)));
    let mut next = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        // Once recording, wait for the same screen if it goes away.
        let wanted = if on.is_empty() { &want.id } else { &on };
        let found = c
            .output(wanted)
            .filter(|o| on.is_empty() || o.name == on)
            .map(|o| (o.proxy.clone(), o.name.clone(), o.rotated));
        let Some((output, name, rotated)) = found else {
            c.pump(Duration::from_millis(250))?;
            continue;
        };
        if rotated && ready.is_some() {
            return Err(Error::Other(format!("{name} is rotated")));
        }

        let frame = c.ask(&output, want.cursor)?;
        let described = c.until(&stop, Some(Duration::from_secs(2)), |f| {
            f.described || f.failed
        })?;
        if !described || c.state.frame.failed {
            frame.destroy();
            c.pump(Duration::from_millis(250))?;
            continue;
        }
        // Pictures that arrive upside down are turned in memory.
        let dma = c
            .state
            .frame
            .dma
            .filter(|(fourcc, ..)| card_format(*fourcc) && !c.state.frame.upside_down);
        let mut using = None;
        if let Some(key) = dma {
            while pool.as_ref().is_none_or(|p| p.key != key) {
                // A new size keeps its card; otherwise take the next one.
                let card = match pool.take() {
                    Some(p) => Some(p.card),
                    None => match cards.last() {
                        Some(node) => Card::open(node),
                        None => break,
                    },
                };
                match card {
                    Some(card) => {
                        pool = Some(Pool {
                            card,
                            key,
                            buffers: Vec::new(),
                        });
                    }
                    None => {
                        cards.pop();
                    }
                }
            }
            if let Some(p) = pool.as_mut() {
                using = p.free(&c);
                if using.is_none() && p.buffers.is_empty() {
                    // This card can't make such a buffer.
                    pool = None;
                    cards.pop();
                    frame.destroy();
                    continue;
                }
                if using.is_none() {
                    // Everything is still being encoded.
                    frame.destroy();
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
            }
        }
        let buffer = match (using, pool.as_ref()) {
            (Some(i), Some(p)) => p.buffers[i].buffer.clone(),
            _ => {
                let key = c
                    .state
                    .frame
                    .shm
                    .filter(|k| swaps(k.0).is_some())
                    .ok_or_else(|| Error::Other("the screen has an unusual pixel format".into()))?;
                if shm.as_ref().is_none_or(|s| s.key != key) {
                    shm = Some(Shm::new(&c, key)?);
                }
                shm.as_ref().unwrap().buffer.clone()
            }
        };
        // The first picture is taken as it is; later ones when something changed.
        let has_frame = slot.lock().unwrap().has_frame;
        if has_frame && frame_version(&c) >= 2 {
            frame.copy_with_damage(&buffer);
        } else {
            frame.copy(&buffer);
        }
        let done = c.until(&stop, None, |f| f.ready || f.failed)?;
        frame.destroy();
        if !done {
            break;
        }
        if c.state.frame.failed {
            failures += 1;
            if using.is_some() && failures >= 3 {
                tracing::info!(
                    "the compositor can't copy to this card's buffers; trying another way"
                );
                pool = None;
                cards.pop();
                failures = 0;
            }
            c.pump(Duration::from_millis(50))?;
            continue;
        }
        failures = 0;
        publish(&slot, &c, using, pool.as_mut(), shm.as_ref());
        if let Some(tx) = ready.take() {
            tracing::info!(screen = %name, dmabuf = using.is_some(), "recording the screen directly");
            on = name;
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

fn frame_version(c: &Client) -> u32 {
    c.state.manager.as_ref().map_or(1, |(_, v)| *v)
}

fn publish(
    slot: &Mutex<Slot>,
    c: &Client,
    using: Option<usize>,
    pool: Option<&mut Pool>,
    shm: Option<&Shm>,
) {
    if let (Some(i), Some(pool)) = (using, pool) {
        let Some(frame) = pool.picture(i) else { return };
        let mut s = slot.lock().unwrap();
        s.data.clear();
        (s.width, s.height, s.stride) = (frame.width, frame.height, frame.stride);
        s.dma = Some(frame);
        s.has_frame = true;
        s.serial += 1;
    } else if let Some(shm) = shm {
        let (format, w, h, stride) = shm.key;
        let mut s = slot.lock().unwrap();
        s.dma = None;
        rows(
            shm.bytes(),
            stride as usize,
            swaps(format).unwrap_or(false),
            c.state.frame.upside_down,
            &mut s.data,
        );
        (s.width, s.height, s.stride) = (w, h, stride);
        s.has_frame = true;
        s.serial += 1;
    }
}

/// One picture of a screen: width, height, bytes per row and BGRA pixels.
pub fn picture(id: &str) -> Option<(u32, u32, u32, Vec<u8>)> {
    let mut c = Client::connect().ok()?;
    let output = c.state.outputs.iter().find(|o| o.name == id)?.proxy.clone();
    let (stop, limit) = (AtomicBool::new(false), Some(Duration::from_millis(500)));
    let frame = c.ask(&output, false).ok()?;
    c.until(&stop, limit, |f| f.described || f.failed).ok()?;
    let key = c.state.frame.shm?;
    let swap = swaps(key.0)?;
    let shm = Shm::new(&c, key).ok()?;
    frame.copy(&shm.buffer);
    c.until(&stop, limit, |f| f.ready || f.failed).ok()?;
    frame.destroy();
    if !c.state.frame.ready {
        return None;
    }
    let mut px = Vec::new();
    let upside_down = c.state.frame.upside_down;
    rows(shm.bytes(), key.3 as usize, swap, upside_down, &mut px);
    Some((key.1, key.2, key.3, px))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_turned_over_and_put_in_bgra_order() {
        // Two rows of one pixel, RGBA.
        let src = [1, 2, 3, 255, 4, 5, 6, 255];
        let mut out = Vec::new();
        rows(&src, 4, true, true, &mut out);
        assert_eq!(out, [6, 5, 4, 255, 3, 2, 1, 255]);
        rows(&src, 4, false, false, &mut out);
        assert_eq!(out, src);
    }

    #[test]
    fn ten_bit_formats_are_turned_down() {
        assert_eq!(swaps(wl_shm::Format::Xrgb2101010), None);
        assert!(!card_format(u32::from_le_bytes(*b"XR30")));
        assert!(card_format(u32::from_le_bytes(*b"XR24")));
    }
}
