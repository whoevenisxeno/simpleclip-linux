use crate::hw;
use crate::{Error, Result};
use ffmpeg_next::ffi;
use sc_core::encode::{Codec, EncodedPacket, EncoderKind, Wanted};
use sc_core::time::Timestamp;
use std::ffi::CString;
use std::ptr;

const TIMEBASE_HZ: i64 = 1_000_000;

pub struct Encoder {
    ctx: *mut ffi::AVCodecContext,
    device: *mut ffi::AVBufferRef,
    frames: *mut ffi::AVBufferRef,
    width: i32,
    height: i32,
    base_ns: Option<i64>,
    kind: EncoderKind,
    name: &'static str,
    key_every_us: i64,
    last_key_us: Option<i64>,
    bgra: bool,
    import: Option<crate::dmabuf::Importer>,
}

unsafe impl Send for Encoder {}

impl Encoder {
    /// An H.264 encoder fed from ordinary memory.
    pub fn new(
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        gop_frames: u32,
        gpu_convert: bool,
    ) -> Result<Self> {
        let want = Wanted {
            codec: Codec::H264,
            width,
            height,
            fps,
            bitrate_kbps,
            gop_frames,
        };
        Self::in_memory(want, gpu_convert)
    }

    pub fn in_memory(want: Wanted, gpu_convert: bool) -> Result<Self> {
        crate::init()?;
        let mut last_err = Error::NoEncoder {
            codec: crate::codec_name(want.codec),
        };
        let forced = std::env::var("SC_ENCODER").ok();
        for &(kind, name) in crate::encode_order(want.codec) {
            if forced.as_deref().is_some_and(|f| f != name) {
                continue;
            }
            let modes: &[bool] = if gpu_convert && bgra_capable(kind) {
                &[true, false]
            } else {
                &[false]
            };
            for &bgra in modes {
                let mut enc = Self::closed(kind, name, want, bgra);
                match unsafe { enc.try_open(want) } {
                    Ok(()) => {
                        tracing::info!(encoder = name, bgra, "video encoder opened");
                        return Ok(enc);
                    }
                    Err(e) => {
                        tracing::debug!(encoder = name, bgra, error = %e, "encoder unavailable");
                        enc.cleanup();
                        last_err = e;
                    }
                }
            }
        }
        Err(last_err)
    }

    fn closed(kind: EncoderKind, name: &'static str, want: Wanted, bgra: bool) -> Self {
        Self {
            ctx: ptr::null_mut(),
            device: ptr::null_mut(),
            frames: ptr::null_mut(),
            width: want.width as i32,
            height: want.height as i32,
            base_ns: None,
            kind,
            name,
            key_every_us: key_every_us(want.gop_frames, want.fps),
            last_key_us: None,
            bgra,
            import: None,
        }
    }

    /// Whether the frame at `pts_us` should start afresh. Counted in time, not
    /// frames, so clips can still be cut anywhere when frames are far apart.
    fn key_due(&mut self, pts_us: i64) -> bool {
        let due = self
            .last_key_us
            .is_none_or(|last| pts_us - last >= self.key_every_us);
        if due {
            self.last_key_us = Some(pts_us);
        }
        due
    }

