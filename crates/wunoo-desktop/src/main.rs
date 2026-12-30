// Or Windows would open a terminal with it.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
compile_error!("Only Linux, Windows and macOS have what it takes.");

mod app;
#[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "others ask nobody, and tell of everything"))]
mod beside;
mod browser;
mod copies;
mod film;
#[cfg_attr(target_os = "macos", allow(dead_code, reason = "nothing can be dragged to a device there yet"))]
mod goods;
mod hush;
mod input;
mod ipc;
mod kept;
#[cfg(not(target_os = "linux"))]
mod later;
#[cfg(target_os = "linux")]
mod linux;
mod log;
#[cfg(target_os = "macos")]
mod mac;
#[cfg_attr(target_os = "macos", allow(dead_code, reason = "nothing goes over an edge there yet"))]
mod mark;
#[cfg_attr(target_os = "macos", allow(dead_code, reason = "nothing goes by Bluetooth there yet"))]
mod nearby;
#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
mod nfs;
#[cfg(test)]
mod pair;
mod popup;
mod recent;
mod settings;
mod side;
mod status;
mod ui;
mod view;
#[cfg(not(target_os = "macos"))]
mod webcam;
#[cfg(windows)]
mod windows;

/// What only the system that it runs on can do. Each has the same parts, with the same names.
#[cfg(target_os = "linux")]
use linux as system;
#[cfg(target_os = "macos")]
use mac as system;
#[cfg(windows)]
use windows as system;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use ipc::Request;

