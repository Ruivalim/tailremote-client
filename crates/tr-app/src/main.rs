//! `tailremote`: native viewer for TailRemote hosts.
//!
//!   tailremote            connection screen
//!   tailremote <host>     connect straight away (MagicDNS name or URL)

mod annexb;
mod config;
mod connect;
mod geometry;
mod keys;
mod platform;

fn main() -> std::process::ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let host = std::env::args().nth(1);
    if host.as_deref().is_some_and(|h| h == "-h" || h == "--help") {
        eprintln!("usage: tailremote [host-name-or-url]");
        return std::process::ExitCode::SUCCESS;
    }
    platform::run(host)
}