    pub fn kind(&self) -> EncoderKind {
        self.kind
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn takes_bgra(&self) -> bool {
        self.bgra
    }

    #[cfg(test)]
    pub(crate) fn device(&self) -> *mut ffi::AVBufferRef {
        self.device
    }

    /// Whether DMA-BUF pictures can go straight to this encoder.
    pub fn takes_dmabuf(&self) -> bool {
        self.kind == EncoderKind::Vaapi && !self.device.is_null()
    }

    /// Whether this machine records from DMA-BUFs: a VA-API encoder opens and
    /// the video processor can be set up. Asked before capture starts, so the
    /// compositor is only offered DMA-BUFs when they will be used.
    pub fn dmabuf_works(codec: Codec) -> bool {
        if std::env::var_os("SC_NO_DMABUF").is_some() {
            return false;
        }
        let want = Wanted {
            codec,
            width: 256,
            height: 144,
            fps: 30,
            bitrate_kbps: 1000,
            gop_frames: 60,
        };
        let Ok(enc) = Self::in_memory(want, false) else {
            return false;
        };
        if !enc.takes_dmabuf() {
            return false;
        }
        let xr24 = u32::from_le_bytes(*b"XR24");
        match crate::dmabuf::Importer::new(enc.device, xr24, 256, 144, 256, 144) {
            Ok(_) => true,
            Err(e) => {
                tracing::info!(error = %e, "DMA-BUF capture unavailable");
                false
            }
        }
    }

    /// Encode a DMA-BUF picture without it leaving the graphics card.
    pub fn push_dmabuf(
        &mut self,
        frame: &std::sync::Arc<sc_core::capture::DmaFrame>,
        pts_nanos: i64,
    ) -> Result<Vec<EncodedPacket>> {
        if !self.takes_dmabuf() {
            return Err(Error::Ffmpeg("this encoder can't take DMA-BUFs".into()));
        }
        let base = *self.base_ns.get_or_insert(pts_nanos);
        let pts = (pts_nanos - base) / (1_000_000_000 / TIMEBASE_HZ);
        let key = (frame.fourcc, frame.width, frame.height);
        if self.import.as_ref().is_none_or(|i| i.key != key) {
            self.import = None;
            self.import = Some(crate::dmabuf::Importer::new(
                self.device,
                frame.fourcc,
                frame.width,
                frame.height,
                self.width as u32,
                self.height as u32,
            )?);
        }
        let import = self.import.as_mut().unwrap();
        let mut hw = import.convert(frame, pts)?;
        unsafe {
            if self.key_due(pts) {
                (*hw).pict_type = ffi::AVPictureType::AV_PICTURE_TYPE_I;
            }
            (*hw).pts = pts;
            let rc = ffi::avcodec_send_frame(self.ctx, hw);
            ffi::av_frame_free(&mut hw);
            if rc < 0 {
                return Err(Error::Av {
                    code: rc,
                    ctx: "avcodec_send_frame",
                });
            }
            self.drain()
        }
    }
}

impl Encoder {
    unsafe fn try_open(&mut self, want: Wanted) -> Result<()> {
        if self.kind == EncoderKind::Vaapi {
            self.device = hw::create_vaapi_device()?;
            self.frames = hw::create_hw_frames_ctx(self.device, self.width, self.height)?;
        }
        self.open(want)
    }

