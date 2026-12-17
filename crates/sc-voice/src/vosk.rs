//! Speech recognition with Vosk, which runs on this computer and needs no
//! account. `libvosk.so` and the `model` folder ship next to the program and
//! are loaded when first needed, so the program builds without them.

use crate::hear::{Heard, Phrase, OPENERS};
use std::ffi::{c_char, c_float, c_int, c_short, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::OnceLock;
use std::time::Duration;

/// What Vosk calls speech that is not in the grammar.
const UNKNOWN: &str = "[unk]";

/// What Vosk listens at.
pub const RATE: u32 = 16_000;
/// A quarter of a second, fed at a time.
const CHUNK: usize = RATE as usize / 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    NoSpeech,
    NoMic,
    BadFile,
}

pub enum Got {
    Heard(Heard),
    End,
}

pub enum Source<'a> {
    Mic,
    File(&'a Path),
}

pub struct Listener {
    got: mpsc::Receiver<Got>,
    stop: Option<pipewire::channel::Sender<()>>,
}

pub fn init() {}

/// Whether there is anything to listen with. Without `pactl` to ask, assume so
/// and let opening the microphone say otherwise.
pub fn has_mic() -> bool {
    let Ok(out) = std::process::Command::new("pactl")
        .args(["list", "short", "sources"])
        .output()
    else {
        return true;
    };
    if !out.status.success() {
        return true;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split('\t').nth(1))
        .any(|name| !name.ends_with(".monitor"))
}

struct Api {
    model_new: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    rec_new: unsafe extern "C" fn(*mut c_void, c_float) -> *mut c_void,
    rec_new_grm: unsafe extern "C" fn(*mut c_void, c_float, *const c_char) -> *mut c_void,
    set_words: unsafe extern "C" fn(*mut c_void, c_int),
    accept: unsafe extern "C" fn(*mut c_void, *const c_short, c_int) -> c_int,
    result: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    final_result: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    rec_free: unsafe extern "C" fn(*mut c_void),
}

struct Model {
    api: Api,
    model: *mut c_void,
}

// A Vosk model is read-only once loaded and may be shared between recognizers.
unsafe impl Send for Model {}
unsafe impl Sync for Model {}

fn here() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()
        .map(Path::to_path_buf)
}

/// Beside the program (a copy that ships it), else the fetched engine.
fn engine_file(name: &str) -> Option<PathBuf> {
    here()
        .map(|d| d.join(name))
        .filter(|p| p.exists())
        .or_else(|| crate::fetch::engine_dir().map(|d| d.join(name)))
}

fn lib_path() -> PathBuf {
    if let Some(p) = std::env::var_os("SC_VOSK_LIB") {
        return p.into();
    }
    engine_file("libvosk.so").unwrap_or_else(|| "libvosk.so".into())
}

fn model_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("SC_VOSK_MODEL") {
        return Some(p.into());
    }
    engine_file("model").filter(|p| p.is_dir())
}

/// Whether the engine is here, or has to be fetched first.
pub fn ready() -> bool {
    lib_path().is_file() && model_path().is_some()
}

/// Loaded once it loads: the model takes a moment and every listener can
/// share it. A failure is not kept, so a fetched engine is picked up.
fn model() -> Option<&'static Model> {
    static MODEL: OnceLock<&'static Model> = OnceLock::new();
    static TRYING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    if let Some(m) = MODEL.get() {
        return Some(m);
    }
    let _one_at_a_time = TRYING.lock().ok()?;
    if let Some(m) = MODEL.get() {
        return Some(m);
    }
    let m: &'static Model = Box::leak(Box::new(load()?));
    Some(MODEL.get_or_init(|| m))
}

fn load() -> Option<Model> {
    let lib_file = lib_path();
    let lib = match unsafe { libloading::Library::new(&lib_file) } {
        Ok(l) => Box::leak(Box::new(l)),
        Err(e) => {
            tracing::warn!(error = %e, path = %lib_file.display(), "could not load Vosk");
            return None;
        }
    };
    unsafe {
        macro_rules! sym {
            ($name:literal) => {
                *lib.get($name).ok()?
            };
        }
        let set_log_level: unsafe extern "C" fn(c_int) = sym!(b"vosk_set_log_level\0");
        set_log_level(-1);
        let api = Api {
            model_new: sym!(b"vosk_model_new\0"),
            rec_new: sym!(b"vosk_recognizer_new\0"),
            rec_new_grm: sym!(b"vosk_recognizer_new_grm\0"),
            set_words: sym!(b"vosk_recognizer_set_words\0"),
            accept: sym!(b"vosk_recognizer_accept_waveform_s\0"),
            result: sym!(b"vosk_recognizer_result\0"),
            final_result: sym!(b"vosk_recognizer_final_result\0"),
            rec_free: sym!(b"vosk_recognizer_free\0"),
        };
        let dir = model_path()?;
        let c = CString::new(dir.to_string_lossy().as_bytes()).ok()?;
        let model = (api.model_new)(c.as_ptr());
        if model.is_null() {
            tracing::warn!(path = %dir.display(), "the speech model could not be read");
            return None;
        }
        Some(Model { api, model })
    }
}

