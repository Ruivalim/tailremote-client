//! One streaming session with a host: WebRTC (str0m) on a dedicated thread.
//!
//! The thread owns the `Rtc` and its UDP socket. The app talks to it through
//! a command channel and gets [`SessionEvent`]s back. To wake the thread when
//! a command arrives while it waits on the socket, the handle sends a 1 byte
//! datagram from a second socket; the loop recognises and drops those.

use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use str0m::change::SdpAnswer;
use str0m::channel::{ChannelConfig, ChannelId, Reliability};
use str0m::format::{Codec as RtcCodec, CodecExtra};
use str0m::media::{Direction, MediaKind};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig};

use crate::api::{ApiError, Codec, HostClient, OfferRequest, StreamMode};
use crate::input::{Encoder, InputEvent, Lane, REQUEST_KEYFRAME};

/// H.264 profile-level-ids we offer, best first. The host sizes its capture
/// from the negotiated level, so offering only level 3.1 (str0m's default)
/// would cap the stream at 1280x720.
const H264_PROFILES: &[u32] = &[
    0x640034, // High, level 5.2
    0x42e034, // Constrained Baseline, level 5.2
];

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error("socket error: {0}")]
    Io(#[from] std::io::Error),
    #[error("WebRTC error: {0}")]
    Rtc(String),
}

#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub display_id: String,
    pub mode: StreamMode,
    pub codec: Codec,
    pub client_id: String,
    /// Our tailnet address. The host only accepts ICE candidates on the
    /// tailnet, so the socket binds here.
    pub local_ip: IpAddr,
    pub max_size: Option<(u32, u32)>,
    /// Ask for the host's audio (Opus, 48 kHz stereo).
    pub audio: bool,
}

#[derive(Debug, Clone)]
pub struct VideoFrame {
    pub codec: Codec,
    /// One access unit, Annex B (start code prefixed NAL units).
    pub data: Arc<[u8]>,
    pub keyframe: bool,
    /// False when packets were lost since the previous frame: the decoder
    /// may need a keyframe before it can show anything sane.
    pub contiguous: bool,
    /// RTP time in 90 kHz units.
    pub rtp_time: u64,
}

#[derive(Debug, Clone)]
pub struct AudioFrame {
    /// One Opus packet (the host sends 20 ms, 48 kHz stereo).
    pub data: Arc<[u8]>,
    /// False when packets were lost since the previous one.
    pub contiguous: bool,
    /// RTP time in 48 kHz units.
    pub rtp_time: u64,
}

#[derive(Debug, Clone)]
pub enum SessionEvent {
    /// ICE and DTLS are up.
    Connected,
    /// The reliable input channel is open; input sent before this is dropped.
    InputReady,
    Video(VideoFrame),
    Audio(AudioFrame),
    /// Binary message from the host (cursor state, clipboard, ...).
    HostBinary(Vec<u8>),
    /// Text control message from the host, e.g. `session-replaced`.
    HostText(String),
    Closed(String),
}

enum Command {
    Input(InputEvent),
    Raw(Vec<u8>),
    Close,
}

/// Callback run on the network thread after an event is queued.
pub type Notify = Box<dyn Fn() + Send>;

/// Changes a running session over HTTP. Blocking, and independent of the
/// [`Session`] it came from, so a worker thread can own it.
#[derive(Clone)]
pub struct SessionControl {
    host: HostClient,
    session_id: String,
}

impl SessionControl {
    pub fn set_mode(&self, mode: StreamMode) -> Result<(), ApiError> {
        self.host.set_stream_mode(&self.session_id, mode)
    }

    pub fn show_cursor(&self, show: bool) -> Result<(), ApiError> {
        self.host.set_show_cursor(&self.session_id, show)
    }

    pub fn switch_display(&self, display_id: &str, mode: StreamMode) -> Result<(), ApiError> {
        self.host.switch_display(&self.session_id, display_id, mode)
    }
}

pub struct Session {
    pub session_id: String,
    host: HostClient,
    cmds: Sender<Command>,
    waker: UdpSocket,
    events: Receiver<SessionEvent>,
    thread: Option<JoinHandle<()>>,
}

fn build_rtc(codec: Codec, audio: bool) -> Rtc {
    let mut cfg = RtcConfig::new().clear_codecs();
    let cc = cfg.codec_config();
    let mut pt = 96u8;
    for &pl in H264_PROFILES {
        cc.add_h264(pt.into(), Some((pt + 1).into()), true, pl);
        pt += 2;
    }
    if codec == Codec::H265 {
        // Main profile, main tier, level 5.1.
        cc.add_h265(pt.into(), Some((pt + 1).into()), 1, 0, 153);
    }
    if audio {
        cc.enable_opus(true, false);
    }
    cfg.build(Instant::now())
}

impl Session {
    /// Do the whole handshake: build the offer, POST it, apply the answer and
    /// start the network thread. Returns once the answer is applied; watch
    /// [`Session::events`] for `Connected`.
    pub fn connect(host: HostClient, cfg: SessionConfig) -> Result<Self, SessionError> {
        Self::connect_with_notify(host, cfg, None)
    }