    unsafe fn open(&mut self, want: Wanted) -> Result<()> {
        let (fps, bitrate, gop) = (
            want.fps as i32,
            i64::from(want.bitrate_kbps),
            want.gop_frames as i32,
        );
        let cname = CString::new(self.name).unwrap();
        let codec = ffi::avcodec_find_encoder_by_name(cname.as_ptr());
        if codec.is_null() {
            return Err(Error::NoEncoder { codec: self.name });
        }
        self.ctx = ffi::avcodec_alloc_context3(codec);
        if self.ctx.is_null() {
            return Err(Error::Av {
                code: -1,
                ctx: "avcodec_alloc_context3",
            });
        }
        let c = &mut *self.ctx;
        c.width = self.width;
        c.height = self.height;
        c.time_base = ffi::AVRational {
            num: 1,
            den: TIMEBASE_HZ as i32,
        };
        c.framerate = ffi::AVRational { num: fps, den: 1 };
        c.pix_fmt = if self.bgra {
            bgra_format(self.kind)
        } else if self.frames.is_null() {
            ffi::AVPixelFormat::AV_PIX_FMT_NV12
        } else {
            ffi::AVPixelFormat::AV_PIX_FMT_VAAPI
        };
        if want.codec == Codec::Hevc {
            // The tag players outside ffmpeg expect in an MP4.
            c.codec_tag = u32::from_le_bytes(*b"hvc1");
        }
        c.bit_rate = bitrate * 1000;
        c.gop_size = gop;
        c.max_b_frames = 0;
        if !self.frames.is_null() {
            c.hw_frames_ctx = ffi::av_buffer_ref(self.frames);
        }
        c.flags |= ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
        c.rc_max_rate = bitrate * 1000;
        c.rc_buffer_size = (bitrate * 1000) as i32;
        c.colorspace = ffi::AVColorSpace::AVCOL_SPC_BT709;
        c.color_primaries = ffi::AVColorPrimaries::AVCOL_PRI_BT709;
        c.color_trc = ffi::AVColorTransferCharacteristic::AVCOL_TRC_BT709;
        c.color_range = ffi::AVColorRange::AVCOL_RANGE_MPEG;
        let mut opts = ptr::null_mut();
        for (k, v) in encoder_options(self.kind, self.name) {
            let (k, v) = (CString::new(*k).unwrap(), CString::new(*v).unwrap());
            ffi::av_dict_set(&mut opts, k.as_ptr(), v.as_ptr(), 0);
        }
        let rc = ffi::avcodec_open2(self.ctx, codec, &mut opts);
        ffi::av_dict_free(&mut opts);
        if rc < 0 {
            return Err(Error::Av {
                code: rc,
                ctx: "avcodec_open2",
            });
        }
        Ok(())
    }
}

fn bgra_capable(kind: EncoderKind) -> bool {
    kind == EncoderKind::Nvenc
}

fn bgra_format(kind: EncoderKind) -> ffi::AVPixelFormat {
    match kind {
        EncoderKind::Nvenc => ffi::AVPixelFormat::AV_PIX_FMT_BGR0,
        _ => ffi::AVPixelFormat::AV_PIX_FMT_BGRA,
    }
}

fn encoder_options(kind: EncoderKind, name: &str) -> &'static [(&'static str, &'static str)] {
    match kind {
        EncoderKind::Nvenc => &[
            ("preset", "p4"),
            ("tune", "ll"),
            ("rc", "cbr"),
            ("zerolatency", "1"),
            ("forced-idr", "1"),
        ],
        EncoderKind::Amf => &[
            ("usage", "lowlatency"),
            ("quality", "balanced"),
            ("rc", "cbr"),
            ("forced_idr", "1"),
        ],
        EncoderKind::Qsv => &[("preset", "veryfast"), ("look_ahead", "0")],
        EncoderKind::Software if name == "libx264" => {
            &[("preset", "veryfast"), ("tune", "zerolatency")]
        }
        EncoderKind::Software => &[],
        EncoderKind::Vaapi => &[],
    }
}

impl Encoder {
    pub fn push_nv12(&mut self, nv12: &[u8], pts_nanos: i64) -> Result<Vec<EncodedPacket>> {
        let base = *self.base_ns.get_or_insert(pts_nanos);
        let pts_us = (pts_nanos - base) / (1_000_000_000 / TIMEBASE_HZ);
        unsafe { self.upload(nv12, pts_us) }
    }

    pub fn push_bgra(
        &mut self,
        bgra: &[u8],
        stride: usize,
        pts_nanos: i64,
    ) -> Result<Vec<EncodedPacket>> {
        let base = *self.base_ns.get_or_insert(pts_nanos);
        let pts = (pts_nanos - base) / (1_000_000_000 / TIMEBASE_HZ);
        let (w, h) = (self.width as usize, self.height as usize);
        if !self.bgra || bgra.len() < stride * h || stride < w * 4 {
            return Err(Error::Ffmpeg("bad BGRA frame".into()));
        }
        unsafe {
            let mut frame = ffi::av_frame_alloc();
            (*frame).format = bgra_format(self.kind) as i32;
            (*frame).width = self.width;
            (*frame).height = self.height;
            if ffi::av_frame_get_buffer(frame, 0) < 0 {
                ffi::av_frame_free(&mut frame);
                return Err(Error::Av {
                    code: -1,
                    ctx: "av_frame_get_buffer",
                });
            }
            let dst_stride = (*frame).linesize[0] as usize;
            for row in 0..h {
                ptr::copy_nonoverlapping(
                    bgra[row * stride..].as_ptr(),
                    (*frame).data[0].add(row * dst_stride),
                    w * 4,
                );
            }
            if self.key_due(pts) {
                (*frame).pict_type = ffi::AVPictureType::AV_PICTURE_TYPE_I;
            }
            (*frame).pts = pts;
            let rc = ffi::avcodec_send_frame(self.ctx, frame);
            ffi::av_frame_free(&mut frame);
            if rc < 0 {
                return Err(Error::Av {
                    code: rc,
                    ctx: "avcodec_send_frame",
                });
            }
            self.drain()
        }
    }

