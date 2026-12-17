//! What Clip sharing keeps on this PC. It all lives in one folder, apart from
//! SimpleClip's own settings, so removing the add-on removes everything.

use crate::safe;
use crate::wire::{self, Keys};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Raise this when the safety notice changes enough to be accepted again.
pub const TERMS: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Friend {
    pub name: String,
    pub key: String,
}

impl Friend {
    pub fn key_bytes(&self) -> Option<[u8; 32]> {
        safe::unhex(&self.key)?.try_into().ok()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultAccount {
    pub url: String,
    /// The vault token, encrypted for this Windows account.
    pub secret: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    Small,
    #[default]
    Balanced,
    High,
}

/// How sharing behaves. All of it is changed on the Setup tab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Make clips smaller before uploading them to a vault.
    pub compress: bool,
    pub quality: Quality,
    /// The most frames a second a compressed upload keeps. 0 keeps them all.
    pub max_fps: u32,
    /// Send bookmarks and descriptions along with clips.
    pub send_details: bool,
    /// Clicking a vault clip watches it. Otherwise it opens its details.
    pub click_watches: bool,
    pub autoplay: bool,
    /// Load the whole clip while watching, not only what is coming up.
    pub load_all: bool,
    pub volume: f32,
    /// Say when a friend wants to connect or to send a clip and you aren't
    /// looking: a popup over whatever you're doing, and a sound.
    pub notify_popup: bool,
    pub notify_sound: bool,
    /// While sharing, give other members of your vault your invite code, so
    /// they can join without it being sent to them.
    pub show_on_vault: bool,
    /// How you last invited someone, for going online again in one click.
    pub last_way: Option<crate::invite::Way>,
    /// Sharing turns off after this long with nobody connected.
    pub close_after_min: u32,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            compress: true,
            quality: Quality::default(),
            max_fps: 0,
            send_details: true,
            click_watches: true,
            autoplay: true,
            load_all: true,
            volume: 1.0,
            notify_popup: true,
            notify_sound: true,
            show_on_vault: false,
            last_way: None,
            close_after_min: 120,
        }
    }
}

impl Prefs {
    pub fn fps_limit(&self) -> Option<u32> {
        (self.max_fps > 0).then_some(self.max_fps)
    }

    /// Never longer than the router rule lasts.
    pub fn close_after(&self) -> std::time::Duration {
        let minutes = self.close_after_min.clamp(5, crate::net::LEASE_SECS / 60);
        std::time::Duration::from_secs(u64::from(minutes) * 60)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub prefs: Prefs,
    /// Friends you have connected with, newest first.
    pub known: Vec<crate::known::Known>,
    /// How fast this PC has uploaded and compressed, for time estimates.
    pub rates: crate::speed::Rates,
    pub name: String,
    pub terms: u32,
    pub download_dir: Option<PathBuf>,
    pub clips_dirs: Vec<PathBuf>,
    pub port: u16,
    pub friends: Vec<Friend>,
    pub blocked: Vec<Friend>,
    pub vault: Option<VaultAccount>,
    /// Vault clips already on this PC, by checksum.
    pub downloads: std::collections::BTreeMap<String, PathBuf>,
    /// A router port we opened and still have to close.
    pub mapped_port: Option<u16>,
}

impl Settings {
    pub fn port(&self) -> u16 {
        if self.port == 0 {
            crate::invite::DEFAULT_PORT
        } else {
            self.port
        }
    }

    pub fn download_dir(&self) -> PathBuf {
        if let Some(d) = &self.download_dir {
            return d.clone();
        }
        let clips = self.clips_dirs.first().cloned().unwrap_or_else(|| {
            sc_core::paths::videos()
                .unwrap_or_default()
                .join("SimpleClip")
        });
        clips.join("Shared with me")
    }

