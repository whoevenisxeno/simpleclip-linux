//! The recording path on the real screen: portal + PipeWire capture, the
//! VA-API (or other) encoder, an MP4. Reports how much CPU it took.
//!   cargo run --release -p sc-capture --example record_screen -- /tmp/screen.mp4 10
//! With `SC_DMABUF=1` the picture stays on the graphics card (DMA-BUF), as the
//! recorder does when it can. `SC_SCREEN=DP-1` picks a screen. Uses the saved screen-share choice if there is
//! one, otherwise pops the share dialog.

use sc_core::encode::{Codec, Wanted};
use std::time::{Duration, Instant};

fn cpu_secs() -> f64 {
    let mut r: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut r) };
    let t = |v: libc::timeval| v.tv_sec as f64 + v.tv_usec as f64 / 1e6;
    t(r.ru_utime) + t(r.ru_stime)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "/tmp/sc-screen.mp4".into());
    let secs: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(5);
    let dmabuf = std::env::var_os("SC_DMABUF").is_some();

    let (tx, rx) = crossbeam_channel::bounded(4);
    let mut cap = sc_capture::start_idle(
        None,
        &sc_capture::Options {
            monitor_id: std::env::var("SC_SCREEN").unwrap_or_default(),
            show_cursor: true,
            fullscreen_fallback: None,
            fps: 60,
            desktop_audio: false,
            audio_device: String::new(),
            mic_enabled: false,
            mic_device: String::new(),
            dmabuf,
        },
    )
    .expect("start capture");
    cap.feed_memory(tx).expect("pacer");
    let (w, h) = (cap.width, cap.height);
    let want = Wanted {
        codec: Codec::H264,
        width: w,
        height: h,
        fps: 60,
        bitrate_kbps: 8000,
        gop_frames: 120,
    };
    let mut enc = sc_ffmpeg::Encoder::in_memory(want, false).expect("encoder");
    let mut mux =
        sc_ffmpeg::Mp4Muxer::from_params(path.as_ref(), &enc.codec_params().unwrap()).unwrap();
    let mut conv = sc_ffmpeg::Bgra2Nv12::new(w, h).expect("converter");
    println!(
        "capturing {w}x{h} for {secs}s with {} -> {path}",
        enc.name()
    );

    let (start, cpu0) = (Instant::now(), cpu_secs());
    let deadline = start + Duration::from_secs(secs);
    let (mut gpu, mut mem) = (0u32, 0u32);
    while Instant::now() < deadline {
        let Ok(frame) = rx.recv_timeout(Duration::from_millis(500)) else {
            continue;
        };
        let ts = frame.timestamp.as_nanos();
        let packets = match &frame.dma {
            Some(d) => {
                gpu += 1;
                enc.push_dmabuf(d, ts).expect("encode from the card")
            }
            None => {
                mem += 1;
                let nv12 = conv
                    .convert(&frame.data, frame.stride as usize)
                    .expect("convert");
                enc.push_nv12(&nv12, ts).expect("encode")
            }
        };
        for p in packets {
            mux.write(&p).unwrap();
        }
    }
    let (wall, cpu) = (start.elapsed().as_secs_f64(), cpu_secs() - cpu0);
    drop(cap);
    for p in enc.flush().unwrap() {
        mux.write(&p).unwrap();
    }
    mux.finish().unwrap();
    println!(
        "{} frames from the card, {} from memory; CPU {:.1}% of one core",
        gpu,
        mem,
        cpu / wall * 100.0
    );
}