    unsafe fn upload(&mut self, nv12: &[u8], pts: i64) -> Result<Vec<EncodedPacket>> {
        let (w, h) = (self.width as usize, self.height as usize);
        if nv12.len() < w * h + w * h / 2 {
            return Err(Error::Ffmpeg("short NV12 frame".into()));
        }
        let sw = ffi::av_frame_alloc();
        let hw = ffi::av_frame_alloc();
        let r = self.fill_send(sw, hw, nv12, pts);
        let (mut sw, mut hw) = (sw, hw);
        ffi::av_frame_free(&mut sw);
        ffi::av_frame_free(&mut hw);
        r
    }

    pub fn flush(&mut self) -> Result<Vec<EncodedPacket>> {
        unsafe {
            ffi::avcodec_send_frame(self.ctx, ptr::null());
            self.drain()
        }
    }
}

impl Encoder {
    unsafe fn fill_send(
        &mut self,
        sw: *mut ffi::AVFrame,
        hw: *mut ffi::AVFrame,
        nv12: &[u8],
        pts: i64,
    ) -> Result<Vec<EncodedPacket>> {
        (*sw).format = ffi::AVPixelFormat::AV_PIX_FMT_NV12 as i32;
        (*sw).width = self.width;
        (*sw).height = self.height;
        if ffi::av_frame_get_buffer(sw, 0) < 0 {
            return Err(Error::Av {
                code: -1,
                ctx: "av_frame_get_buffer",
            });
        }
        let (w, h) = (self.width as usize, self.height as usize);
        copy_plane(
            (*sw).data[0],
            (*sw).linesize[0] as usize,
            &nv12[..w * h],
            w,
            h,
        );
        copy_plane(
            (*sw).data[1],
            (*sw).linesize[1] as usize,
            &nv12[w * h..],
            w,
            h / 2,
        );
        if self.frames.is_null() {
            if self.key_due(pts) {
                (*sw).pict_type = ffi::AVPictureType::AV_PICTURE_TYPE_I;
            }
            (*sw).pts = pts;
            let rc = ffi::avcodec_send_frame(self.ctx, sw);
            if rc < 0 {
                return Err(Error::Av {
                    code: rc,
                    ctx: "avcodec_send_frame",
                });
            }
            return self.drain();
        }
        if ffi::av_hwframe_get_buffer(self.frames, hw, 0) < 0 {
            return Err(Error::Av {
                code: -1,
                ctx: "av_hwframe_get_buffer",
            });
        }
        if ffi::av_hwframe_transfer_data(hw, sw, 0) < 0 {
            return Err(Error::Av {
                code: -1,
                ctx: "av_hwframe_transfer_data",
            });
        }
        if self.key_due(pts) {
            (*hw).pict_type = ffi::AVPictureType::AV_PICTURE_TYPE_I;
        }
        (*hw).pts = pts;
        let rc = ffi::avcodec_send_frame(self.ctx, hw);
        if rc < 0 {
            return Err(Error::Av {
                code: rc,
                ctx: "avcodec_send_frame",
            });
        }
        self.drain()
    }
}

/// The time between keyframes, a little under so jitter never skips one.
fn key_every_us(gop_frames: u32, fps: u32) -> i64 {
    let fps = i64::from(fps.max(1));
    i64::from(gop_frames.max(1)) * TIMEBASE_HZ / fps - TIMEBASE_HZ / (2 * fps)
}

unsafe fn copy_plane(dst: *mut u8, dst_stride: usize, src: &[u8], w: usize, rows: usize) {
    for row in 0..rows {
        ptr::copy_nonoverlapping(src[row * w..].as_ptr(), dst.add(row * dst_stride), w);
    }
}

const AVERROR_EAGAIN: i32 = -11;

