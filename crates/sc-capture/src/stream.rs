use crate::Slot;
use crate::{Error, Result};
use pipewire as pw;
use pw::{properties::properties, spa};
use sc_core::capture::DmaFrame;
use spa::pod::Pod;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::sync::{Arc, Mutex};

/// DRM_FORMAT_MOD_LINEAR. The only layout offered: every compositor can
/// fill it, VA-API can read it, and memory mapping it gives plain rows, which
/// the fallbacks (screenshots, other encoders) need.
const MOD_LINEAR: i64 = 0;

struct Cap {
    slot: Arc<Mutex<Slot>>,
    ready: Option<crossbeam_channel::Sender<()>>,
    format: spa::param::video::VideoInfoRaw,
    /// The compositor handed us RGB-ordered pixels; swap to BGRA when copying.
    swap_rb: bool,
    /// The format came with a modifier: buffers are DMA-BUFs.
    dmabuf: bool,
    /// The newest DMA-BUF, kept from the compositor until the next one comes,
    /// so it is not drawn over while it is being encoded.
    held: *mut pw::sys::pw_buffer,
}

pub fn run(
    fd: OwnedFd,
    node_id: u32,
    slot: Arc<Mutex<Slot>>,
    ready: crossbeam_channel::Sender<()>,
    stop: pipewire::channel::Receiver<()>,
    offer_dmabuf: bool,
) -> Result<()> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(pwerr)?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(pwerr)?;
    let core = context.connect_fd_rc(fd, None).map_err(pwerr)?;

    let quit = mainloop.clone();
    let _stop = stop.attach(mainloop.loop_(), move |_| quit.quit());

    let data = Cap {
        slot,
        ready: Some(ready),
        format: Default::default(),
        swap_rb: false,
        dmabuf: false,
        held: std::ptr::null_mut(),
    };
    let stream = pw::stream::StreamBox::new(
        &core,
        "sc-capture",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(pwerr)?;

    let _listener = stream
        .add_local_listener_with_user_data(data)
        .param_changed(on_param)
        .process(on_process)
        .register()
        .map_err(pwerr)?;

    connect(&stream, node_id, offer_dmabuf)?;
    mainloop.run();
    Ok(())
}

fn pwerr(e: pw::Error) -> Error {
    Error::Pipewire(e.to_string())
}

fn on_param(stream: &pw::stream::Stream, cap: &mut Cap, id: u32, param: Option<&Pod>) {
    let Some(param) = param else { return };
    if id != spa::param::ParamType::Format.as_raw() {
        return;
    }
    match spa::param::format_utils::parse_format(param) {
        Ok((m, s))
            if m == spa::param::format::MediaType::Video
                && s == spa::param::format::MediaSubtype::Raw => {}
        _ => return,
    }
    if cap.format.parse(param).is_err() {
        return;
    }
    cap.dmabuf = param.as_object().is_ok_and(|o| {
        o.find_prop(spa::utils::Id(
            spa::param::format::FormatProperties::VideoModifier.as_raw(),
        ))
        .is_some()
    });
    let (w, h) = (cap.format.size().width, cap.format.size().height);
    use spa::param::video::VideoFormat as F;
    cap.swap_rb = matches!(cap.format.format(), F::RGBx | F::RGBA);
    // Say which kind of buffer we take.
    let kinds = if cap.dmabuf {
        1 << spa::sys::SPA_DATA_DmaBuf
    } else {
        (1 << spa::sys::SPA_DATA_MemFd) | (1 << spa::sys::SPA_DATA_MemPtr)
    };
    let buffers = spa::pod::Value::Object(spa::pod::Object {
        type_: spa::utils::SpaTypes::ObjectParamBuffers.as_raw(),
        id: spa::param::ParamType::Buffers.as_raw(),
        properties: vec![spa::pod::Property {
            key: spa::sys::SPA_PARAM_BUFFERS_dataType,
            flags: spa::pod::PropertyFlags::empty(),
            value: spa::pod::Value::Int(kinds),
        }],
    });
    if let Some(bytes) = serialize(&buffers) {
        if let Some(pod) = Pod::from_bytes(&bytes) {
            let _ = stream.update_params(&mut [pod]);
        }
    }
    if let Some(tx) = cap.ready.take() {
        let _ = tx.send(());
    }
    tracing::info!(
        width = w,
        height = h,
        dmabuf = cap.dmabuf,
        "capture format negotiated"
    );
}

fn serialize(v: &spa::pod::Value) -> Option<Vec<u8>> {
    spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), v)
        .ok()
        .map(|(c, _)| c.into_inner())
}

/// DRM fourcc for the packed formats we accept.
fn fourcc(f: spa::param::video::VideoFormat) -> Option<u32> {
    use spa::param::video::VideoFormat as F;
    let code = |s: &[u8; 4]| u32::from_le_bytes(*s);
    Some(match f {
        F::BGRx => code(b"XR24"),
        F::BGRA => code(b"AR24"),
        F::RGBx => code(b"XB24"),
        F::RGBA => code(b"AB24"),
        _ => return None,
    })
}

