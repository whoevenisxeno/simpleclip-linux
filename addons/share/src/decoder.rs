//! FFmpeg comes with the system, as SimpleClip itself needs it.

/// Whether clips can be decoded. On Linux FFmpeg's libraries are linked when
/// the add-on starts, so if it runs at all, they are there.
pub fn present() -> bool {
    true
}