/// Every way of saying the phrase, plus `[unk]` so that other speech is heard
/// as other speech instead of being bent into the phrase.
pub fn grammar(phrase: &Phrase) -> String {
    let mut lines = Vec::new();
    let head = phrase.head();
    let whole = format!("{head} {}", phrase.tail());
    lines.push(whole.clone());
    for o in OPENERS {
        lines.push(format!("{o} {whole}"));
    }
    lines.push("[unk]".to_string());
    serde_json::to_string(&lines).unwrap_or_default()
}

/// Two recognizers on the same sound. One only knows the phrase, so it hears
/// the phrase well, but it also bends close sentences into it ("simple trip
/// that"). The other takes down anything, and has to agree that the key word
/// ("clip") was said before the first is believed.
struct Recognizer {
    model: &'static Model,
    phrase: *mut c_void,
    free: *mut c_void,
    key: String,
    /// What the free one heard lately, oldest first.
    said: Vec<String>,
    /// How many of its last words to look through for the key word.
    reach: usize,
}

// Moved to the thread that feeds it and used only there.
unsafe impl Send for Recognizer {}

impl Recognizer {
    fn new(model: &'static Model, phrase: &Phrase) -> Option<Self> {
        let g = CString::new(grammar(phrase)).ok()?;
        let api = &model.api;
        let with_phrase = unsafe { (api.rec_new_grm)(model.model, RATE as c_float, g.as_ptr()) };
        let free = unsafe { (api.rec_new)(model.model, RATE as c_float) };
        let mut me = Self {
            model,
            phrase: with_phrase,
            free,
            key: phrase.key_word().to_string(),
            said: Vec::new(),
            reach: phrase.words.len() + 3,
        };
        if me.phrase.is_null() || me.free.is_null() {
            return None;
        }
        unsafe { (api.set_words)(me.phrase, 1) };
        me.said.reserve(32);
        Some(me)
    }

    /// Feeds sound in; an utterance that just ended comes back.
    fn feed(&mut self, samples: &[i16]) -> Option<Heard> {
        let api = &self.model.api;
        let n = samples.len() as c_int;
        if unsafe { (api.accept)(self.free, samples.as_ptr(), n) } == 1 {
            let raw = unsafe { (api.result)(self.free) };
            self.note(raw);
        }
        if unsafe { (api.accept)(self.phrase, samples.as_ptr(), n) } == 1 {
            let heard = read_result(unsafe { (api.result)(self.phrase) });
            self.settle(heard)
        } else {
            None
        }
    }

    fn finish(&mut self) -> Option<Heard> {
        let heard = read_result(unsafe { (self.model.api.final_result)(self.phrase) });
        self.settle(heard)
    }

    fn note(&mut self, raw: *const c_char) {
        if raw.is_null() {
            return;
        }
        let json = unsafe { CStr::from_ptr(raw) }.to_string_lossy();
        if let Some(text) = serde_json::from_str::<serde_json::Value>(&json)
            .ok()
            .and_then(|v| v["text"].as_str().map(str::to_string))
        {
            self.said.extend(text.split_whitespace().map(String::from));
            let extra = self.said.len().saturating_sub(64);
            self.said.drain(..extra);
        }
    }

    fn settle(&mut self, heard: Option<Heard>) -> Option<Heard> {
        let mut h = heard?;
        if h.command {
            let raw = unsafe { (self.model.api.final_result)(self.free) };
            self.note(raw);
            h.command = key_was_said(&self.said, &self.key, self.reach);
            if !h.command {
                tracing::info!(free = %self.said.join(" "), "the phrase was not confirmed");
            }
            self.said.clear();
        }
        Some(h)
    }
}

