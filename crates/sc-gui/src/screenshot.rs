//! Small live pictures of the screens for the screen picker: from the
//! compositor on Wayland where it allows that, else from the X server.

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat};

/// A Wayland screen by its output name, scaled to `out_w` wide.
pub fn capture_output(id: &str, out_w: u32) -> Option<egui::ColorImage> {
    let (w, h, stride, px) = sc_capture::screen_picture(id)?;
    let out_h = (u64::from(out_w) * u64::from(h) / u64::from(w.max(1))).max(1);
    Some(scale_bgrx(
        &px,
        w as usize,
        h as usize,
        stride as usize,
        out_w as usize,
        out_h as usize,
    ))
}

/// The part of the screen at `x, y` sized `w` x `h`, scaled to `out_w` wide
/// (keeping its shape). `None` on Wayland or when the screen can't be read.
pub fn capture_region(x: i32, y: i32, w: i32, h: i32, out_w: i32) -> Option<egui::ColorImage> {
    if w <= 0 || h <= 0 || out_w <= 0 {
        return None;
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return None;
    }
    let out_h = ((out_w as i64 * h as i64) / w as i64).max(1) as i32;
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let image = conn
        .get_image(
            ImageFormat::Z_PIXMAP,
            root,
            x.try_into().ok()?,
            y.try_into().ok()?,
            w.try_into().ok()?,
            h.try_into().ok()?,
            !0,
        )
        .ok()?
        .reply()
        .ok()?;
    // 24 and 32 bit depths both come as 4 bytes a pixel, blue first.
    let data = image.data;
    if data.len() < (w * h * 4) as usize {
        return None;
    }
    Some(scale_bgrx(
        &data,
        w as usize,
        h as usize,
        w as usize * 4,
        out_w as usize,
        out_h as usize,
    ))
}

/// Box-filter a BGRX picture down to `ow` x `oh`, as RGBA.
fn scale_bgrx(
    src: &[u8],
    w: usize,
    h: usize,
    stride: usize,
    ow: usize,
    oh: usize,
) -> egui::ColorImage {
    let mut out = vec![0u8; ow * oh * 4];
    for oy in 0..oh {
        let (y0, y1) = (oy * h / oh, ((oy + 1) * h / oh).max(oy * h / oh + 1).min(h));
        for ox in 0..ow {
            let (x0, x1) = (ox * w / ow, ((ox + 1) * w / ow).max(ox * w / ow + 1).min(w));
            let mut sum = [0u32; 3];
            let mut n = 0u32;
            // Every other source pixel is plenty for a thumbnail.
            for y in (y0..y1).step_by(2) {
                for x in (x0..x1).step_by(2) {
                    let i = y * stride + x * 4;
                    sum[0] += src[i + 2] as u32;
                    sum[1] += src[i + 1] as u32;
                    sum[2] += src[i] as u32;
                    n += 1;
                }
            }
            let o = (oy * ow + ox) * 4;
            for k in 0..3 {
                out[o + k] = (sum[k] / n.max(1)) as u8;
            }
            out[o + 3] = 255;
        }
    }
    egui::ColorImage::from_rgba_unmultiplied([ow, oh], &out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_scaled_down_keeping_its_colours() {
        // 4x2, all pure red in BGRX.
        let src: Vec<u8> = std::iter::repeat_n([0u8, 0, 255, 0], 8).flatten().collect();
        let img = scale_bgrx(&src, 4, 2, 16, 2, 1);
        assert_eq!(img.size, [2, 1]);
        assert_eq!(img.pixels[0], egui::Color32::from_rgb(255, 0, 0));
    }

    #[test]
    fn an_empty_region_gives_nothing() {
        assert!(capture_region(0, 0, 0, 1080, 480).is_none());
        assert!(capture_region(0, 0, 1920, 1080, 0).is_none());
    }
}