    pub fn policy(&self) -> crate::p2p::Policy {
        let keys = |list: &[Friend]| list.iter().filter_map(Friend::key_bytes).collect();
        crate::p2p::Policy {
            name: safe::clean_text(&self.name, 40),
            download_dir: self.download_dir(),
            trusted: keys(&self.friends),
            blocked: keys(&self.blocked),
            keep_details: !self.prefs.send_details,
        }
    }
}

/// SimpleClip's settings file, which a test copy moves with `SC_HOME`.
pub fn app_config() -> Option<PathBuf> {
    sc_core::paths::dirs().map(|d| d.config_dir().join("config.toml"))
}

/// SimpleClip's clip library (bookmarks, notes).
pub fn app_library() -> Option<PathBuf> {
    sc_core::paths::dirs().map(|d| d.data_dir().join("library.json"))
}

pub fn dir() -> PathBuf {
    if let Some(p) = std::env::var_os("SC_SHARE_DATA") {
        return PathBuf::from(p);
    }
    sc_core::paths::dirs()
        .map(|d| d.data_local_dir().join("share-data"))
        .unwrap_or_else(|| std::env::temp_dir().join("simpleclip-share-data"))
}

/// Makes the add-on's own folder, readable by this user only: it holds the
/// sharing key and the vault key.
pub fn make_dir() -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let d = dir();
    std::fs::create_dir_all(&d)?;
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))
}

/// Writes a file only this user can read.
pub fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    // A file made before keeps its old mode unless told.
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    f.write_all(bytes)
}

fn file() -> PathBuf {
    dir().join("settings.json")
}

pub fn load() -> Settings {
    let mut s: Settings = std::fs::read_to_string(file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if s.name.is_empty() {
        s.name = "Player".into();
    }
    s
}

pub fn save(s: &Settings) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        make_dir()?;
        let tmp = dir().join("settings.json.tmp");
        write_private(
            &tmp,
            serde_json::to_string_pretty(s)
                .unwrap_or_default()
                .as_bytes(),
        )?;
        std::fs::rename(tmp, file())
    };
    write().map_err(|e| format!("couldn't save your sharing settings: {e}"))
}

/// This PC's long-term identity, made once. Friends recognise you by it.
pub fn identity() -> Result<Keys, String> {
    let path = dir().join("identity.key");
    let stored = std::fs::read(&path)
        .ok()
        .and_then(|b| unprotect(&b))
        .filter(|b| b.len() == 64);
    if let Some(b) = stored {
        return Ok(Keys {
            public: b[32..].try_into().map_err(|_| "bad identity file")?,
            private: b[..32].to_vec(),
        });
    }
    let keys = wire::generate_keys();
    let mut plain = keys.private.clone();
    plain.extend_from_slice(&keys.public);
    let sealed = protect(&plain).ok_or("couldn't store your sharing key")?;
    make_dir().map_err(|e| e.to_string())?;
    write_private(&path, &sealed).map_err(|e| format!("couldn't save your sharing key: {e}"))?;
    Ok(keys)
}

/// Deletes every trace of the add-on's own data. Clips are never touched.
pub fn wipe() -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Marks a secret as one of ours. Linux has no per-user encryption that
/// works everywhere without a keyring daemon, so a secret is kept in a file
/// only this user can read (see `write_private`), in a folder only this user
/// can open (see `make_dir`), like SSH keys are.
const SEALED: &[u8] = b"sc-secret-1\n";

pub fn protect(plain: &[u8]) -> Option<Vec<u8>> {
    let mut out = SEALED.to_vec();
    out.extend_from_slice(plain);
    Some(out)
}

pub fn unprotect(sealed: &[u8]) -> Option<Vec<u8>> {
    sealed.strip_prefix(SEALED).map(<[u8]>::to_vec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_come_back_and_junk_does_not() {
        let sealed = protect(b"vault token").unwrap();
        assert_eq!(unprotect(&sealed).unwrap(), b"vault token");
        assert_eq!(unprotect(b"junk"), None);
    }

    #[test]
    fn secrets_are_kept_where_only_this_user_can_read_them() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("sc-share-private-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("secret");
        std::fs::write(&f, "old").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&f, b"new").unwrap();
        let mode = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn settings_from_before_get_the_new_defaults() {
        let old: Settings = serde_json::from_str(r#"{"name":"ann","port":5000}"#).unwrap();
        assert_eq!(old.prefs, Prefs::default());
        assert!(old.prefs.compress && !old.policy().keep_details);
        let some: Settings =
            serde_json::from_str(r#"{"prefs":{"compress":false,"close_after_min":9999}}"#).unwrap();
        assert!(!some.prefs.compress && some.prefs.autoplay);
        assert_eq!(some.prefs.close_after().as_secs(), 7200);
    }

    #[test]
    fn downloads_go_inside_the_clips_folder_by_default() {
        let s = Settings {
            clips_dirs: vec![PathBuf::from("/mnt/clips")],
            ..Default::default()
        };
        assert_eq!(s.download_dir(), PathBuf::from("/mnt/clips/Shared with me"));
    }
}