    /// Like [`Session::connect`], and `notify` runs on the network thread
    /// after each event is queued. GUI apps use it to wake their event loop
    /// instead of polling [`Session::events`].
    pub fn connect_with_notify(
        host: HostClient,
        cfg: SessionConfig,
        notify: Option<Notify>,
    ) -> Result<Self, SessionError> {
        let socket = UdpSocket::bind(SocketAddr::new(cfg.local_ip, 0))?;
        let local = socket.local_addr()?;
        let waker = UdpSocket::bind(SocketAddr::new(cfg.local_ip, 0))?;
        waker.connect(local)?;

        let mut rtc = build_rtc(cfg.codec, cfg.audio);
        let cand = Candidate::host(local, "udp").map_err(|e| SessionError::Rtc(e.to_string()))?;
        rtc.add_local_candidate(cand);

        let mut change = rtc.sdp_api();
        // Same order as the web viewer: data channels first, then video.
        let input_ch = change.add_channel_with_config(ChannelConfig {
            label: "input".into(),
            ..Default::default()
        });
        let mouse_ch = change.add_channel_with_config(ChannelConfig {
            label: "mouse".into(),
            ordered: false,
            reliability: Reliability::MaxRetransmits { retransmits: 0 },
            ..Default::default()
        });
        change.add_media(MediaKind::Video, Direction::RecvOnly, None, None, None);
        if cfg.audio {
            change.add_media(MediaKind::Audio, Direction::RecvOnly, None, None, None);
        }
        let (offer, pending) = change
            .apply()
            .ok_or_else(|| SessionError::Rtc("empty offer".into()))?;

        let req = OfferRequest {
            sdp: offer.to_sdp_string(),
            display_id: cfg.display_id.clone(),
            fps: cfg.mode.fps,
            audio: cfg.audio,
            show_cursor: false,
            client_id: cfg.client_id.clone(),
            preferred_codec: cfg.codec,
            max_width: cfg.max_size.map(|s| s.0),
            max_height: cfg.max_size.map(|s| s.1),
            max_bitrate_mbps: cfg.mode.max_bitrate_mbps,
        };
        log::debug!("offer:\n{}", req.sdp);
        let answer = host.offer(&req)?;
        log::debug!("answer:\n{}", answer.sdp);
        let sdp = SdpAnswer::from_sdp_string(&answer.sdp)
            .map_err(|e| SessionError::Rtc(format!("bad answer SDP: {e}")))?;
        rtc.sdp_api()
            .accept_answer(pending, sdp)
            .map_err(|e| SessionError::Rtc(e.to_string()))?;

        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let waker_addr = waker.local_addr()?;
        let worker = Worker {
            rtc,
            socket,
            local,
            waker_addr,
            cmds: cmd_rx,
            events: ev_tx,
            input_ch,
            mouse_ch,
            input_open: false,
            mouse_open: false,
            encoder: Encoder::new(),
            notify,
        };
        let thread = thread::Builder::new()
            .name("tr-session".into())
            .spawn(move || worker.run())?;

        Ok(Self {
            session_id: answer.session_id,
            host,
            cmds: cmd_tx,
            waker,
            events: ev_rx,
            thread: Some(thread),
        })
    }

    pub fn events(&self) -> &Receiver<SessionEvent> {
        &self.events
    }

    pub fn control(&self) -> SessionControl {
        SessionControl {
            host: self.host.clone(),
            session_id: self.session_id.clone(),
        }
    }

    fn command(&self, c: Command) {
        if self.cmds.send(c).is_ok() {
            let _ = self.waker.send(&[0]);
        }
    }

    pub fn send_input(&self, ev: InputEvent) {
        self.command(Command::Input(ev));
    }

    pub fn request_keyframe(&self) {
        self.command(Command::Raw(REQUEST_KEYFRAME.to_vec()));
    }

