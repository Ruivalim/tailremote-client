//! Headless test client.
//!
//!   tr-probe scan
//!   tr-probe connect <host-url-or-name> [--seconds N] [--dump out.h264]
//!                    [--display ID] [--h265] [--wiggle] [--audio]
//!   tr-probe pad <host-name-or-ip> [--port N]
//!
//! `connect` streams for N seconds, reports frame counts and can dump the raw
//! Annex B stream to a file (playable with ffplay/ffprobe). `--wiggle` moves
//! the remote pointer in a small circle around the screen centre, to check
//! the input path end to end. `pad` talks to `tr-pad` on the host: it holds
//! A for a second, sweeps the left stick, then disconnects the pad. `mouse`
//! moves the host's pointer 200 to the right and back, and prints the ping.

use std::fs::File;
use std::io::Write;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use tr_core::api::StreamMode;
use tr_core::discovery::{self, DEFAULT_PORT};
use tr_core::input::InputEvent;
use tr_core::{Codec, HostClient, Session, SessionConfig, SessionEvent};

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  tr-probe scan\n  tr-probe connect <host> [--seconds N] [--dump FILE] \
         [--display ID] [--h265] [--wiggle] [--audio]\n  tr-probe pad <host> [--port N]\n  tr-probe mouse <host> [--port N]"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("scan") => scan(),
        Some("connect") if args.len() >= 2 => connect(&args[1], &args[2..]),
        Some("pad") if args.len() >= 2 => pad(&args[1], &args[2..]),
        Some("mouse") if args.len() >= 2 => mouse(&args[1], &args[2..]),
        _ => return usage(),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

type Res = Result<(), Box<dyn std::error::Error>>;

fn scan() -> Res {
    let tailnet = discovery::read_tailnet()?;
    let started = Instant::now();
    let found = discovery::scan(&tailnet, DEFAULT_PORT, Duration::from_secs(3));
    eprintln!(
        "probed {} online peers in {:?}",
        tailnet.online_peers().count(),
        started.elapsed()
    );
    if found.is_empty() {
        println!("no TailRemote hosts found");
    }
    for h in found {
        let d = h.status.primary_display();
        println!(
            "{}\t{}\t{}\t{}",
            h.status.name,
            h.url,
            h.status.platform,
            d.map(|d| format!("{} {}x{}", d.id, d.pixel_width, d.pixel_height))
                .unwrap_or_else(|| "no display".into())
        );
    }
    Ok(())
}

fn resolve_url(host: &str) -> Res2<String> {
    if host.starts_with("https://") || host.starts_with("http://") {
        return Ok(host.to_string());
    }
    let tailnet = discovery::read_tailnet()?;
    let node = tailnet
        .online_peers()
        .find(|n| {
            n.host_name.eq_ignore_ascii_case(host)
                || n.fqdn().is_some_and(|f| f.starts_with(&format!("{host}.")))
        })
        .ok_or_else(|| format!("no online tailnet peer named {host}"))?;
    let fqdn = node.fqdn().ok_or("peer has no MagicDNS name")?;
    Ok(format!("https://{fqdn}:{DEFAULT_PORT}"))
}

type Res2<T> = Result<T, Box<dyn std::error::Error>>;

fn pad(host: &str, rest: &[String]) -> Res {
    use std::net::{ToSocketAddrs, UdpSocket};
    use tr_core::pad::{self, Packet, PadState, buttons};

    let port = match rest {
        [] => pad::DEFAULT_PORT,
        [flag, v] if flag == "--port" => v.parse()?,
        _ => return Err("usage: tr-probe pad <host> [--port N]".into()),
    };
    // A bare tailnet name resolves through MagicDNS like any other.
    let addr = (host, port)
        .to_socket_addrs()?
        .find(|a| a.is_ipv4())
        .ok_or_else(|| format!("{host} has no IPv4 address"))?;
    let sock = UdpSocket::bind("0.0.0.0:0")?;
    let session = std::process::id();
    let mut seq = 0u32;
    let mut send = |state: Option<PadState>| -> std::io::Result<()> {
        seq += 1;
        let p = Packet {
            index: 0,
            state,
            session,
            seq,
        };
        sock.send_to(&p.encode(), addr).map(|_| ())
    };
    eprintln!("sending to {addr}: A held 1 s, left stick sweep 2 s, then disconnect");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        let t = start.elapsed().as_secs_f32();
        let state = if t < 1.0 {
            PadState {
                buttons: buttons::A,
                ..PadState::NEUTRAL
            }
        } else {
            let a = (t - 1.0) * std::f32::consts::PI;
            PadState {
                lx: pad::axis(a.cos()),
                ly: pad::axis(a.sin()),
                ..PadState::NEUTRAL
            }
        };
        send(Some(state))?;
        std::thread::sleep(Duration::from_millis(16));
    }
    for _ in 0..3 {
        send(None)?;
    }
    eprintln!("done");
    Ok(())
}

