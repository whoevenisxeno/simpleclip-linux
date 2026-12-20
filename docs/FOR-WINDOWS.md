# Changes the Windows version still needs

Fixes made in SimpleClip for Linux that apply to SimpleClip for Windows too.
The Windows repo is never edited from here: port these by hand, then tick
them off (or delete the entry) once Windows has them.

Paths are the same in both repos unless noted. The commit that adds an entry
holds the full diff to copy (`git log -- docs/FOR-WINDOWS.md`).

## Open

### A test copy talks to the real recorder
- **Files:** `crates/sc-core/src/ipc.rs` (new `socket_name()`), and the `socket_name()` in `crates/sc-gui/src/daemon.rs`, `crates/sc/src/client.rs`, `crates/scd/src/server.rs`, `crates/sc-events/src/ipc.rs`, `crates/sc-voice/src/ipc.rs`
- **Bug:** with `SC_HOME` set, the app still used `simpleclip.sock`. Local sockets are machine wide (named pipes on Windows, abstract sockets on Linux), so a sandboxed copy connected to the real recorder instead of starting its own.
- **Fix:** one `ipc::socket_name()` in sc-core. `SC_SOCKET` wins; with `SC_HOME` set the name is `simpleclip-<FNV-1a of SC_HOME>.sock`; otherwise the default. Every caller uses it.

### Home says "You're covered" while nothing records
- **File:** `crates/sc-gui/src/screens/dashboard.rs` (`header`)
- **Fix:** the title follows the state: Paused, Needs permission, Not recording (Stopped), Waiting for a game, You're covered.
- **Linux only, skip:** the "Choose screen" button and the clickable "Needs permission" card (they open the Wayland share dialog).

### Clips toolbar buttons drawn over the tabs in a narrow window
- **File:** `crates/sc-gui/src/screens/gallery.rs` (`toolbar`, new `tool_buttons`, `tool_buttons_w`)
- **Fix:** when the four buttons don't fit beside the Game/Date/Folder/Bookmark tabs, they get their own 32 px row (`allocate_ui_with_layout`, not `with_layout`, which takes the whole height).

### Black thumbnail for clips that start with a fade in
- **File:** `crates/sc-ffmpeg/src/thumb.rs`
- **Bug:** `Target::Quarter` seeked to the keyframe before the quarter mark and took the first frame it decoded, often frame 0.
- **Fix:** `Target::Quarter` also sets `want_secs` to the quarter mark, so it decodes on to it. Test: `the_thumbnail_comes_from_a_quarter_in_not_the_first_frame`.

### Built-in presets turn the microphone back on
- **File:** `crates/sc-gui/src/presets.rs`
- **Bug:** applying Balanced, Light or Sharp set mic, desktop sound, cursor and tracks to the preset's values (mic on).
- **Fix:** `Preset` gets `#[serde(skip)] built_in: bool`. Built-ins only set fps, bitrate, length, keyframes, GPU convert and resolution. A preset the user saved still restores everything. Test: `built_in_presets_keep_the_users_mic_sound_and_cursor`.

### Custom bitrate shown as "25000 kbps"
- **File:** `crates/sc-gui/src/screens/settings.rs` (`choice_labeled`, `mbps_label`)
- **Fix:** the extra Video quality button reads "25 Mbps", the same unit as the Bitrate field.

### "colour" and "color" mixed
- **Files:** `crates/sc-gui/src/screens/settings.rs`, `crates/sc-gui/src/screens/wizard.rs`, `crates/sc-gui/src/widgets.rs` (`matches_query`, `spelling`)
- **Fix:** "Accent colour" and "Pick the colours you like", like the rest of the app. Settings search treats colour and color the same.

### Setup guide opened again can't be left
- **File:** `crates/sc-gui/src/screens/wizard.rs` (`reopened`, `buttons`, `view`)
- **Fix:** when setup was already finished, a Close button sits left of Back and Esc closes it too.

### Raw "capture is not running" error
- **File:** `crates/scd/src/state.rs` (Windows has it in three places)
- **Fix:** "Nothing is being recorded right now".

### `sc --help` has no descriptions
- **File:** `crates/sc/src/main.rs`
- **Fix:** a doc comment on every command and on the less obvious flags.

### AV1 can be chosen but never records
- **Files:** `crates/sc-ffmpeg/src/lib.rs` (`encode_order`, new `AV1_ORDER`), `crates/sc-core/src/encode.rs` (`Codec::label`), `crates/sc-core/src/config.rs` (`video_kbps`), `crates/sc-gui/src/screens/settings.rs` (`quality`), `crates/sc-gui/src/screens/dashboard.rs`
- **Bug:** `codec = "av1"` is accepted in the config, but its encoder list is empty, so H.264 is always recorded.
- **Fix:** list the AV1 encoders (on Windows `av1_nvenc`, `av1_amf`, `av1_qsv`), give AV1 55% of the H.264 bitrate, and offer it under Video format. A card without AV1 falls back to H.264 as HEVC does.
- **Not tried yet** on a card that encodes AV1.

### Picking another monitor doesn't start a recorder that failed to start
- **Files:** `crates/scd/src/state.rs` (`apply_config`, new `capturing`), `crates/scd/src/main.rs` (the retry loop)
- **Bug:** a settings change only restarts a pipeline that is running. If restarting on a new monitor failed, choosing a working one does nothing until the recorder is restarted.
- **Fix:** also start when the state is `NeedsConsent` and the monitor changed. The start-up retry loop stops once something else got capture going.