    /// Stop the network thread and tell the host to drop the session.
    pub fn close(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        if let Some(t) = self.thread.take() {
            self.command(Command::Close);
            let _ = t.join();
            if let Err(e) = self.host.close_session(&self.session_id) {
                log::debug!("close_session: {e}");
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Worker {
    rtc: Rtc,
    socket: UdpSocket,
    local: SocketAddr,
    waker_addr: SocketAddr,
    cmds: Receiver<Command>,
    events: Sender<SessionEvent>,
    input_ch: ChannelId,
    mouse_ch: ChannelId,
    input_open: bool,
    mouse_open: bool,
    encoder: Encoder,
    notify: Option<Notify>,
}

/// Upper bound on how long the loop sleeps; keeps shutdown snappy even if a
/// wake datagram is lost.
const MAX_WAIT: Duration = Duration::from_millis(100);

impl Worker {
    fn emit(&self, e: SessionEvent) -> bool {
        let ok = self.events.send(e).is_ok();
        if ok && let Some(n) = &self.notify {
            n();
        }
        ok
    }

    /// Drain `poll_output` until it yields a timeout. `Err` ends the session.
    fn drain(&mut self) -> Result<Instant, String> {
        loop {
            let out = self.rtc.poll_output().map_err(|e| e.to_string())?;
            match out {
                Output::Timeout(t) => return Ok(t),
                Output::Transmit(t) => {
                    if let Err(e) = self.socket.send_to(&t.contents, t.destination) {
                        log::debug!("send_to {}: {e}", t.destination);
                    }
                }
                Output::Event(e) => self.on_event(e)?,
            }
        }
    }

    fn on_event(&mut self, e: Event) -> Result<(), String> {
        let alive = match e {
            Event::Connected => self.emit(SessionEvent::Connected),
            Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                return Err("connection lost".into());
            }
            Event::ChannelOpen(id, label) => {
                log::debug!("channel open: {label}");
                if id == self.input_ch {
                    self.input_open = true;
                    self.emit(SessionEvent::InputReady)
                } else {
                    if id == self.mouse_ch {
                        self.mouse_open = true;
                    }
                    true
                }
            }
            Event::ChannelClose(id) => {
                if id == self.input_ch {
                    return Err("host closed the input channel".into());
                }
                if id == self.mouse_ch {
                    self.mouse_open = false;
                }
                true
            }
            Event::ChannelData(d) => {
                if d.binary {
                    self.emit(SessionEvent::HostBinary(d.data))
                } else {
                    let text = String::from_utf8_lossy(&d.data).into_owned();
                    if text == "session-replaced" {
                        self.emit(SessionEvent::HostText(text));
                        return Err("another viewer took over this host".into());
                    }
                    self.emit(SessionEvent::HostText(text))
                }
            }
            Event::MediaData(m) if m.params.spec().codec == RtcCodec::Opus => {
                self.emit(SessionEvent::Audio(AudioFrame {
                    data: m.data,
                    contiguous: m.contiguous,
                    rtp_time: m.time.numer(),
                }))
            }
            Event::MediaData(m) => {
                let codec = match m.params.spec().codec {
                    RtcCodec::H264 => Codec::H264,
                    RtcCodec::H265 => Codec::H265,
                    other => {
                        log::warn!("ignoring media in unexpected codec {other:?}");
                        return Ok(());
                    }
                };
                let keyframe = match m.codec_extra {
                    CodecExtra::H264(x) => x.is_keyframe,
                    CodecExtra::H265(x) => x.is_keyframe,
                    _ => false,
                };
                self.emit(SessionEvent::Video(VideoFrame {
                    codec,
                    data: m.data,
                    keyframe,
                    contiguous: m.contiguous,
                    rtp_time: m.time.numer(),
                }))
            }
            _ => true,
        };
        if alive {
            Ok(())
        } else {
            Err("app dropped the session".into())
        }
    }

    /// Apply one command. Returns false to stop.
    fn on_command(&mut self, c: Command) -> bool {
        match c {
            Command::Close => return false,
            Command::Raw(bytes) => {
                if self.input_open
                    && let Some(mut ch) = self.rtc.channel(self.input_ch)
                {
                    let _ = ch.write(false, &bytes);
                }
            }
            Command::Input(ev) => {
                if !self.input_open {
                    return true;
                }
                let Some((lane, bytes)) = self.encoder.encode(&ev) else {
                    return true;
                };
                let id = match lane {
                    Lane::Lossy if self.mouse_open => self.mouse_ch,
                    _ => self.input_ch,
                };
                if let Some(mut ch) = self.rtc.channel(id)
                    && let Err(e) = ch.write(true, &bytes)
                {
                    log::debug!("channel write: {e}");
                }
            }
        }
        true
    }

    fn run(mut self) {
        let reason = self.run_inner();
        self.emit(SessionEvent::Closed(reason));
    }

    fn run_inner(&mut self) -> String {
        let mut buf = vec![0u8; 2000];
        loop {
            let deadline = match self.drain() {
                Ok(t) => t,
                Err(e) => return e,
            };

            // Commands first: each one is a mutation followed by a drain.
            loop {
                match self.cmds.try_recv() {
                    Ok(c) => {
                        if !self.on_command(c) {
                            return "closed".into();
                        }
                        if let Err(e) = self.drain() {
                            return e;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return "closed".into(),
                }
            }

            let now = Instant::now();
            let wait = deadline
                .saturating_duration_since(now)
                .clamp(Duration::from_millis(1), MAX_WAIT);
            if let Err(e) = self.socket.set_read_timeout(Some(wait)) {
                return e.to_string();
            }
            buf.resize(2000, 0);
            let input = match self.socket.recv_from(&mut buf) {
                Ok((_, src)) if src == self.waker_addr => continue,
                Ok((n, source)) => {
                    let Ok(contents) = buf[..n].try_into() else {
                        // Not STUN/DTLS/RTP: stray datagram, ignore.
                        continue;
                    };
                    Input::Receive(
                        Instant::now(),
                        Receive {
                            proto: Protocol::Udp,
                            source,
                            destination: self.local,
                            contents,
                        },
                    )
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    Input::Timeout(Instant::now())
                }
                Err(e) => return format!("socket: {e}"),
            };
            if let Err(e) = self.rtc.handle_input(input) {
                log::debug!("handle_input: {e}");
            }
        }
    }
}