fn on_process(stream: &pw::stream::Stream, cap: &mut Cap) {
    if cap.dmabuf {
        take_dmabuf(stream, cap);
        return;
    }
    let Some(mut buf) = stream.dequeue_buffer() else {
        return;
    };
    let datas = buf.datas_mut();
    let Some(d) = datas.first_mut() else { return };
    let chunk = d.chunk();
    let (size, stride, offset) = (
        chunk.size() as usize,
        chunk.stride() as u32,
        chunk.offset() as usize,
    );
    let Some(bytes) = d.data() else { return };
    if bytes.len() < offset + size {
        return;
    }
    let (w, h) = (cap.format.size().width, cap.format.size().height);
    let pixels = &bytes[offset..offset + size];
    // Never block the PipeWire thread: take the lock, copy, leave.
    let mut s = cap.slot.lock().unwrap();
    s.dma = None;
    s.data.clear();
    s.data.extend_from_slice(pixels);
    if cap.swap_rb {
        for px in s.data.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
    }
    s.width = w;
    s.height = h;
    s.stride = if stride == 0 { w * 4 } else { stride };
    s.has_frame = true;
    s.serial += 1;
}

/// Keep the newest DMA-BUF (and hand back the one before it). The picture is
/// not copied: the encoder reads it on the graphics card.
fn take_dmabuf(stream: &pw::stream::Stream, cap: &mut Cap) {
    // Safety: the buffer comes from this stream and is given back to it
    // exactly once, here or when the next one arrives.
    unsafe {
        let pwbuf = stream.dequeue_raw_buffer();
        if pwbuf.is_null() {
            return;
        }
        let frame = dma_frame(pwbuf, &cap.format);
        if frame.is_none() {
            stream.queue_raw_buffer(pwbuf);
            return;
        }
        if !cap.held.is_null() {
            stream.queue_raw_buffer(cap.held);
        }
        cap.held = pwbuf;
        let (w, h) = (cap.format.size().width, cap.format.size().height);
        let frame = frame.map(Arc::new);
        let mut s = cap.slot.lock().unwrap();
        s.data.clear();
        s.dma = frame;
        s.width = w;
        s.height = h;
        s.stride = s.dma.as_ref().map_or(w * 4, |d| d.stride);
        s.has_frame = true;
        s.serial += 1;
    }
}

/// # Safety
/// `pwbuf` must be a buffer dequeued from a live stream.
unsafe fn dma_frame(
    pwbuf: *mut pw::sys::pw_buffer,
    format: &spa::param::video::VideoInfoRaw,
) -> Option<DmaFrame> {
    let buf = (*pwbuf).buffer;
    if buf.is_null() || (*buf).n_datas < 1 {
        return None;
    }
    let d = &*(*buf).datas;
    if d.type_ != spa::sys::SPA_DATA_DmaBuf || d.fd < 0 || d.chunk.is_null() {
        return None;
    }
    let chunk = &*d.chunk;
    // A chunk flagged corrupted holds no usable picture.
    if chunk.flags & spa::sys::SPA_CHUNK_FLAG_CORRUPTED as i32 != 0 {
        return None;
    }
    let fd = BorrowedFd::borrow_raw(d.fd as i32)
        .try_clone_to_owned()
        .ok()?;
    let (w, h) = (format.size().width, format.size().height);
    let stride = if chunk.stride > 0 {
        chunk.stride as u32
    } else {
        w * 4
    };
    Some(DmaFrame {
        fd,
        fourcc: fourcc(format.format())?,
        modifier: format.modifier(),
        offset: chunk.offset,
        stride,
        size: d.maxsize.max(chunk.offset + stride * h),
        width: w,
        height: h,
    })
}

fn connect(stream: &pw::stream::StreamBox, node_id: u32, offer_dmabuf: bool) -> Result<()> {
    let shm = serialize(&format_value(false)).ok_or_else(|| Error::Pipewire("bad pod".into()))?;
    let dma = serialize(&format_value(true)).ok_or_else(|| Error::Pipewire("bad pod".into()))?;
    fn pod(b: &[u8]) -> Result<&Pod> {
        Pod::from_bytes(b).ok_or_else(|| Error::Pipewire("bad pod".into()))
    }
    // The first offer is preferred: the DMA-BUF one, when the encoder can use it.
    let mut params = if offer_dmabuf {
        vec![pod(&dma)?, pod(&shm)?]
    } else {
        vec![pod(&shm)?]
    };
    stream
        .connect(
            spa::utils::Direction::Input,
            Some(node_id),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(pwerr)?;
    Ok(())
}

/// Accept the common packed RGB formats, in memory or (with `dmabuf`) as a
/// linear DMA-BUF.
fn format_value(dmabuf: bool) -> spa::pod::Value {
    let mut obj = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        spa::param::ParamType::EnumFormat,
        spa::pod::property!(
            spa::param::format::FormatProperties::MediaType,
            Id,
            spa::param::format::MediaType::Video
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::MediaSubtype,
            Id,
            spa::param::format::MediaSubtype::Raw
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            spa::param::video::VideoFormat::BGRx,
            spa::param::video::VideoFormat::RGBx,
            spa::param::video::VideoFormat::BGRA,
            spa::param::video::VideoFormat::RGBA
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            spa::utils::Rectangle {
                width: 1920,
                height: 1080
            },
            spa::utils::Rectangle {
                width: 1,
                height: 1
            },
            spa::utils::Rectangle {
                width: 7680,
                height: 4320
            }
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            spa::utils::Fraction { num: 60, denom: 1 },
            spa::utils::Fraction { num: 0, denom: 1 },
            spa::utils::Fraction { num: 240, denom: 1 }
        ),
    );
    if dmabuf {
        obj.properties.push(spa::pod::Property {
            key: spa::param::format::FormatProperties::VideoModifier.as_raw(),
            flags: spa::pod::PropertyFlags::MANDATORY,
            value: spa::pod::Value::Long(MOD_LINEAR),
        });
    }
    spa::pod::Value::Object(obj)
}
