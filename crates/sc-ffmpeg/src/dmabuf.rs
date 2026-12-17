//! The picture straight from the compositor's DMA-BUF to the VA-API encoder,
//! without passing through memory: the buffer is mapped as a VA surface and
//! the graphics card's video processor turns it into NV12 (and scales it, if
//! asked), the same way `ffmpeg -f kmsgrab ... -vf hwmap,scale_vaapi` does.

use crate::{Error, Result};
use ffmpeg_next::ffi;
use sc_core::capture::DmaFrame;
use std::ffi::CString;
use std::os::fd::AsRawFd;
use std::ptr;
use std::sync::Arc;

// <libavutil/hwcontext_drm.h>, which the bindings leave out.
const AV_DRM_MAX_PLANES: usize = 4;

#[repr(C)]
#[derive(Clone, Copy)]
struct DrmObject {
    fd: i32,
    size: usize,
    format_modifier: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DrmPlane {
    object_index: i32,
    offset: isize,
    pitch: isize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DrmLayer {
    format: u32,
    nb_planes: i32,
    planes: [DrmPlane; AV_DRM_MAX_PLANES],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DrmFrame {
    nb_objects: i32,
    objects: [DrmObject; AV_DRM_MAX_PLANES],
    nb_layers: i32,
    layers: [DrmLayer; AV_DRM_MAX_PLANES],
}

/// The descriptor FFmpeg reads, and the buffer it describes, kept alive until
/// FFmpeg lets go of the frame.
struct Held {
    desc: DrmFrame,
    _frame: Arc<DmaFrame>,
}

unsafe extern "C" fn free_held(opaque: *mut std::ffi::c_void, _data: *mut u8) {
    drop(Box::from_raw(opaque as *mut Held));
}

fn sw_format(fourcc: u32) -> Option<ffi::AVPixelFormat> {
    use ffi::AVPixelFormat as P;
    Some(match &fourcc.to_le_bytes() {
        b"XR24" => P::AV_PIX_FMT_BGR0,
        b"AR24" => P::AV_PIX_FMT_BGRA,
        b"XB24" => P::AV_PIX_FMT_RGB0,
        b"AB24" => P::AV_PIX_FMT_RGBA,
        _ => return None,
    })
}

fn av(code: i32, ctx: &'static str) -> Result<()> {
    if code < 0 {
        Err(Error::Av { code, ctx })
    } else {
        Ok(())
    }
}

/// One capture size and format in, VA-API NV12 surfaces of the encoder's size
/// out.
pub struct Importer {
    graph: *mut ffi::AVFilterGraph,
    src: *mut ffi::AVFilterContext,
    sink: *mut ffi::AVFilterContext,
    drm_frames: *mut ffi::AVBufferRef,
    drm_device: *mut ffi::AVBufferRef,
    /// What this importer was built for: (fourcc, width, height).
    pub key: (u32, u32, u32),
}

unsafe impl Send for Importer {}

impl Importer {
    /// `vaapi` is the encoder's device, so the surfaces that come out are ones
    /// it can encode.
    pub fn new(
        vaapi: *mut ffi::AVBufferRef,
        fourcc: u32,
        width: u32,
        height: u32,
        out_w: u32,
        out_h: u32,
    ) -> Result<Self> {
        let sw = sw_format(fourcc).ok_or_else(|| Error::Ffmpeg("unknown DMA-BUF format".into()))?;
        let mut me = Self {
            graph: ptr::null_mut(),
            src: ptr::null_mut(),
            sink: ptr::null_mut(),
            drm_frames: ptr::null_mut(),
            drm_device: ptr::null_mut(),
            key: (fourcc, width, height),
        };
        unsafe {
            av(
                ffi::av_hwdevice_ctx_create_derived(
                    &mut me.drm_device,
                    ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_DRM,
                    vaapi,
                    0,
                ),
                "derive DRM device",
            )?;
            me.drm_frames = ffi::av_hwframe_ctx_alloc(me.drm_device);
            if me.drm_frames.is_null() {
                return Err(Error::Ffmpeg("av_hwframe_ctx_alloc(drm)".into()));
            }
            let fc = (*me.drm_frames).data as *mut ffi::AVHWFramesContext;
            (*fc).format = ffi::AVPixelFormat::AV_PIX_FMT_DRM_PRIME;
            (*fc).sw_format = sw;
            (*fc).width = width as i32;
            (*fc).height = height as i32;
            av(ffi::av_hwframe_ctx_init(me.drm_frames), "DRM frames")?;

            me.graph = ffi::avfilter_graph_alloc();
            if me.graph.is_null() {
                return Err(Error::Ffmpeg("avfilter_graph_alloc".into()));
            }
            me.src = ffi::avfilter_graph_alloc_filter(
                me.graph,
                ffi::avfilter_get_by_name(c"buffer".as_ptr()),
                c"in".as_ptr(),
            );
            if me.src.is_null() {
                return Err(Error::Ffmpeg("buffer source".into()));
            }
            let par = ffi::av_buffersrc_parameters_alloc();
            if par.is_null() {
                return Err(Error::Ffmpeg("buffer source parameters".into()));
            }
            (*par).format = ffi::AVPixelFormat::AV_PIX_FMT_DRM_PRIME as i32;
            (*par).width = width as i32;
            (*par).height = height as i32;
            (*par).time_base = ffi::AVRational {
                num: 1,
                den: 1_000_000,
            };
            (*par).sample_aspect_ratio = ffi::AVRational { num: 1, den: 1 };
            (*par).hw_frames_ctx = me.drm_frames;
            let rc = ffi::av_buffersrc_parameters_set(me.src, par);
            ffi::av_free(par as *mut _);
            av(rc, "buffer source parameters")?;
            av(ffi::avfilter_init_str(me.src, ptr::null()), "buffer source")?;
            av(
                ffi::avfilter_graph_create_filter(
                    &mut me.sink,
                    ffi::avfilter_get_by_name(c"buffersink".as_ptr()),
                    c"out".as_ptr(),
                    ptr::null(),
                    ptr::null_mut(),
                    me.graph,
                ),
                "buffer sink",
            )?;

            // Limited range BT.709, as the encoder is told.
            let desc = CString::new(format!(
                "hwmap=mode=read,scale_vaapi=w={out_w}:h={out_h}:format=nv12:out_range=tv:out_color_matrix=bt709"
            ))
            .unwrap();
            let mut outputs = ffi::avfilter_inout_alloc();
            let mut inputs = ffi::avfilter_inout_alloc();
            (*outputs).name = ffi::av_strdup(c"in".as_ptr());
            (*outputs).filter_ctx = me.src;
            (*outputs).pad_idx = 0;
            (*inputs).name = ffi::av_strdup(c"out".as_ptr());
            (*inputs).filter_ctx = me.sink;
            (*inputs).pad_idx = 0;
            let rc = ffi::avfilter_graph_parse_ptr(
                me.graph,
                desc.as_ptr(),
                &mut inputs,
                &mut outputs,
                ptr::null_mut(),
            );
            ffi::avfilter_inout_free(&mut inputs);
            ffi::avfilter_inout_free(&mut outputs);
            av(rc, "filter graph")?;
            // Map onto the encoder's own VA-API connection: surfaces from
            // another one would reach the encoder empty.
            for i in 0..(*me.graph).nb_filters as usize {
                let f = *(*me.graph).filters.add(i);
                if (*f).hw_device_ctx.is_null() {
                    (*f).hw_device_ctx = ffi::av_buffer_ref(vaapi);
                }
            }
            av(
                ffi::avfilter_graph_config(me.graph, ptr::null_mut()),
                "filter graph config",
            )?;
        }
        Ok(me)
    }

    /// The buffer as an NV12 VA surface. The caller owns the returned frame.
    pub fn convert(&mut self, frame: &Arc<DmaFrame>, pts: i64) -> Result<*mut ffi::AVFrame> {
        let mut desc = DrmFrame {
            nb_objects: 1,
            objects: [DrmObject {
                fd: -1,
                size: 0,
                format_modifier: 0,
            }; AV_DRM_MAX_PLANES],
            nb_layers: 1,
            layers: [DrmLayer {
                format: 0,
                nb_planes: 0,
                planes: [DrmPlane {
                    object_index: 0,
                    offset: 0,
                    pitch: 0,
                }; AV_DRM_MAX_PLANES],
            }; AV_DRM_MAX_PLANES],
        };
        desc.objects[0] = DrmObject {
            fd: frame.fd.as_raw_fd(),
            size: frame.size as usize,
            format_modifier: frame.modifier,
        };
        desc.layers[0].format = frame.fourcc;
        desc.layers[0].nb_planes = 1;
        desc.layers[0].planes[0] = DrmPlane {
            object_index: 0,
            offset: frame.offset as isize,
            pitch: frame.stride as isize,
        };
        let held = Box::into_raw(Box::new(Held {
            desc,
            _frame: frame.clone(),
        }));
        unsafe {
            let data = ptr::addr_of_mut!((*held).desc) as *mut u8;
            let buf = ffi::av_buffer_create(
                data,
                std::mem::size_of::<DrmFrame>(),
                Some(free_held),
                held as *mut _,
                0,
            );
            if buf.is_null() {
                drop(Box::from_raw(held));
                return Err(Error::Ffmpeg("av_buffer_create".into()));
            }
            let mut f = ffi::av_frame_alloc();
            (*f).format = ffi::AVPixelFormat::AV_PIX_FMT_DRM_PRIME as i32;
            (*f).width = frame.width as i32;
            (*f).height = frame.height as i32;
            (*f).data[0] = data;
            (*f).buf[0] = buf;
            (*f).hw_frames_ctx = ffi::av_buffer_ref(self.drm_frames);
            (*f).pts = pts;
            let rc = ffi::av_buffersrc_add_frame_flags(self.src, f, 0);
            ffi::av_frame_free(&mut f);
            av(rc, "send to the video processor")?;
            let mut out = ffi::av_frame_alloc();
            let rc = ffi::av_buffersink_get_frame(self.sink, out);
            if rc < 0 {
                ffi::av_frame_free(&mut out);
                return Err(Error::Av {
                    code: rc,
                    ctx: "take from the video processor",
                });
            }
            Ok(out)
        }
    }
}

impl Drop for Importer {
    fn drop(&mut self) {
        unsafe {
            if !self.graph.is_null() {
                ffi::avfilter_graph_free(&mut self.graph);
            }
            if !self.drm_frames.is_null() {
                ffi::av_buffer_unref(&mut self.drm_frames);
            }
            if !self.drm_device.is_null() {
                ffi::av_buffer_unref(&mut self.drm_device);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Encoder, Mp4Muxer};
    use sc_core::encode::{Codec, Wanted};
    use std::os::fd::BorrowedFd;

    const W: u32 = 1280;
    const H: u32 = 720;

    /// A real DMA-BUF: a VA surface holding red on the left and blue on the
    /// right, exported the way a compositor shares its buffers. Kept frames
    /// must outlive the returned descriptor.
    unsafe fn painted_buffer(
        dev: *mut ffi::AVBufferRef,
    ) -> Option<(
        DmaFrame,
        *mut ffi::AVFrame,
        *mut ffi::AVFrame,
        *mut ffi::AVBufferRef,
    )> {
        let frames = ffi::av_hwframe_ctx_alloc(dev);
        let fc = (*frames).data as *mut ffi::AVHWFramesContext;
        (*fc).format = ffi::AVPixelFormat::AV_PIX_FMT_VAAPI;
        (*fc).sw_format = ffi::AVPixelFormat::AV_PIX_FMT_BGR0;
        (*fc).width = W as i32;
        (*fc).height = H as i32;
        (*fc).initial_pool_size = 2;
        if ffi::av_hwframe_ctx_init(frames) < 0 {
            return None;
        }
        let hw = ffi::av_frame_alloc();
        if ffi::av_hwframe_get_buffer(frames, hw, 0) < 0 {
            return None;
        }
        let mut sw = ffi::av_frame_alloc();
        (*sw).format = ffi::AVPixelFormat::AV_PIX_FMT_BGR0 as i32;
        (*sw).width = W as i32;
        (*sw).height = H as i32;
        ffi::av_frame_get_buffer(sw, 0);
        let ls = (*sw).linesize[0] as usize;
        for y in 0..H as usize {
            let row = std::slice::from_raw_parts_mut((*sw).data[0].add(y * ls), W as usize * 4);
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *px = if x < W as usize / 2 {
                    [0, 0, 255, 255]
                } else {
                    [255, 0, 0, 255]
                };
            }
        }
        let rc = ffi::av_hwframe_transfer_data(hw, sw, 0);
        ffi::av_frame_free(&mut sw);
        if rc < 0 {
            return None;
        }
        let drm = ffi::av_frame_alloc();
        (*drm).format = ffi::AVPixelFormat::AV_PIX_FMT_DRM_PRIME as i32;
        if ffi::av_hwframe_map(drm, hw, ffi::AV_HWFRAME_MAP_READ as i32) < 0 {
            return None;
        }
        let d = &*((*drm).data[0] as *const DrmFrame);
        if d.nb_layers != 1 || d.layers[0].nb_planes != 1 {
            return None;
        }
        let p = d.layers[0].planes[0];
        let o = d.objects[p.object_index as usize];
        let frame = DmaFrame {
            fd: BorrowedFd::borrow_raw(o.fd).try_clone_to_owned().ok()?,
            fourcc: d.layers[0].format,
            modifier: o.format_modifier,
            offset: p.offset as u32,
            stride: p.pitch as u32,
            size: o.size as u32,
            width: W,
            height: H,
        };
        Some((frame, hw, drm, frames))
    }

    fn thread_cpu() -> std::time::Duration {
        let mut t = libc_timespec { s: 0, ns: 0 };
        unsafe { clock_gettime(3, &mut t) }; // CLOCK_THREAD_CPUTIME_ID
        std::time::Duration::new(t.s as u64, t.ns as u32)
    }
    #[repr(C)]
    struct libc_timespec {
        s: i64,
        ns: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(id: i32, t: *mut libc_timespec) -> i32;
    }

    #[test]
    fn a_dmabuf_is_encoded_on_the_graphics_card_with_the_right_colours() {
        let want = Wanted {
            codec: Codec::H264,
            width: W,
            height: H,
            fps: 60,
            bitrate_kbps: 8000,
            gop_frames: 120,
        };
        let Ok(mut enc) = Encoder::in_memory(want, false) else {
            eprintln!("no encoder; skipped");
            return;
        };
        if !enc.takes_dmabuf() {
            eprintln!("not VA-API; skipped");
            return;
        }
        let Some((frame, mut hw, mut drm, mut frames)) = (unsafe { painted_buffer(enc.device()) })
        else {
            eprintln!("can't make a DMA-BUF here; skipped");
            return;
        };
        eprintln!(
            "buffer {} modifier {:#x} pitch {}",
            String::from_utf8_lossy(&frame.fourcc.to_le_bytes()),
            frame.modifier,
            frame.stride
        );
        let frame = Arc::new(frame);
        let dir = std::env::temp_dir().join(format!("sc-dmabuf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.mp4");
        let mut mux = Mp4Muxer::from_params(&path, &enc.codec_params().unwrap()).unwrap();
        let (n, t, cpu) = (180, std::time::Instant::now(), thread_cpu());
        for i in 0..n {
            for p in enc.push_dmabuf(&frame, i * 16_666_667).unwrap() {
                mux.write(&p).unwrap();
            }
        }
        let (wall, cpu) = (t.elapsed(), thread_cpu() - cpu);
        for p in enc.flush().unwrap() {
            mux.write(&p).unwrap();
        }
        mux.finish().unwrap();
        eprintln!(
            "per frame: {:.2} ms wall, {:.3} ms CPU",
            wall.as_secs_f64() * 1000.0 / n as f64,
            cpu.as_secs_f64() * 1000.0 / n as f64
        );
        let (w, h, rgb) = crate::frame_at(&path, 1.0, 160).unwrap();
        let at = |x: u32, y: u32| {
            let i = ((y * w + x) * 3) as usize;
            [rgb[i], rgb[i + 1], rgb[i + 2]]
        };
        let (left, right) = (at(w / 4, h / 2), at(w * 3 / 4, h / 2));
        eprintln!("left {left:?} right {right:?}");
        assert!(
            left[0] > 200 && left[2] < 60,
            "left should be red: {left:?}"
        );
        assert!(
            right[2] > 200 && right[0] < 60,
            "right should be blue: {right:?}"
        );
        unsafe {
            ffi::av_frame_free(&mut drm);
            ffi::av_frame_free(&mut hw);
            ffi::av_buffer_unref(&mut frames);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
