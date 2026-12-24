//! `tr-pad`: gamepad and game mouse daemon for the host. Receives their
//! state from the TailRemote client over UDP and plays it on virtual Xbox
//! 360 pads and a virtual mouse.
//!
//!   tr-pad [--bind ADDR] [--port N]
//!
//! Linux only (uinput). The user needs write access to /dev/uinput, which
//! Steam's udev rules already grant to the logged in user.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod daemon;
mod mouse;
#[cfg(target_os = "linux")]
mod uinput;
mod xpad;

use std::process::ExitCode;

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    use std::net::{SocketAddr, UdpSocket};
    use std::time::{Duration, Instant};
    use tr_core::mouse::Packet as MousePacket;
    use tr_core::pad::{DEFAULT_PORT, Packet};

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mut bind = "0.0.0.0".to_string();
    let mut port = DEFAULT_PORT;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let value = args.next();
        match (a.as_str(), value) {
            ("--bind", Some(v)) => bind = v,
            ("--port", Some(v)) => match v.parse() {
                Ok(p) => port = p,
                Err(_) => return usage(),
            },
            _ => return usage(),
        }
    }
    let addr: SocketAddr = match format!("{bind}:{port}").parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("tr-pad: bad address {bind}:{port}: {e}");
            return ExitCode::from(2);
        }
    };
    let socket = match UdpSocket::bind(addr) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("tr-pad: cannot listen on {addr}: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = socket.set_read_timeout(Some(Duration::from_millis(100))) {
        eprintln!("tr-pad: {e}");
        return ExitCode::FAILURE;
    }
    log::info!("listening on udp {addr}");

    let mut daemon = daemon::Daemon::new(uinput::Uinput::xbox360);
    let mut mouse = mouse::Mouse::new(uinput::Uinput::mouse, Instant::now());
    let mut buf = [0u8; 64];
    loop {
        match socket.recv_from(&mut buf) {
            Ok((n, from)) => {
                let now = Instant::now();
                if let Some(p) = Packet::decode(&buf[..n]) {
                    daemon.on_packet(p, now);
                } else if let Some(p) = MousePacket::decode(&buf[..n]) {
                    if let Some(ack) = mouse.on_packet(p, now)
                        && let Err(e) = socket.send_to(&ack.encode(), from)
                    {
                        log::debug!("ack to {from}: {e}");
                    }
                } else {
                    log::debug!("ignoring {n} byte datagram from {from}");
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(e) => log::warn!("recv: {e}"),
        }
        daemon.tick(Instant::now());
        mouse.tick(Instant::now());
    }
}

#[cfg(target_os = "linux")]
fn usage() -> ExitCode {
    eprintln!("usage: tr-pad [--bind ADDR] [--port N]");
    ExitCode::from(2)
}

#[cfg(not(target_os = "linux"))]
fn main() -> ExitCode {
    eprintln!("tr-pad runs on the Linux host (it needs uinput)");
    ExitCode::FAILURE
}
