//! `tailremote`: native viewer for TailRemote hosts.
//!
//!   tailremote            connection screen
//!   tailremote <host>     connect straight away (MagicDNS name or URL)

// Only the macOS front end exists so far; elsewhere the portable modules are
// built and tested but nothing calls them yet.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

mod annexb;
mod closing;
mod config;
mod connect;
mod geometry;
mod hosts;
mod jitter;
mod keys;
mod meter;
mod mouse;
mod pads;
mod platform;
mod reveal;

fn main() -> std::process::ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let host = std::env::args().nth(1);
    if host.as_deref().is_some_and(|h| h == "-h" || h == "--help") {
        eprintln!("usage: tailremote [host-name-or-url]");
        return std::process::ExitCode::SUCCESS;
    }
    platform::run(host)
}