fn mouse(host: &str, rest: &[String]) -> Res {
    use std::net::{ToSocketAddrs, UdpSocket};
    use tr_core::mouse::{Ack, MouseState, Packet};
    use tr_core::pad;

    let port = match rest {
        [] => pad::DEFAULT_PORT,
        [flag, v] if flag == "--port" => v.parse()?,
        _ => return Err("usage: tr-probe mouse <host> [--port N]".into()),
    };
    let addr = (host, port)
        .to_socket_addrs()?
        .find(|a| a.is_ipv4())
        .ok_or_else(|| format!("{host} has no IPv4 address"))?;
    let sock = UdpSocket::bind("0.0.0.0:0")?;
    sock.set_read_timeout(Some(Duration::from_millis(500)))?;
    let session = std::process::id();
    let mut trips = Vec::new();
    let mut lost = 0;
    let mut status = None;
    // Stay put for a second first: a new device takes a moment to be seen.
    let still = std::iter::repeat_n(0, 60);
    let path = still.chain(0..=100).chain((0..100).rev());
    let mut last = 0;
    for (i, step) in path.enumerate() {
        last = i as u32 + 1;
        let sent = Instant::now();
        let p = Packet {
            state: Some(MouseState {
                x: step * 2,
                ..MouseState::default()
            }),
            want_ack: true,
            session,
            seq: last,
        };
        sock.send_to(&p.encode(), addr)?;
        let mut buf = [0u8; 64];
        loop {
            match sock.recv(&mut buf) {
                Ok(n) => match Ack::decode(&buf[..n]) {
                    Some(a) if a.seq == last => {
                        trips.push(sent.elapsed());
                        status = Some(a.status);
                        break;
                    }
                    _ => {}
                },
                Err(_) => {
                    lost += 1;
                    break;
                }
            }
        }
        if status.is_none() && lost >= 4 {
            return Err("no answer: is an up to date tr-pad running there?".into());
        }
        std::thread::sleep(Duration::from_millis(16).saturating_sub(sent.elapsed()));
    }
    for k in 1..=3 {
        let p = Packet {
            state: None,
            want_ack: false,
            session,
            seq: last + k,
        };
        sock.send_to(&p.encode(), addr)?;
    }
    trips.sort();
    let at = |q: usize| trips[(trips.len() - 1) * q / 100];
    println!(
        "{:?}: {} answers, {lost} lost, median {:?}, p95 {:?}, max {:?}",
        status.expect("has answers"),
        trips.len(),
        at(50),
        at(95),
        at(100)
    );
    Ok(())
}

