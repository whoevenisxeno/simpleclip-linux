mod client;

use anyhow::Result;
use clap::{Parser, Subcommand};
use sc_core::ipc::{Request, Response};

#[derive(Parser)]
#[command(name = "sc", about = "SimpleClip control client")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Save the replay buffer as a clip.
    Save {
        /// Keep only this many of the last seconds.
        #[arg(long)]
        last: Option<u32>,
    },
    /// Save a picture of the screen.
    Screenshot,
    /// Start a recording that keeps going until `sc stop`.
    Record,
    /// Stop the recording started with `sc record`.
    Stop,
    /// Show what the recorder is doing.
    Status {
        /// Print it as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Stop keeping the buffer until `sc resume`.
    Pause,
    /// Keep the buffer again after `sc pause`.
    Resume,
    /// Close the recorder.
    Quit,
    /// Make a picture of a clip.
    Thumbnail {
        path: std::path::PathBuf,
        #[arg(long, default_value_t = 480)]
        width: u32,
        /// The second to take it from (default: a quarter in).
        #[arg(long)]
        at: Option<f64>,
    },
    /// Save a copy of a clip cut to the given seconds.
    Trim {
        path: std::path::PathBuf,
        #[arg(long, default_value_t = 0.0)]
        start: f64,
        #[arg(long)]
        end: f64,
    },
    /// Save a smaller copy of a clip that fits under a size.
    Compress {
        path: std::path::PathBuf,
        /// The most it may weigh, in MB.
        #[arg(long, default_value_t = 10)]
        mb: u32,
        #[arg(long)]
        height: Option<u32>,
        #[arg(long)]
        fps: Option<u32>,
        /// Leave the sound out.
        #[arg(long)]
        mute: bool,
    },
    /// Bring the SimpleClip window up (or put it away if it is in front).
    Open,
    /// Forget the screen chosen in the share dialog and ask again.
    ChooseScreen,
    /// Run one of your own shortcuts (Settings > Hotkeys > More shortcuts),
    /// counting from 0.
    Shortcut { index: u32 },
    /// List displays that can be captured.
    Monitors,
    /// List speakers and microphones that can be recorded.
    AudioDevices,
    /// Show a sample save card.
    TestNotification,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let (req, json) = match cli.command {
        Command::Save { last } => (Request::Save { last_secs: last }, false),
        Command::Screenshot => (Request::Screenshot, false),
        Command::Record => (Request::Record, false),
        Command::Stop => (Request::Stop, false),
        Command::Status { json } => (Request::Status, json),
        Command::Pause => (Request::Pause, false),
        Command::Resume => (Request::Resume, false),
        Command::Quit => (Request::Shutdown, false),
        Command::Thumbnail { path, width, at } => {
            let path = std::path::absolute(&path).unwrap_or(path);
            let req = match at {
                Some(secs) => Request::Frame { path, secs, width },
                None => Request::Thumbnail { path, width },
            };
            (req, false)
        }
        Command::Trim { path, start, end } => (
            Request::Trim {
                path: std::path::absolute(&path).unwrap_or(path),
                start_secs: start,
                end_secs: end,
                dest: Default::default(),
            },
            false,
        ),
        Command::Compress {
            path,
            mb,
            height,
            fps,
            mute,
        } => (
            Request::Compress {
                path: std::path::absolute(&path).unwrap_or(path),
                target_mb: mb,
                max_height: height,
                max_fps: fps,
                mute,
            },
            false,
        ),
        Command::Open => (Request::OpenWindow, false),
        Command::ChooseScreen => (Request::ChooseScreen, false),
        Command::Shortcut { index } => (Request::Shortcut { index }, false),
        Command::Monitors => (Request::ListMonitors, false),
        Command::AudioDevices => (Request::ListAudioDevices, false),
        Command::TestNotification => (Request::TestNotification, false),
    };

    let opening = matches!(req, Request::OpenWindow);
    let resp = match client::request(req) {
        // The app starts the recorder itself, so the shortcut works without one.
        Err(_) if opening && open_app() => return Ok(()),
        r => r?,
    };
    match resp {
        Response::Status(s) if json => println!("{}", serde_json::to_string_pretty(&s)?),
        Response::Status(s) => print_status(&s),
        Response::Saved {
            path,
            duration_secs,
        } => {
            println!("saved {} ({:.1}s)", path.display(), duration_secs)
        }
        Response::Monitors { monitors: m } => {
            for mon in m {
                println!(
                    "{:<3} {} ({}x{}{})",
                    mon.id,
                    mon.name,
                    mon.width,
                    mon.height,
                    if mon.primary { ", primary" } else { "" }
                );
            }
        }
        Response::AudioDevices { devices: d } => {
            for dev in d {
                println!("{}  {}", dev.id, dev.name);
            }
        }
        Response::Probed { duration_secs } => println!("{duration_secs:.2}s"),
        Response::Thumbnail { path } => println!("{}", path.display()),
        Response::Ok | Response::Pong => println!("ok"),
        Response::Region { width, height, .. } => println!("{width}x{height} picture"),
        Response::Error { message } => {
            eprintln!("error: {message}");
            std::process::exit(1);
        }
    }
    Ok(())
}

fn print_status(s: &sc_core::ipc::StatusReport) {
    println!("state:     {:?}", s.state);
    if s.waiting {
        println!("waiting:   for a game");
    }
    println!("recording: {}", s.recording);
    println!(
        "buffer:    {}s ({:.0}% full)",
        s.buffer_secs,
        s.buffer_fill * 100.0
    );
    match &s.monitor {
        Some(m) => println!("monitor:   {} ({}x{})", m.name, m.width, m.height),
        None => println!("monitor:   none"),
    }
    match s.encoder {
        Some(e) => println!("encoder:   {:?}", e),
        None => println!("encoder:   none"),
    }
    println!("drift:     {:.1} ms", s.drift_ms);
    println!("daemon:    v{}", s.daemon_version);
}

/// Start the app installed beside this program (or on PATH).
fn open_app() -> bool {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("sc-gui")))
        .filter(|p| p.exists());
    std::process::Command::new(beside.unwrap_or_else(|| "sc-gui".into()))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}