impl Encoder {
    unsafe fn drain(&mut self) -> Result<Vec<EncodedPacket>> {
        let mut out = Vec::new();
        let base = self.base_ns.unwrap_or(0);
        let mut pkt = ffi::av_packet_alloc();
        loop {
            let rc = ffi::avcodec_receive_packet(self.ctx, pkt);
            if rc == AVERROR_EAGAIN || rc == ffi::AVERROR_EOF {
                break;
            }
            if rc < 0 {
                ffi::av_packet_free(&mut pkt);
                return Err(Error::Av {
                    code: rc,
                    ctx: "avcodec_receive_packet",
                });
            }
            let p = &*pkt;
            let size = p.size as usize;
            let data = std::slice::from_raw_parts(p.data, size).to_vec();
            out.push(EncodedPacket {
                timestamp: Timestamp::from_nanos(base + p.pts * 1000),
                duration: p.duration * 1000,
                keyframe: p.flags & ffi::AV_PKT_FLAG_KEY != 0,
                data,
            });
            ffi::av_packet_unref(pkt);
        }
        ffi::av_packet_free(&mut pkt);
        Ok(out)
    }

    fn cleanup(&mut self) {
        self.import = None;
        unsafe {
            if !self.ctx.is_null() {
                ffi::avcodec_free_context(&mut self.ctx);
            }
            if !self.frames.is_null() {
                ffi::av_buffer_unref(&mut self.frames);
            }
            if !self.device.is_null() {
                ffi::av_buffer_unref(&mut self.device);
            }
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        self.cleanup();
    }
}

pub struct CodecParams(*mut ffi::AVCodecParameters);

unsafe impl Send for CodecParams {}
unsafe impl Sync for CodecParams {}

impl CodecParams {
    pub(crate) fn as_ptr(&self) -> *const ffi::AVCodecParameters {
        self.0
    }

    pub(crate) fn from_context(ctx: *mut ffi::AVCodecContext) -> Result<Self> {
        unsafe {
            let p = ffi::avcodec_parameters_alloc();
            if p.is_null() {
                return Err(Error::Av {
                    code: -1,
                    ctx: "avcodec_parameters_alloc",
                });
            }
            let params = CodecParams(p);
            if ffi::avcodec_parameters_from_context(params.0, ctx) < 0 {
                return Err(Error::Av {
                    code: -1,
                    ctx: "avcodec_parameters_from_context",
                });
            }
            Ok(params)
        }
    }
}

impl Drop for CodecParams {
    fn drop(&mut self) {
        unsafe { ffi::avcodec_parameters_free(&mut self.0) };
    }
}

impl Encoder {
    pub fn codec_params(&self) -> Result<CodecParams> {
        CodecParams::from_context(self.ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// HEVC and AV1 run on the graphics card or not at all, so a machine without
    /// one that can encode them (CI) skips this.
    #[test]
    fn newer_formats_encode_on_the_graphics_card_when_there_is_one() {
        encodes_on_the_card(Codec::Hevc);
        encodes_on_the_card(Codec::Av1);
    }

    fn encodes_on_the_card(codec: Codec) {
        let want = Wanted {
            codec,
            width: 320,
            height: 240,
            fps: 30,
            bitrate_kbps: 2_000,
            gop_frames: 30,
        };
        let mut enc = match Encoder::in_memory(want, false) {
            Ok(e) => e,
            Err(Error::NoEncoder { .. }) | Err(Error::Av { .. }) => return,
            Err(e) => panic!("{e}"),
        };
        assert_ne!(enc.kind(), EncoderKind::Software);
        eprintln!("{codec:?} on {}", enc.name());
        let (w, h) = (320usize, 240usize);
        let mut packets = Vec::new();
        for i in 0..30i64 {
            let mut nv12 = vec![16u8; w * h * 3 / 2];
            for (k, px) in nv12[..w * h].iter_mut().enumerate() {
                *px = ((k as i64 + i * 7) % 220 + 16) as u8;
            }
            packets.extend(enc.push_nv12(&nv12, i * 33_333_333).unwrap());
        }
        packets.extend(enc.flush().unwrap());
        assert!(packets.len() >= 25, "{} packets", packets.len());
        assert!(packets[0].keyframe);
        let params = enc.codec_params().unwrap();
        assert!(unsafe { (*params.as_ptr()).extradata_size } > 0);
    }
}