fn connect(host: &str, rest: &[String]) -> Res {
    let mut seconds = 10u64;
    let mut dump: Option<String> = None;
    let mut display: Option<String> = None;
    let mut codec = Codec::H264;
    let mut wiggle = false;
    let mut audio = false;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--seconds" => seconds = it.next().ok_or("--seconds needs a value")?.parse()?,
            "--dump" => dump = Some(it.next().ok_or("--dump needs a file")?.clone()),
            "--display" => display = Some(it.next().ok_or("--display needs an id")?.clone()),
            "--h265" => codec = Codec::H265,
            "--wiggle" => wiggle = true,
            "--audio" => audio = true,
            other => return Err(format!("unknown flag {other}").into()),
        }
    }

    let url = resolve_url(host)?;
    let client = HostClient::new(&url, Duration::from_secs(10));
    let status = client.status()?;
    if status.same_device {
        return Err("the host refuses connections from its own machine".into());
    }
    let display_id = match display {
        Some(d) => d,
        None => status
            .primary_display()
            .ok_or("host reports no displays")?
            .id
            .clone(),
    };
    let local_ip = discovery::read_tailnet()?
        .me
        .ipv4()
        .ok_or("this machine has no tailnet IPv4")?;
    eprintln!(
        "host {} ({url}), display {display_id}, local {local_ip}",
        status.name
    );

    let t0 = Instant::now();
    let session = Session::connect(
        client,
        SessionConfig {
            display_id,
            mode: StreamMode {
                fps: 60,
                max_bitrate_mbps: None,
            },
            codec,
            client_id: "tr-probe".into(),
            local_ip,
            max_size: None,
            audio,
        },
    )?;
    eprintln!(
        "session {} answered in {:?}",
        session.session_id,
        t0.elapsed()
    );

    let mut out = dump.as_deref().map(File::create).transpose()?;
    let mut frames = 0u64;
    let mut keyframes = 0u64;
    let mut gaps = 0u64;
    let mut bytes = 0u64;
    let mut first_frame: Option<Duration> = None;
    let mut input_ready = false;
    let end = Instant::now() + Duration::from_secs(seconds);
    let mut next_wiggle = Instant::now();
    let mut angle = 0f64;
    let mut closed: Option<String> = None;
    let (mut apackets, mut abytes, mut agaps) = (0u64, 0u64, 0u64);
    let mut asizes = std::collections::BTreeMap::<usize, u64>::new();

    while Instant::now() < end {
        match session.events().recv_timeout(Duration::from_millis(10)) {
            Ok(SessionEvent::Connected) => eprintln!("connected after {:?}", t0.elapsed()),
            Ok(SessionEvent::InputReady) => {
                eprintln!("input channel open");
                input_ready = true;
            }
            Ok(SessionEvent::Video(f)) => {
                if first_frame.is_none() {
                    first_frame = Some(t0.elapsed());
                    eprintln!(
                        "first frame after {:?} ({:?}, keyframe={})",
                        t0.elapsed(),
                        f.codec,
                        f.keyframe
                    );
                }
                frames += 1;
                keyframes += u64::from(f.keyframe);
                gaps += u64::from(!f.contiguous);
                bytes += f.data.len() as u64;
                if let Some(o) = out.as_mut() {
                    o.write_all(&f.data)?;
                }
            }
            Ok(SessionEvent::Audio(a)) => {
                if apackets == 0 {
                    eprintln!("first audio packet after {:?}", t0.elapsed());
                }
                apackets += 1;
                abytes += a.data.len() as u64;
                agaps += u64::from(!a.contiguous);
                *asizes.entry(a.data.len() / 100 * 100).or_default() += 1;
            }
            Ok(SessionEvent::HostText(t)) => eprintln!("host says: {t}"),
            Ok(SessionEvent::HostBinary(b)) => {
                log::debug!(
                    "host binary op=0x{:02x} len={}",
                    b.first().copied().unwrap_or(0),
                    b.len()
                )
            }
            Ok(SessionEvent::Closed(r)) => {
                closed = Some(r);
                break;
            }
            Err(_) => {}
        }
        if wiggle && input_ready && Instant::now() >= next_wiggle {
            angle += 0.15;
            session.send_input(InputEvent::MouseMove {
                x: 0.5 + 0.05 * angle.cos(),
                y: 0.5 + 0.05 * angle.sin(),
                mods: 0,
            });
            next_wiggle = Instant::now() + Duration::from_millis(16);
        }
    }

    let elapsed = first_frame
        .map(|f| t0.elapsed().saturating_sub(f))
        .unwrap_or_default();
    let fps = if elapsed.as_secs_f64() > 0.0 {
        frames as f64 / elapsed.as_secs_f64()
    } else {
        0.0
    };
    println!(
        "frames={frames} keyframes={keyframes} gaps={gaps} bytes={bytes} fps={fps:.1} mbps={:.2}",
        bytes as f64 * 8.0 / 1e6 / elapsed.as_secs_f64().max(0.001)
    );
    if audio {
        println!(
            "audio packets={apackets} gaps={agaps} kbps={:.0} sizes(by 100 B)={asizes:?}",
            abytes as f64 * 8.0 / 1e3 / elapsed.as_secs_f64().max(0.001)
        );
    }
    session.close();
    if let Some(r) = closed {
        return Err(format!("session closed early: {r}").into());
    }
    if frames == 0 {
        return Err("no video frames received".into());
    }
    Ok(())
}
