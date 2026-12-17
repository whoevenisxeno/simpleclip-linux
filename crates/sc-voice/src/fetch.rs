//! The speech engine, fetched once. Vosk's library and its small English
//! model are about 50 MB together, too big to ship inside the add-on, so they
//! are downloaded the first time it listens, from Vosk's own release and
//! model pages, and checked against fixed checksums before anything is kept.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct Part {
    pub url: &'static str,
    pub sha256: &'static str,
    /// The folder inside the zip whose contents are kept.
    pub inside: &'static str,
    /// Where they go, under the engine folder.
    pub to: &'static str,
    pub size: u64,
}

pub const LIB: Part = Part {
    url: "https://github.com/alphacep/vosk-api/releases/download/v0.3.45/vosk-linux-x86_64-0.3.45.zip",
    sha256: "bbdc8ed85c43979f6443142889770ea95cbfbc56cffb5c5dcd73afa875c5fbb2",
    inside: "vosk-linux-x86_64-0.3.45/",
    to: "",
    size: 7_185_065,
};

pub const MODEL: Part = Part {
    url: "https://alphacephei.com/vosk/models/vosk-model-small-en-us-0.15.zip",
    sha256: "30f26242c4eb449f948e42cb302dd7a686cb29a3423a8367f99ff41780942498",
    inside: "vosk-model-small-en-us-0.15/",
    to: "model",
    size: 41_205_931,
};

/// Kept outside the add-on's own folder, so an update of the add-on does not
/// throw it away. Removed with the add-on (see `remove`).
pub fn engine_dir() -> Option<PathBuf> {
    sc_core::paths::dirs().map(|d| d.data_local_dir().join("voice-engine"))
}

pub fn ready(dir: &Path) -> bool {
    dir.join("libvosk.so").is_file() && dir.join("model").join("am").is_dir()
}

/// Downloads what is missing. `step` hears the share done, 0 to 100.
pub fn get(dir: &Path, step: &mut dyn FnMut(u8)) -> Result<(), String> {
    if ready(dir) {
        step(100);
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let total = LIB.size + MODEL.size;
    let mut before = 0;
    for part in [&LIB, &MODEL] {
        let have = if part.to.is_empty() {
            dir.join("libvosk.so").is_file()
        } else {
            dir.join(part.to).join("am").is_dir()
        };
        if !have {
            let zip = dir.join("download.part");
            let got = download(part, &zip, &mut |n| {
                step(((before + n) * 100 / total).min(99) as u8)
            });
            let kept = got.and_then(|()| unpack(&zip, part, dir));
            let _ = std::fs::remove_file(&zip);
            kept?;
        }
        before += part.size;
    }
    step(100);
    Ok(())
}

fn download(part: &Part, to: &Path, step: &mut dyn FnMut(u64)) -> Result<(), String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .user_agent("SimpleClip-voice")
        .build();
    let mut body = agent
        .get(part.url)
        .call()
        .map_err(|_| "couldn't reach the download".to_string())?
        .into_reader()
        .take(part.size + 1);
    let mut out = std::fs::File::create(to).map_err(|e| e.to_string())?;
    let (mut buf, mut hash, mut done) = (vec![0u8; 256 * 1024], Sha256::new(), 0u64);
    loop {
        let n = body
            .read(&mut buf)
            .map_err(|_| "the download was cut off".to_string())?;
        if n == 0 {
            break;
        }
        std::io::Write::write_all(&mut out, &buf[..n]).map_err(|e| e.to_string())?;
        hash.update(&buf[..n]);
        done += n as u64;
        step(done);
    }
    if hex(&hash.finalize()) != part.sha256 {
        return Err("the download did not match its checksum, so it was deleted".into());
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Keeps only the files under `part.inside`, and only plain relative paths.
fn unpack(zip: &Path, part: &Part, dir: &Path) -> Result<(), String> {
    let file = std::fs::File::open(zip).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let target = dir.join(part.to);
    let staging = dir.join("unpack.part");
    let _ = std::fs::remove_dir_all(&staging);
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = entry.enclosed_name() else {
            continue;
        };
        let Ok(rest) = name.strip_prefix(part.inside) else {
            continue;
        };
        if rest.as_os_str().is_empty() || entry.is_dir() {
            continue;
        }
        let out = staging.join(rest);
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let mut f = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut f).map_err(|e| e.to_string())?;
    }
    if part.to.is_empty() {
        for item in std::fs::read_dir(&staging).map_err(|e| e.to_string())? {
            let item = item.map_err(|e| e.to_string())?;
            std::fs::rename(item.path(), dir.join(item.file_name())).map_err(|e| e.to_string())?;
        }
        let _ = std::fs::remove_dir_all(&staging);
    } else {
        let _ = std::fs::remove_dir_all(&target);
        std::fs::rename(&staging, &target).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Called when the add-on is removed.
pub fn remove() {
    if let Some(dir) = engine_dir() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_of(path: &Path, files: &[(&str, &[u8])]) {
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, body) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(body).unwrap();
        }
        z.finish().unwrap();
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sc-voice-fetch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn only_the_wanted_folder_is_kept_and_nothing_escapes() {
        let d = temp("unpack");
        let zip = d.join("m.zip");
        zip_of(
            &zip,
            &[
                ("vosk-model-small-en-us-0.15/am/final.mdl", b"m"),
                ("vosk-model-small-en-us-0.15/conf/model.conf", b"c"),
                ("other/thing", b"x"),
                ("../../escape", b"x"),
            ],
        );
        let engine = d.join("engine");
        std::fs::create_dir_all(&engine).unwrap();
        unpack(&zip, &MODEL, &engine).unwrap();
        assert_eq!(
            std::fs::read(engine.join("model/am/final.mdl")).unwrap(),
            b"m"
        );
        assert!(engine.join("model/conf/model.conf").is_file());
        assert!(!engine.join("model/other").exists());
        assert!(!d.join("escape").exists());
        let lib = d.join("l.zip");
        zip_of(
            &lib,
            &[
                ("vosk-linux-x86_64-0.3.45/libvosk.so", b"so"),
                ("vosk-linux-x86_64-0.3.45/vosk_api.h", b"h"),
            ],
        );
        unpack(&lib, &LIB, &engine).unwrap();
        assert!(ready(&engine));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_downloads_are_pinned() {
        for p in [&LIB, &MODEL] {
            assert!(p.url.starts_with("https://"));
            assert_eq!(p.sha256.len(), 64);
            assert!(p.size > 1_000_000);
        }
    }
}
