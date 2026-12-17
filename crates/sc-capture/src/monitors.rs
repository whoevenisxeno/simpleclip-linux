//! What can be captured: the monitors (from the compositor on Wayland, from
//! RandR on X11) and the audio devices (from PipeWire's PulseAudio-compatible
//! `pactl`).

use crate::{Error, Result};
use sc_core::audio::AudioDevice;
use sc_core::capture::MonitorInfo;
use std::process::Command;

/// The monitors, primary first. On Wayland the recorded screen is still picked
/// in the portal's dialog; the list is shown so people know what they have.
pub fn list_monitors() -> Result<Vec<MonitorInfo>> {
    let mut list = match crate::Backend::detect() {
        crate::Backend::X11 => crate::x11::monitors()?
            .into_iter()
            .map(|(name, a, primary)| MonitorInfo {
                id: name.clone(),
                name,
                width: a.width.into(),
                height: a.height.into(),
                refresh_mhz: 0,
                primary,
                x: a.x.into(),
                y: a.y.into(),
            })
            .collect(),
        crate::Backend::Portal => wl::outputs().unwrap_or_default(),
    };
    list.sort_by_key(|m| !m.primary);
    Ok(list)
}

mod wl {
    use sc_core::capture::MonitorInfo;
    use wayland_client::protocol::{wl_output, wl_registry};
    use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};

    #[derive(Default)]
    struct State {
        outputs: Vec<(wl_output::WlOutput, MonitorInfo)>,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for State {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            {
                if interface == "wl_output" {
                    let o =
                        registry.bind::<wl_output::WlOutput, _, _>(name, version.min(4), qh, ());
                    let n = state.outputs.len();
                    state.outputs.push((
                        o,
                        MonitorInfo {
                            id: n.to_string(),
                            name: format!("Screen {}", n + 1),
                            width: 0,
                            height: 0,
                            refresh_mhz: 0,
                            primary: n == 0,
                            x: 0,
                            y: 0,
                        },
                    ));
                }
            }
        }
    }

    impl Dispatch<wl_output::WlOutput, ()> for State {
        fn event(
            state: &mut Self,
            output: &wl_output::WlOutput,
            event: wl_output::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            let Some((_, m)) = state.outputs.iter_mut().find(|(o, _)| o == output) else {
                return;
            };
            match event {
                wl_output::Event::Geometry { x, y, .. } => {
                    m.x = x;
                    m.y = y;
                }
                wl_output::Event::Mode {
                    flags,
                    width,
                    height,
                    refresh,
                } => {
                    if let WEnum::Value(f) = flags {
                        if f.contains(wl_output::Mode::Current) {
                            m.width = width.max(0) as u32;
                            m.height = height.max(0) as u32;
                            m.refresh_mhz = refresh.max(0) as u32;
                        }
                    }
                }
                wl_output::Event::Name { name } => {
                    m.id = name.clone();
                    m.name = name;
                }
                wl_output::Event::Description { description } => {
                    if !description.is_empty() {
                        m.name = format!("{} ({description})", m.id);
                    }
                }
                _ => {}
            }
        }
    }

    pub fn outputs() -> Option<Vec<MonitorInfo>> {
        let conn = Connection::connect_to_env().ok()?;
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        let _registry = conn.display().get_registry(&qh, ());
        let mut state = State::default();
        queue.roundtrip(&mut state).ok()?;
        queue.roundtrip(&mut state).ok()?;
        Some(state.outputs.into_iter().map(|(_, m)| m).collect())
    }
}

fn pactl(kind: &str) -> Result<Vec<serde_json::Value>> {
    let out = Command::new("pactl")
        .args(["--format=json", "list", kind])
        .output()
        .map_err(|e| Error::Other(format!("pactl: {e}")))?;
    if !out.status.success() {
        return Err(Error::Other("pactl failed".into()));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| Error::Other(format!("pactl output: {e}")))
}

/// Outputs that can be tapped for desktop audio (`is_monitor: true`, ids for
/// `Options::audio_device`) and microphones (`is_monitor: false`, ids for
/// `Options::mic_device`). Ids are PipeWire node names.
pub fn list_audio_devices() -> Result<Vec<AudioDevice>> {
    let mut out = Vec::new();
    for (kind, is_monitor) in [("sinks", true), ("sources", false)] {
        for d in pactl(kind)? {
            let id = d["name"].as_str().unwrap_or_default().to_string();
            // A source that is a sink's monitor is not a microphone.
            if id.is_empty() || (!is_monitor && id.ends_with(".monitor")) {
                continue;
            }
            let name = d["description"].as_str().unwrap_or(&id).to_string();
            out.push(AudioDevice {
                id,
                name,
                is_monitor,
            });
        }
    }
    Ok(out)
}
