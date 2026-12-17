use crate::{Error, Result};
use ffmpeg_next::ffi;
use std::ptr;

/// A VA-API device. Made from a DRM render node where possible, so DMA-BUFs
/// from the compositor can be brought onto it (FFmpeg only derives a DRM
/// device back from a VA-API one that came from DRM).
pub fn create_vaapi_device() -> Result<*mut ffi::AVBufferRef> {
    if let Some(dev) = from_render_node() {
        return Ok(dev);
    }
    unsafe {
        let mut dev: *mut ffi::AVBufferRef = ptr::null_mut();
        let rc = ffi::av_hwdevice_ctx_create(
            &mut dev,
            ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI,
            ptr::null(),
            ptr::null_mut(),
            0,
        );
        if rc < 0 || dev.is_null() {
            return Err(Error::Av {
                code: rc,
                ctx: "av_hwdevice_ctx_create(vaapi)",
            });
        }
        Ok(dev)
    }
}

fn render_nodes() -> Vec<std::path::PathBuf> {
    let mut nodes: Vec<_> = std::fs::read_dir("/dev/dri")
        .map(|d| {
            d.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("renderD"))
                })
                .collect()
        })
        .unwrap_or_default();
    nodes.sort();
    nodes
}

fn from_render_node() -> Option<*mut ffi::AVBufferRef> {
    for node in render_nodes() {
        let path = std::ffi::CString::new(node.to_str()?).ok()?;
        unsafe {
            let mut drm: *mut ffi::AVBufferRef = ptr::null_mut();
            if ffi::av_hwdevice_ctx_create(
                &mut drm,
                ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_DRM,
                path.as_ptr(),
                ptr::null_mut(),
                0,
            ) < 0
            {
                continue;
            }
            let mut va: *mut ffi::AVBufferRef = ptr::null_mut();
            let rc = ffi::av_hwdevice_ctx_create_derived(
                &mut va,
                ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI,
                drm,
                0,
            );
            // The VA-API device keeps its own reference to the DRM one.
            ffi::av_buffer_unref(&mut drm);
            if rc >= 0 && !va.is_null() {
                return Some(va);
            }
        }
    }
    None
}

pub fn create_hw_frames_ctx(
    device: *mut ffi::AVBufferRef,
    width: i32,
    height: i32,
) -> Result<*mut ffi::AVBufferRef> {
    unsafe {
        let frames = ffi::av_hwframe_ctx_alloc(device);
        if frames.is_null() {
            return Err(Error::Av {
                code: -1,
                ctx: "av_hwframe_ctx_alloc",
            });
        }
        let ctx = (*frames).data as *mut ffi::AVHWFramesContext;
        (*ctx).format = ffi::AVPixelFormat::AV_PIX_FMT_VAAPI;
        (*ctx).sw_format = ffi::AVPixelFormat::AV_PIX_FMT_NV12;
        (*ctx).width = width;
        (*ctx).height = height;
        (*ctx).initial_pool_size = 20;
        let rc = ffi::av_hwframe_ctx_init(frames);
        if rc < 0 {
            let mut f = frames;
            ffi::av_buffer_unref(&mut f);
            return Err(Error::Av {
                code: rc,
                ctx: "av_hwframe_ctx_init",
            });
        }
        Ok(frames)
    }
}