#[derive(Parser)]
#[command(name = "wunoo", version, about = "Your devices, working as one")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
    /// Run without a window
    #[arg(long)]
    headless: bool,
    /// Start in the background, showing only the status icon
    #[arg(long)]
    hidden: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show devices, media, messages and transfers as JSON
    Status,
    /// Send files or folders
    Send {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Device name; needed only if there are several
        #[arg(long)]
        to: Option<String>,
    },
    /// Open a link on another device
    Open { url: String, #[arg(long)] to: Option<String> },
    /// Move what is playing here to another device
    Continue { player: Option<String>, #[arg(long)] to: Option<String> },
    /// Move what is playing on another device here, or on to a third one
    Take { player: Option<String>, #[arg(long)] from: Option<String>, #[arg(long)] to: Option<String> },
    /// Pair: shows a QR code, or connects to a wunoo:// link or an address
    Pair { target: Option<String> },
    /// Answer whether the pairing codes match
    Confirm { #[arg(value_parser = clap::builder::BoolishValueParser::new(), action = clap::ArgAction::Set)] yes: bool },
    /// Remove a device, from all of yours
    Unpair { device: String },
    /// Reply to a conversation listed by `status`
    Reply { chat: String, text: String },
    /// Send a text message through the phone
    Sms { number: String, text: String },
    /// Start a phone call
    Call { number: String },
    /// Answer the ringing call
    Answer,
    /// Bring the sound of the call to this computer, or give it back to the phone
    Talk { #[arg(long)] back: bool },
    /// Turn the microphone of this computer off or on during a call
    Mute,
    /// Get the newest picture from a phone, or the one with this name, and open it
    Photo { name: Option<String> },
    /// Open a folder on another device; `wunoo status` lists what is in it
    Ls { path: Option<String>, #[arg(long)] on: Option<String> },
    /// Look for a file or folder by name on another device; `wunoo status` lists what was found
    Find { name: String, path: Option<String>, #[arg(long)] on: Option<String> },
    /// Get a file or folder from another device
    Get { path: String, #[arg(long)] on: Option<String> },
    /// Let your devices look through a folder on this computer, or, without one, stop that
    Share { dir: Option<PathBuf>, /// They may also change what is in it; what they delete goes to the bin
        #[arg(long)] changes: bool },
    /// Let your devices start a program of this computer; without a name, lists what they may
    Allow { name: Option<String>, /// Not a program from the menu, but this, as in a terminal
        #[arg(long)] command: Option<String>, /// Not any more
        #[arg(long)] no: bool },
    /// Play what plays here on all devices at the same moment, or on one more
    Everywhere { #[arg(long)] on: Option<String>, /// No longer
        #[arg(long)] off: bool },
    /// How loud another device is, 0 to 100
    Volume { #[arg(value_parser = clap::value_parser!(u8).range(0..=100))] percent: u8, #[arg(long)] on: Option<String> },
    /// Hang up or decline
    Hangup,
    /// Search the phone's contacts
    Contacts { query: String },
    /// Control what plays, on whichever device: play-pause, next, previous, or seconds to seek to
    Media { action: String, /// On another device
        #[arg(long)] on: Option<String> },
    /// Put text on the clipboard of your other devices, or of one
    Copy { text: String, #[arg(long)] to: Option<String> },
    /// Do something with another device, such as "lock"; `wunoo status` lists what it can do
    Do { what: String, #[arg(long)] on: Option<String> },
    /// Make a device ring
    Ring { device: Option<String>, #[arg(long)] off: bool },
    /// See the screen of another device here, once someone agrees there
    See { device: Option<String>, /// Through its camera instead
        #[arg(long)] camera: bool },
    /// Make this computer a wireless display, for DeX of a Samsung or the screen of any phone.
    /// Nothing is needed on the phone
    Display { #[arg(long)] stop: bool },
    /// Say on which side of this screen a device lies. Push the pointer over that edge, and mouse
    /// and keyboard go on working there. Without a side, no longer
    Beside { #[arg(long)] device: Option<String>, side: Option<side::Side> },
    /// Open the folders of another device in the file manager. They stay there while it is near,
    /// and every program can open what is in them
    Folders { device: Option<String>, /// No longer
        #[arg(long)] off: bool },
    /// Keep every new photo and video of a phone on this computer, in the folder for pictures
    Keep { device: Option<String>, /// No longer
        #[arg(long)] off: bool },
    /// Let all programs on this computer use the camera of a phone, for calls in the browser and
    /// such. The system asks for your password
    Camera { /// No longer
        #[arg(long)] off: bool },
    /// Let all programs on this computer hear through a phone, also those that record already. It
    /// asks you there
    Microphone { device: Option<String>, /// They use what they did before
        #[arg(long)] off: bool },
    /// Show the screen of this computer on another device
    Screen { #[arg(long)] to: Option<String>, /// Show it on the phone where you talk in an app, to be shared there
        #[arg(long)] call: bool, /// No longer show it
        #[arg(long)] stop: bool },
    /// Use a device as one more monitor of this computer, or no longer
    Monitor { device: Option<String> },
    /// Add Wunoo to the application menu, the file manager and browsers
    Install,
    /// Undo that. Your devices and settings stay
    #[cfg(not(target_os = "linux"))]
    Uninstall,
    /// Lay out the files of a system package below this folder
    #[command(hide = true)]
    Package { root: PathBuf },
    /// Pictures of every page with made-up devices, for whoever works on Wunoo
    #[cfg(debug_assertions)]
    #[command(hide = true)]
    Gallery { dir: PathBuf, #[arg(default_value = "")] only: String },
    /// Open the field that does anything, over whatever is in front
    Type,
    /// Stop the running instance
    Quit,
    /// Whether all users can have the camera of a phone. Only for an administrator, whom Wunoo asks
    #[cfg(windows)]
    #[command(hide = true)]
    CameraForAll { on: String },
    /// Used by the browser extension
    #[command(hide = true)]
    NativeHost,
}

fn main() -> Result<()> {
    // Browsers append their own arguments after the ones in the host manifest.
    let args: Vec<String> = std::env::args().collect();
    let native = args.get(1).is_some_and(|a| a == "native-host" || a.starts_with("chrome-extension://"))
        || args.get(1).is_some_and(|a| a.ends_with("app.wunoo.host.json"));
    if native {
        return tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(ipc::native_host());
    }
    #[cfg(windows)]
    system::driver::use_terminal();
    let cli = Cli::parse();
    settings::speak(&settings::Settings::load(&settings::data_dir()).language);
    let log = tracing_subscriber::fmt().with_env_filter(
        tracing_subscriber::EnvFilter::try_from_env("WUNOO_LOG")
            .unwrap_or_else(|_| "warn,wunoo=info,wunoo_core=info,mdns_sd=off".into()),
    );
    let Some(cmd) = cli.cmd else {
        let lines = log::Log::to(said_to());
        let _last = lines.last();
        log.with_writer(move || lines.clone()).init();
        system::driver::keep_pictures_whole();
        #[cfg(target_os = "macos")]
        system::install::settle();
        return app::run(cli.headless, cli.hidden);
    };
    log.with_writer(std::io::stderr).init();
    // `wunoo status | head` ends quietly, like other commands.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let q = match cmd {
        Cmd::NativeHost => unreachable!("handled above"),
        Cmd::Install => return system::install::install(),
        #[cfg(windows)]
        Cmd::CameraForAll { on } => return system::webcam::for_all(on != "off"),
        #[cfg(not(target_os = "linux"))]
        Cmd::Uninstall => return system::install::uninstall(),
        Cmd::Package { root } => return system::install::package(&root),
        #[cfg(debug_assertions)]
        Cmd::Gallery { dir, only } => return ui::gallery::take(&dir, &only),
        Cmd::Status => Request::Status,
        Cmd::Send { paths, to } => {
            // The instance runs in another directory.
            let paths = paths.iter().map(std::path::absolute).collect::<std::io::Result<_>>()?;
            Request::Send { paths, to }
        }
        Cmd::Open { url, to } => Request::Open { url, to },
        Cmd::Continue { player, to } => Request::Continue { player, to },
        Cmd::Take { player, from, to } => Request::Take { player, from, to },
        Cmd::Pair { target } => Request::Pair { target },
        Cmd::Confirm { yes } => Request::Confirm { yes },
        Cmd::Unpair { device } => Request::Unpair { device },
        Cmd::Reply { chat, text } => Request::Reply { chat, text },
        Cmd::Sms { number, text } => Request::Sms { number, text },
        Cmd::Call { number } => Request::Call { number },
        Cmd::Answer => Request::Answer,
        Cmd::Hangup => Request::Hangup,
        Cmd::Ls { path, on } => Request::Ls { path, on },
        Cmd::Find { name, path, on } => Request::Find { name, path, on },
        Cmd::Get { path, on } => Request::Get { path, on },
        Cmd::Share { dir, changes } => Request::Share { dir: dir.map(std::path::absolute).transpose()?, changes },
        Cmd::Allow { name, command, no } => Request::Allow { name, command, no },
        Cmd::Photo { name } => Request::Photo { name },
        Cmd::Everywhere { on, off } => Request::Everywhere { on, off },
        Cmd::Volume { percent, on } => Request::Volume { percent, on },
        Cmd::Talk { back } => Request::Talk { back },
        Cmd::Mute => Request::Mute,
        Cmd::Contacts { query } => Request::Contacts { query },
        Cmd::Media { action, on } => Request::Media { action, on },
        Cmd::Copy { text, to } => Request::Copy { text, to },
        Cmd::Ring { device, off } => Request::Ring { device, off },
        Cmd::Do { what, on } => Request::Do { what, on },
        Cmd::See { device, camera } => Request::See { device, camera },
        Cmd::Beside { device, side } => Request::Beside { side, device },
        Cmd::Folders { device, off } => Request::Folders { device, off },
        Cmd::Keep { device, off } => Request::Keep { device, off },
        Cmd::Microphone { device, off } => Request::Microphone { device, off },
        Cmd::Display { stop } => Request::Display { stop },
        Cmd::Camera { off } => Request::Camera { off },
        Cmd::Monitor { device } => Request::Monitor { device },
        Cmd::Screen { to, call, stop } => Request::Screen { to, call, stop },
        Cmd::Type => Request::Type,
        Cmd::Quit => Request::Quit,
    };
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let v = rt.block_on(ipc::request(&q))?;
    match (&q, &v) {
        (Request::Pair { target: None }, serde_json::Value::String(link)) => {
            println!("{}\nScan this with Wunoo on the other device, or run there:\n\n  wunoo pair '{link}'\n", terminal_qr(link)?);
        }
        (_, serde_json::Value::Null) => {}
        (_, serde_json::Value::String(s)) => println!("{s}"),
        _ => println!("{}", serde_json::to_string_pretty(&v)?),
    }
    Ok(())
}

/// Where Wunoo says what it does.
fn said_to() -> Box<dyn std::io::Write + Send> {
    #[cfg(windows)]
    if !system::driver::has_terminal() {
        let dir = settings::data_dir();
        let file = std::fs::create_dir_all(&dir).and_then(|()| std::fs::File::create(dir.join("wunoo.log")));
        return file.map_or_else(|_| Box::new(std::io::sink()) as _, |f| Box::new(f) as _);
    }
    Box::new(std::io::stderr())
}

fn terminal_qr(text: &str) -> Result<String> {
    Ok(qrcode::QrCode::new(text)?
        .render::<qrcode::render::unicode::Dense1x2>()
        .dark_color(qrcode::render::unicode::Dense1x2::Light)
        .light_color(qrcode::render::unicode::Dense1x2::Dark)
        .build())
}
