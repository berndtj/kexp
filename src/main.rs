//! KEXP 90.3 FM radio player for the system tray.

mod api;
mod app;
mod archive;
mod config;
mod dialogs;
mod icons;
mod loudness;
mod mpris;
mod notifier;
mod nowplaying;
mod player;
mod rt;
mod showplaylist;
mod spectrum;
mod spotify;
mod spotify_errors;
mod spotify_match;
mod text;
mod tracks;
mod tray;
mod visualizer;
mod window;

mod ui {
    slint::include_modules!();
}

use clap::Parser;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_ID: &str = "kexp";
pub const APP_NAME: &str = "KEXP";
/// The four-bar logo, as named in the icon theme. Not "kexp": Plasma may
/// still have an older icon cached under that name.
pub const ICON_NAME: &str = "kexp-bars";

#[derive(Parser)]
#[command(name = "kexp", version, about = "KEXP 90.3 FM radio player for the system tray")]
struct Args {
    /// Start playing immediately.
    #[arg(short, long)]
    play: bool,
    /// Open the Now Playing window.
    #[arg(short, long)]
    window: bool,
    /// Enable debug logging.
    #[arg(short, long)]
    verbose: bool,
    /// Save a picture of the Now Playing window to this PNG file, then quit.
    #[arg(long, hide = true, value_name = "PNG")]
    snapshot: Option<std::path::PathBuf>,
    /// Play the archive from this many hours ago (for testing).
    #[arg(long, hide = true, value_name = "HOURS")]
    archive_hours_ago: Option<f64>,
}

fn main() {
    let args = Args::parse();
    env_logger::Builder::new()
        .filter_level(if args.verbose { log::LevelFilter::Debug } else { log::LevelFilter::Info })
        .filter_module("zbus", log::LevelFilter::Warn)
        .filter_module("tracing", log::LevelFilter::Warn)
        .format_timestamp_millis()
        .parse_default_env()
        .init();

    if let Err(err) = gstreamer::init() {
        eprintln!("kexp: GStreamer is not available: {err}");
        std::process::exit(1);
    }
    quiet_pipewire_caps_criticals();
    std::process::exit(app::run(app::Options {
        play: args.play,
        show_window: args.window || args.snapshot.is_some(),
        snapshot: args.snapshot,
        archive_hours_ago: args.archive_hours_ago,
    }));
}

/// GStreamer's PipeWire plugin turns an audio device that supports exactly one
/// rate or channel count into an integer range whose start equals its end, which
/// GStreamer rejects with a pair of CRITICAL messages per device. They happen while
/// the Output menu lists devices, are harmless, and flood the terminal on some
/// machines (virtual machines in particular), so drop just those two; every other
/// GStreamer message still goes to GLib's default handler.
fn quiet_pipewire_caps_criticals() {
    use gstreamer::glib;
    glib::log_set_handler(
        Some("GStreamer"),
        glib::LogLevels::LEVEL_CRITICAL | glib::LogLevels::LEVEL_WARNING,
        false,
        false,
        |domain, level, message| {
            if message.contains("gst_value_collect_int_range")
                || message.contains("range start is not smaller than end")
            {
                return;
            }
            glib::log_default_handler(domain, level, Some(message));
        },
    );
}
