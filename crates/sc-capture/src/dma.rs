//! Reading a DMA-BUF picture into memory, for screenshots and for encoders
//! that can't take it from the graphics card. Slower than the card path (the
//! memory may be on the card), so the recorder only does this as a fallback.

use sc_core::capture::DmaFrame;
use std::os::fd::AsRawFd;

// From <linux/dma-buf.h>.
const DMA_BUF_SYNC_READ: u64 = 1;
const DMA_BUF_SYNC_START: u64 = 0;
const DMA_BUF_SYNC_END: u64 = 4;
// _IOW('b', 0, struct dma_buf_sync), the struct being one u64.
const DMA_BUF_IOCTL_SYNC: libc::c_ulong = 0x4008_6200;

fn sync(fd: i32, flags: u64) {
    let arg = flags;
    // Safety: the ioctl reads one u64 from `arg`.
    unsafe {
        libc::ioctl(fd, DMA_BUF_IOCTL_SYNC, &arg);
    }
}

fn swaps_red_and_blue(fourcc: u32) -> bool {
    fourcc == u32::from_le_bytes(*b"XB24") || fourcc == u32::from_le_bytes(*b"AB24")
}

/// The picture as tightly packed BGRA rows (`width * 4` bytes each). `None`
/// when the buffer can't be mapped.
pub fn read(d: &DmaFrame) -> Option<Vec<u8>> {
    let (w, h) = (d.width as usize, d.height as usize);
    let (stride, offset) = (d.stride as usize, d.offset as usize);
    if w == 0 || h == 0 || stride < w * 4 {
        return None;
    }
    let len = (offset + stride * h).max(d.size as usize);
    let fd = d.fd.as_raw_fd();
    // Safety: a read-only shared mapping of a buffer we hold a descriptor to,
    // unmapped before returning; every read below stays inside `len`.
    unsafe {
        let map = libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ,
            libc::MAP_SHARED,
            fd,
            0,
        );
        if map == libc::MAP_FAILED {
            return None;
        }
        sync(fd, DMA_BUF_SYNC_START | DMA_BUF_SYNC_READ);
        let src = std::slice::from_raw_parts(map as *const u8, len);
        let mut out = Vec::with_capacity(w * h * 4);
        for row in 0..h {
            let at = offset + row * stride;
            out.extend_from_slice(&src[at..at + w * 4]);
        }
        sync(fd, DMA_BUF_SYNC_END | DMA_BUF_SYNC_READ);
        libc::munmap(map, len);
        if swaps_red_and_blue(d.fourcc) {
            for px in out.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A plain file maps the same way, which is enough to check the row
    /// handling and the colour order.
    fn frame_in_file(fourcc: &[u8; 4], w: u32, h: u32, stride: u32, offset: u32) -> DmaFrame {
        let mut bytes = vec![0u8; (offset + stride * h) as usize];
        for row in 0..h {
            for x in 0..w {
                let at = (offset + row * stride + x * 4) as usize;
                bytes[at..at + 4].copy_from_slice(&[1, 2, 3, 4]);
            }
        }
        let mut f = tempfile_in_target();
        f.write_all(&bytes).unwrap();
        DmaFrame {
            fd: f.into(),
            fourcc: u32::from_le_bytes(*fourcc),
            modifier: 0,
            offset,
            stride,
            size: bytes.len() as u32,
            width: w,
            height: h,
        }
    }

    fn tempfile_in_target() -> std::fs::File {
        let p = std::env::temp_dir().join(format!(
            "sc-dma-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&p)
            .unwrap();
        let _ = std::fs::remove_file(&p);
        f
    }

    #[test]
    fn padded_rows_come_out_packed() {
        let d = frame_in_file(b"XR24", 3, 2, 16, 8);
        let px = read(&d).unwrap();
        assert_eq!(px.len(), 3 * 2 * 4);
        assert!(px.as_chunks::<4>().0.iter().all(|p| *p == [1, 2, 3, 4]));
    }

    #[test]
    fn rgb_ordered_buffers_are_turned_into_bgra() {
        let d = frame_in_file(b"XB24", 2, 2, 8, 0);
        let px = read(&d).unwrap();
        assert!(px.as_chunks::<4>().0.iter().all(|p| *p == [3, 2, 1, 4]));
    }
}