/// Whether the last `reach` words taken down hold the key word, also run
/// together or with an ending ("clipped").
pub fn key_was_said(said: &[String], key: &str, reach: usize) -> bool {
    if key.is_empty() {
        return true;
    }
    let from = said.len().saturating_sub(reach);
    said[from..].concat().contains(key)
}

impl Drop for Recognizer {
    fn drop(&mut self) {
        unsafe {
            (self.model.api.rec_free)(self.phrase);
            (self.model.api.rec_free)(self.free);
        }
    }
}

fn read_result(raw: *const c_char) -> Option<Heard> {
    if raw.is_null() {
        return None;
    }
    let text = unsafe { CStr::from_ptr(raw) }.to_string_lossy();
    heard_from_json(&text)
}

/// Vosk's answer, `{"result":[{"conf":..,"word":..}],"text":".."}`, as what
/// was heard. Silence and noise come back empty and are dropped.
///
/// Talk that runs straight into the phrase arrives as one utterance, as
/// `[unk] simple clip that`, so other speech before it is left out. Other
/// speech after it is kept, so "simple clip that one" is not the phrase.
pub fn heard_from_json(json: &str) -> Option<Heard> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let mut pairs: Vec<(String, f32)> = v["result"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|w| {
                    (
                        w["word"].as_str().unwrap_or_default().to_string(),
                        w["conf"].as_f64().unwrap_or(0.0) as f32,
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    if pairs.is_empty() {
        pairs = v["text"]
            .as_str()?
            .split_whitespace()
            .map(|w| (w.to_string(), 0.0))
            .collect();
    }
    let lead = pairs.iter().take_while(|(w, _)| w == UNKNOWN).count();
    if lead < pairs.len() {
        pairs.drain(..lead);
    }
    let text = pairs
        .iter()
        .map(|(w, _)| w.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        return None;
    }
    let words: Vec<f32> = pairs.iter().map(|(_, c)| *c).collect();
    let confidence = if words.is_empty() {
        0.0
    } else {
        words.iter().sum::<f32>() / words.len() as f32
    };
    Some(Heard {
        command: !text.contains(UNKNOWN),
        text,
        confidence,
        words,
    })
}

impl Listener {
    pub fn open(src: Source, phrase: &Phrase) -> Result<Self, Problem> {
        let model = model().ok_or(Problem::NoSpeech)?;
        let mut rec = Recognizer::new(model, phrase).ok_or(Problem::NoSpeech)?;
        let (tx, got) = mpsc::channel();
        match src {
            Source::File(path) => {
                let samples = read_wav(path).ok_or(Problem::BadFile)?;
                std::thread::spawn(move || {
                    for chunk in samples.chunks(CHUNK) {
                        if let Some(h) = rec.feed(chunk) {
                            let _ = tx.send(Got::Heard(h));
                        }
                    }
                    if let Some(h) = rec.finish() {
                        let _ = tx.send(Got::Heard(h));
                    }
                    let _ = tx.send(Got::End);
                });
                Ok(Self { got, stop: None })
            }
            Source::Mic => {
                if !has_mic() {
                    return Err(Problem::NoMic);
                }
                let (sound_tx, sound) = mpsc::sync_channel::<Vec<i16>>(64);
                let (stop, stop_rx) = pipewire::channel::channel();
                let (ready_tx, ready) = mpsc::channel();
                std::thread::spawn(move || {
                    if let Err(e) = mic::run(sound_tx, stop_rx, &ready_tx) {
                        tracing::warn!(error = %e, "the microphone stopped");
                        let _ = ready_tx.send(false);
                    }
                });
                if ready.recv_timeout(Duration::from_secs(5)) != Ok(true) {
                    let _ = stop.send(());
                    return Err(Problem::NoMic);
                }
                std::thread::spawn(move || {
                    while let Ok(samples) = sound.recv() {
                        if let Some(h) = rec.feed(&samples) {
                            if tx.send(Got::Heard(h)).is_err() {
                                return;
                            }
                        }
                    }
                    let _ = tx.send(Got::End);
                });
                Ok(Self {
                    got,
                    stop: Some(stop),
                })
            }
        }
    }

    /// What was heard within `ms`. An error means listening has stopped.
    pub fn wait(&self, ms: u32) -> Result<Vec<Got>, ()> {
        let mut out = Vec::new();
        match self.got.recv_timeout(Duration::from_millis(ms as u64)) {
            Ok(g) => out.push(g),
            Err(mpsc::RecvTimeoutError::Timeout) => return Ok(out),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(()),
        }
        out.extend(self.got.try_iter());
        Ok(out)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

/// A WAV file (16-bit or float PCM, any rate, any channels) as 16 kHz mono.
pub fn read_wav(path: &Path) -> Option<Vec<i16>> {
    parse_wav(&std::fs::read(path).ok()?)
}

pub fn parse_wav(bytes: &[u8]) -> Option<Vec<i16>> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let (mut format, mut channels, mut rate, mut bits) = (0u16, 0u16, 0u32, 0u16);
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().ok()?) as usize;
        let body = bytes.get(at + 8..(at + 8 + len).min(bytes.len()))?;
        if id == b"fmt " && body.len() >= 16 {
            format = u16::from_le_bytes([body[0], body[1]]);
            channels = u16::from_le_bytes([body[2], body[3]]);
            rate = u32::from_le_bytes(body[4..8].try_into().ok()?);
            bits = u16::from_le_bytes([body[14], body[15]]);
        } else if id == b"data" {
            if channels == 0 || rate == 0 {
                return None;
            }
            let mono: Vec<f32> = match (format, bits) {
                (1, 16) => body
                    .chunks_exact(2 * channels as usize)
                    .map(|f| {
                        f.as_chunks::<2>()
                            .0
                            .iter()
                            .map(|s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0)
                            .sum::<f32>()
                            / channels as f32
                    })
                    .collect(),
                (3, 32) => body
                    .chunks_exact(4 * channels as usize)
                    .map(|f| {
                        f.as_chunks::<4>()
                            .0
                            .iter()
                            .map(|s| f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
                            .sum::<f32>()
                            / channels as f32
                    })
                    .collect(),
                _ => return None,
            };
            return Some(to_rate(&mono, rate));
        }
        at += 8 + len + (len & 1);
    }
    None
}

/// Linear resampling to 16 kHz, which is plenty for speech.
fn to_rate(samples: &[f32], rate: u32) -> Vec<i16> {
    let step = rate as f64 / RATE as f64;
    let n = (samples.len() as f64 / step) as usize;
    (0..n)
        .map(|i| {
            let pos = i as f64 * step;
            let k = pos as usize;
            let frac = (pos - k as f64) as f32;
            let a = samples[k];
            let b = samples.get(k + 1).copied().unwrap_or(a);
            ((a + (b - a) * frac).clamp(-1.0, 1.0) * 32767.0) as i16
        })
        .collect()
}

mod mic {
    use pipewire as pw;
    use pw::{properties::properties, spa};
    use spa::pod::Pod;
    use std::sync::mpsc;

    /// Records the default microphone as 16 kHz mono; PipeWire converts.
    pub fn run(
        out: mpsc::SyncSender<Vec<i16>>,
        stop: pw::channel::Receiver<()>,
        ready: &mpsc::Sender<bool>,
    ) -> Result<(), pw::Error> {
        pw::init();
        let mainloop = pw::main_loop::MainLoopRc::new(None)?;
        let context = pw::context::ContextRc::new(&mainloop, None)?;
        let core = context.connect_rc(None)?;
        let quit = mainloop.clone();
        let _stop = stop.attach(mainloop.loop_(), move |_| quit.quit());
        let stream = pw::stream::StreamBox::new(
            &core,
            "sc-voice",
            properties! {
                *pw::keys::MEDIA_TYPE => "Audio",
                *pw::keys::MEDIA_CATEGORY => "Capture",
                *pw::keys::MEDIA_ROLE => "Communication",
                *pw::keys::APP_NAME => "SimpleClip voice",
            },
        )?;
        let _listener = stream
            .add_local_listener_with_user_data(out)
            .process(|stream, out| {
                let Some(mut buf) = stream.dequeue_buffer() else {
                    return;
                };
                let Some(d) = buf.datas_mut().first_mut() else {
                    return;
                };
                let size = d.chunk().size() as usize;
                let offset = d.chunk().offset() as usize;
                let Some(bytes) = d.data() else { return };
                let Some(bytes) = bytes.get(offset..offset + size) else {
                    return;
                };
                let samples: Vec<i16> = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|s| i16::from_le_bytes([s[0], s[1]]))
                    .collect();
                // Dropped rather than waited for: never hold PipeWire up.
                let _ = out.try_send(samples);
            })
            .register()?;
        let mut info = spa::param::audio::AudioInfoRaw::new();
        info.set_format(spa::param::audio::AudioFormat::S16LE);
        info.set_rate(super::RATE);
        info.set_channels(1);
        let obj = spa::pod::Object {
            type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
            id: spa::param::ParamType::EnumFormat.as_raw(),
            properties: info.into(),
        };
        let values = spa::pod::serialize::PodSerializer::serialize(
            std::io::Cursor::new(Vec::new()),
            &spa::pod::Value::Object(obj),
        )
        .map_err(|_| pw::Error::CreationFailed)?
        .0
        .into_inner();
        let mut params = [Pod::from_bytes(&values).ok_or(pw::Error::CreationFailed)?];
        stream.connect(
            spa::utils::Direction::Input,
            None,
            pw::stream::StreamFlags::AUTOCONNECT
                | pw::stream::StreamFlags::MAP_BUFFERS
                | pw::stream::StreamFlags::RT_PROCESS,
            &mut params,
        )?;
        let _ = ready.send(true);
        mainloop.run();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grammar_holds_the_phrase_its_openers_and_other_speech() {
        let g: Vec<String> = serde_json::from_str(&grammar(&Phrase::default())).unwrap();
        assert_eq!(g[0], "simple clip that");
        assert!(g.contains(&"hey simple clip that".to_string()));
        assert_eq!(g.last().unwrap(), "[unk]");
    }

    #[test]
    fn what_vosk_says_is_read_into_what_was_heard() {
        let h = heard_from_json(
            r#"{"result":[{"conf":1.0,"word":"simple"},{"conf":0.5,"word":"clip"},{"conf":0.9,"word":"that"}],"text":"simple clip that"}"#,
        )
        .unwrap();
        assert!(h.command);
        assert_eq!(h.words, vec![1.0, 0.5, 0.9]);
        assert!((h.confidence - 0.8).abs() < 1e-6);
        let other =
            heard_from_json(r#"{"result":[{"conf":1.0,"word":"[unk]"}],"text":"[unk]"}"#).unwrap();
        assert!(!other.command);
        assert!(heard_from_json(r#"{"text":""}"#).is_none());
    }

    #[test]
    fn the_key_word_has_to_be_among_the_last_words_taken_down() {
        let w = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert!(key_was_said(&w("i think simple clip that"), "clip", 6));
        assert!(key_was_said(&w("simple clipped at"), "clip", 6));
        assert!(!key_was_said(&w("simple trip that"), "clip", 6));
        assert!(!key_was_said(
            &w("clip a b c d e f g h simple trip that"),
            "clip",
            6
        ));
        assert!(key_was_said(&[], "", 6));
    }

    #[test]
    fn talk_before_the_phrase_is_left_out_but_talk_after_it_is_not() {
        let said = |words: &[&str]| {
            let result: Vec<String> = words
                .iter()
                .map(|w| format!(r#"{{"conf":1.0,"word":"{w}"}}"#))
                .collect();
            heard_from_json(&format!(
                r#"{{"result":[{}],"text":"{}"}}"#,
                result.join(","),
                words.join(" ")
            ))
            .unwrap()
        };
        let h = said(&["[unk]", "[unk]", "simple", "clip", "that"]);
        assert_eq!((h.text.as_str(), h.command), ("simple clip that", true));
        assert_eq!(h.words.len(), 3);
        let h = said(&["simple", "clip", "that", "[unk]"]);
        assert!(!h.command);
        let h = said(&["[unk]"]);
        assert_eq!((h.text.as_str(), h.command), ("[unk]", false));
    }

    fn wav(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut v = b"RIFF".to_vec();
        v.extend((36 + data.len() as u32).to_le_bytes());
        v.extend(b"WAVEfmt ");
        v.extend(16u32.to_le_bytes());
        v.extend(1u16.to_le_bytes());
        v.extend(channels.to_le_bytes());
        v.extend(rate.to_le_bytes());
        v.extend((rate * 2 * channels as u32).to_le_bytes());
        v.extend((2 * channels).to_le_bytes());
        v.extend(16u16.to_le_bytes());
        v.extend(b"data");
        v.extend((data.len() as u32).to_le_bytes());
        v.extend(data);
        v
    }

    #[test]
    fn a_wav_of_any_rate_and_channels_becomes_16k_mono() {
        let one_second = vec![1000i16; 48_000 * 2];
        let s = parse_wav(&wav(48_000, 2, &one_second)).unwrap();
        assert_eq!(s.len(), 16_000);
        assert!(s.iter().all(|&x| (x - 1000).abs() <= 1));
        let s = parse_wav(&wav(22_050, 1, &vec![0; 22_050])).unwrap();
        assert_eq!(s.len(), 16_000);
        assert!(parse_wav(b"not a wav at all").is_none());
    }
}
