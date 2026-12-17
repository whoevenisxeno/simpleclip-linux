use std::path::{Path, PathBuf};
use std::process::Command;

pub fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sc-voice-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Speaks each item into a WAV with Piper, the same way a player would: a
/// sentence first, then each line with a pause after it.
///
/// Needs `SC_PIPER` (the piper program) and `SC_PIPER_VOICE` (a voice .onnx),
/// plus `SC_VOSK_LIB` and `SC_VOSK_MODEL` for the add-on to listen with.
/// Without them the test is skipped.
pub fn speak(dir: &Path, items: &[(&str, &[&str])]) -> Option<Vec<PathBuf>> {
    let need = ["SC_PIPER", "SC_PIPER_VOICE", "SC_VOSK_LIB", "SC_VOSK_MODEL"];
    if let Some(missing) = need.iter().find(|v| std::env::var_os(v).is_none()) {
        eprintln!("skipped: {missing} is not set, so there is no speech to test with");
        return None;
    }
    let piper = std::env::var_os("SC_PIPER").unwrap();
    let voice = std::env::var_os("SC_PIPER_VOICE").unwrap();
    let mut paths = Vec::new();
    for (name, lines) in items {
        let path = dir.join(format!("{name}.wav"));
        let mut text = String::from("I am going to play a round now.\n");
        for l in *lines {
            text.push_str(l);
            text.push('\n');
        }
        let mut child = Command::new(&piper)
            .arg("-m")
            .arg(&voice)
            .arg("-f")
            .arg(&path)
            .args(["--sentence-silence", "1.0"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        use std::io::Write;
        child.stdin.take()?.write_all(text.as_bytes()).ok()?;
        if !child.wait().ok()?.success() || !path.exists() {
            eprintln!("skipped: piper could not speak {name}");
            return None;
        }
        paths.push(path);
    }
    Some(paths)
}
