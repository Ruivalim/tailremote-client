//! macOS front end: AppKit window, `AVSampleBufferDisplayLayer` video,
//! keyboard and mouse through an app local `NSEvent` monitor, and system
//! wide keyboard capture through a `CGEventTap`.
//!
//! All state lives in one [`App`] on the main thread (a thread local).
//! AppKit callbacks, the event tap, and blocks dispatched from worker
//! threads reach it through [`with_app`].

mod audio;
mod bar;
mod gamepad;
pub mod keymap;
mod pointer;
mod tap;
mod ui;
mod video;

use std::cell::RefCell;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::process::ExitCode;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSApplicationActivationPolicy, NSButton,
    NSEvent, NSEventMask, NSEventType, NSImage, NSMenu, NSScreen, NSWindowStyleMask,
};
use objc2_foundation::{
    NSData, NSPoint, NSRunLoop, NSRunLoopCommonModes, NSSize, NSString, NSTimer,
};
use tr_core::api::{Display, StreamMode};
use tr_core::discovery::{self, DEFAULT_PORT, FoundHost};
use tr_core::input::{Button, InputEvent};
use tr_core::mouse::Ack;
use tr_core::session::{Notify, SessionControl};
use tr_core::{Session, SessionEvent};

use crate::closing::Closing;
use crate::config::{self, Config};
use crate::connect::{self, Connected};
use crate::geometry;
use crate::hosts::{self, Pick};
use crate::keys::{KeyAction, Keyboard};
use crate::meter::{self, Frames};
use crate::mouse::{Health, MouseSender};
use crate::pads::{self, PadSender};
use crate::reveal::Reveal;
use tap::{KeyKind, Tap};
use ui::Ui;
use video::{Push, Video};

/// Pixels per wheel "line" for mice without precise deltas.
const LINE_PIXELS: f64 = 40.0;
/// Do not ask the host for keyframes more often than this.
const KEYFRAME_INTERVAL: Duration = Duration::from_millis(500);
/// How often the numbers over the picture change.
const STATS_INTERVAL: Duration = Duration::from_millis(500);
/// How long a notice stays over the picture.
const NOTICE_TIME: Duration = Duration::from_secs(5);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Run `f` on the app state. `None` when it is already borrowed (AppKit
/// called back into us while we were mid update) or not built yet.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| match a.try_borrow_mut() {
        Ok(mut g) => g.as_mut().map(f),
        Err(_) => {
            log::debug!("app state busy, re-entrant callback skipped");
            None
        }
    })
}

/// Run `f` on the app state on a later turn of the main run loop.
fn defer(f: fn(&mut App)) {
    DispatchQueue::main().exec_async(move || {
        with_app(f);
    });
}

struct Stream {
    session: Session,
    keyboard: Keyboard,
    url: String,
    name: String,
    display_size: (u32, u32),
    display_id: String,
    /// The host's displays when we connected, for the Display menu.
    displays: Vec<Display>,
    input_ready: bool,
    last_keyframe_request: Option<Instant>,
    window_sized: bool,
    /// Mouse buttons the host has seen go down; their up is always sent,
    /// even when the pointer left the picture.
    buttons_down: Vec<Button>,
    /// Controllers to `tr-pad` on the host, when enabled and the host's IP
    /// is known.
    pad: Option<PadLink>,
    /// The game mouse, also through `tr-pad`; its answers give the ping.
    mouse: Option<MouseLink>,
    frames: Frames,
    /// The host's audio, when enabled and an output device opened.
    audio: Option<audio::Player>,
    /// Whether the session carries audio at all; without it, unmuting
    /// needs a new session.
    has_audio: bool,
    /// Changes to the running session, applied in order by a worker.
    changes: Sender<Change>,
}

/// Something to change on the host while streaming.
enum Change {
    Mode(StreamMode),
    Display(String, StreamMode),
    /// Whether the host draws its cursor into the picture.
    Cursor(bool),
}

struct PadLink {
    sender: PadSender,
    socket: UdpSocket,
    addr: SocketAddr,
}

impl PadLink {
    fn send(&self, packets: Vec<tr_core::pad::Packet>) {
        for p in packets {
            if let Err(e) = self.socket.send_to(&p.encode(), self.addr) {
                log::debug!("gamepad send to {}: {e}", self.addr);
            }
        }
    }
}

struct MouseLink {
    sender: MouseSender,
    socket: UdpSocket,
    addr: SocketAddr,
    /// Answers with the time they came in, from a thread that waits for
    /// them: polling would add its own interval to the ping.
    acks: Receiver<(Ack, Instant)>,
    /// Dropped with the link, which ends that thread.
    _alive: Arc<()>,
}

impl MouseLink {
    fn open(addr: SocketAddr) -> std::io::Result<Self> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        // Only that host's answers.
        socket.connect(addr)?;
        let rx_socket = socket.try_clone()?;
        rx_socket.set_read_timeout(Some(Duration::from_secs(1)))?;
        let (tx, acks) = mpsc::channel();
        let alive = Arc::new(());
        let watch = Arc::downgrade(&alive);
        std::thread::Builder::new()
            .name("tr-ping".into())
            .spawn(move || receive_acks(&rx_socket, &tx, &watch))?;
        Ok(Self {
            sender: MouseSender::new(PadSender::random_session()),
            socket,
            addr,
            acks,
            _alive: alive,
        })
    }

    fn send(&self, p: tr_core::mouse::Packet) {
        if let Err(e) = self.socket.send(&p.encode()) {
            log::debug!("mouse send to {}: {e}", self.addr);
        }
    }
}

enum State {
    Picker,
    Connecting { generation: u64 },
    Streaming(Box<Stream>),
}

struct App {
    mtm: MainThreadMarker,
    ui: Ui,
    video: Video,
    config: Config,
    config_path: Option<PathBuf>,
    hosts: Vec<FoundHost>,
    /// Entries on the connection screen, by button tag.
    picks: Vec<Pick>,
    state: State,
    generation: u64,
    scanning: bool,
    tap: Option<Tap>,
    /// The user said "Not now" to the Accessibility explanation.
    trust_declined: bool,
    /// Polls the controllers while streaming.
    pad_timer: Option<Retained<NSTimer>>,
    /// When the toolbar shows while streaming.
    reveal: Reveal,
    /// A toolbar menu is open: keys belong to it, not to the host.
    menu_open: bool,
    /// The mouse is captured and goes to the host as movement.
    game: Option<pointer::Capture>,
    /// Text over the picture until a moment.
    notice: Option<(String, Instant)>,
    stats_shown: Option<Instant>,
    /// Menu bar "Display" menu, filled while streaming.
    display_menu: Retained<NSMenu>,
    wake_pending: Arc<AtomicBool>,
    /// Sessions being closed on the host.
    closing: Closing,
    /// Keeps the local event monitor alive.
    _monitor: Option<Retained<AnyObject>>,
}

pub fn run(host: Option<String>) -> ExitCode {
    let Some(mtm) = MainThreadMarker::new() else {
        eprintln!("tailremote must start on the main thread");
        return ExitCode::FAILURE;
    };
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    set_dock_icon(&app);

    let config_path = config::default_path();
    let mut config = config_path.as_deref().map(Config::load).unwrap_or_default();
    if config.ensure_client_id()
        && let Some(p) = &config_path
        && let Err(e) = config.save(p)
    {
        log::warn!("could not save {}: {e}", p.display());
    }

    let ui = Ui::build(mtm);
    let display_menu = ui::install_menu(mtm, &app, &ui.controller);
    app.setDelegate(Some(ProtocolObject::from_ref(&*ui.controller)));
    let video = Video::new();
    ui.video_view.setLayer(Some(video.layer()));
    ui.video_view.setWantsLayer(true);
    ui.set_capture(config.capture_system_keys);
    ui.set_hint(&format!(
        "Release the keyboard and disconnect with {}",
        config.hotkey()
    ));
    if let Some(last) = &config.last_host {
        ui.set_url(last);
    }

    let monitor = install_monitor();
    let mut state = App {
        mtm,
        ui,
        video,
        config,
        config_path,
        hosts: Vec::new(),
        picks: Vec::new(),
        state: State::Picker,
        generation: 0,
        scanning: false,
        tap: None,
        trust_declined: false,
        pad_timer: None,
        reveal: Reveal::new(false, Instant::now()),
        menu_open: false,
        game: None,
        notice: None,
        stats_shown: None,
        display_menu,
        wake_pending: Arc::new(AtomicBool::new(false)),
        closing: Closing::default(),
        _monitor: monitor,
    };
    state.refresh_host_list();
    state.fill_display_menu();
    state.ui.window.makeKeyAndOrderFront(None);
    match host {
        Some(h) => state.connect_to(h, None),
        None => state.start_scan(),
    }
    APP.with(|a| *a.borrow_mut() = Some(state));

    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    app.run();
    ExitCode::SUCCESS
}

fn app_icon() -> Option<Retained<NSImage>> {
    static ICON: &[u8] = include_bytes!("../../../../../assets/icon-256.png");
    NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(ICON))
}

/// The bundle sets the icon through Info.plist; this covers running the bare
/// binary (`cargo run`, a terminal), which would otherwise get a generic one.
fn set_dock_icon(app: &NSApplication) {
    if let Some(img) = app_icon() {
        unsafe { app.setApplicationIconImage(Some(&img)) };
    }
}

// ---------------------------------------------------------------------------
// Entry points from AppKit (called by ui::Controller)
// ---------------------------------------------------------------------------

fn on_pick_host(index: isize) {
    with_app(|a| {
        if let Some(p) = usize::try_from(index)
            .ok()
            .and_then(|i| a.picks.get(i))
            .cloned()
        {
            a.connect_to(p.url, p.display);
        }
    });
}

fn on_connect_typed() {
    with_app(|a| {
        let typed = a.ui.typed_url();
        if !typed.trim().is_empty() {
            a.connect_to(typed.trim().to_string(), None);
        }
    });
}

fn on_switch_display(index: isize) {
    with_app(|a| a.switch_display(index));
}

fn on_toggle_pin() {
    with_app(|a| {
        let pinned = !a.config.toolbar_pinned;
        a.config.toolbar_pinned = pinned;
        a.save_config();
        a.reveal.set_pinned(pinned, Instant::now());
        a.update_bar();
    });
    bar_tick();
}

fn on_reveal_bar() {
    with_app(|a| {
        a.reveal.show(Instant::now());
        a.update_bar();
    });
    bar_tick();
}

fn on_show_display_menu() {
    pop_up(|a| {
        let menu = NSMenu::new(a.mtm);
        a.fill_menu_with_displays(&menu);
        (menu, a.ui.bar.display_button())
    });
}

fn on_show_quality_menu() {
    pop_up(|a| {
        (
            ui::quality_menu(a.mtm, &a.ui.controller, a.config.data_saver),
            a.ui.bar.quality_button(),
        )
    });
}

/// Open a menu under a toolbar button. It runs its own event loop until
/// closed, so the app state must not be borrowed meanwhile: the stream goes
/// on behind it.
fn pop_up(build: impl FnOnce(&mut App) -> (Retained<NSMenu>, Retained<NSButton>)) {
    let Some((menu, button)) = with_app(|a| {
        a.release_input();
        a.menu_open = true;
        build(a)
    }) else {
        return;
    };
    // Buttons are flipped: this is just below the bar.
    let at = NSPoint::new(0.0, button.bounds().size.height + 10.0);
    menu.popUpMenuPositioningItem_atLocation_inView(None, at, Some(&button));
    with_app(|a| a.menu_open = false);
}

fn on_set_data_saver(on: bool) {
    with_app(|a| a.set_data_saver(on));
}

fn on_toggle_sound() {
    with_app(App::toggle_sound);
}

fn on_toggle_game() {
    with_app(App::toggle_game);
}

fn on_toggle_stats() {
    with_app(|a| {
        a.config.show_stats = !a.config.show_stats;
        a.save_config();
        a.stats_shown = None;
        a.update_bar();
    });
}

/// Hide the toolbar when its time is up, else come back when it may be.
fn bar_tick() {
    let next = with_app(App::bar_tick).unwrap_or(Some(Duration::from_millis(100)));
    let Some(wait) = next else {
        return;
    };
    let when = DispatchTime::NOW.time(wait.as_nanos() as i64);
    if DispatchQueue::main().after(when, bar_tick).is_err() {
        log::warn!("could not schedule hiding the toolbar");
    }
}

fn on_rescan() {
    with_app(App::start_scan);
}

fn on_toggle_capture(on: bool) {
    with_app(|a| {
        a.config.capture_system_keys = on;
        a.save_config();
        if on {
            // Ticking the box again is asking again.
            a.trust_declined = false;
        } else {
            a.tap = None;
        }
    });
    if on {
        ask_trust_then_capture();
    }
}

/// How long quitting may wait for the host to hear that we left.
const QUIT_WAIT: Duration = Duration::from_secs(3);

/// The app is about to exit, whichever way it was asked to (window closed,
/// Cmd+Q, the Dock, logging out): end the session on the host too, or it
/// stays there taking the only viewer slot.
fn on_will_terminate() {
    with_app(|a| {
        if matches!(a.state, State::Streaming(_)) {
            // Gone from the screen at once, even if the host is slow.
            a.ui.window.orderOut(None);
            a.end_stream(None);
        }
        if !a.closing.wait(QUIT_WAIT) {
            log::warn!("quitting before the host confirmed the end of the session");
        }
    });
}

fn on_quit() {
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm).terminate(None);
    }
}

fn on_focus_lost() {
    if with_app(App::release_input).is_none() {
        defer(App::release_input);
    }
}

/// How long to keep checking for the permission after sending the user to
/// System Settings.
const TRUST_WATCH: Duration = Duration::from_secs(120);

/// Turn capture on now if allowed; otherwise explain, let macOS show its own
/// prompt, and keep checking so capture starts as soon as the switch is
/// flipped, without reconnecting. Runs a modal alert, so never call it with
/// the app state borrowed. "Not now" holds until the app quits or the
/// checkbox is ticked again.
fn ask_trust_then_capture() {
    if tap::trusted() {
        with_app(App::ensure_tap);
        return;
    }
    if with_app(|a| a.trust_declined).unwrap_or(true) {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(
        "Allow TailRemote to capture the keyboard",
    ));
    alert.setInformativeText(&NSString::from_str(
        "To send Cmd+Tab, Cmd+Space, Mission Control and other system shortcuts to the \
         remote machine, macOS needs to let TailRemote see keyboard events before the \
         system does (Privacy & Security > Accessibility).\n\nCapture is only active while \
         the TailRemote window is focused and connected. Without it, regular typing still \
         works and system shortcuts stay on this Mac.\n\nIf TailRemote is already switched \
         on there, that permission belongs to an older build: remove it with the minus \
         button and allow it again. Run from a terminal, macOS lists the terminal app \
         instead.",
    ));
    alert.addButtonWithTitle(&NSString::from_str("Continue"));
    alert.addButtonWithTitle(&NSString::from_str("Not now"));
    if alert.runModal() != NSAlertFirstButtonReturn {
        with_app(|a| a.trust_declined = true);
        return;
    }
    tap::request_trust();
    watch_trust(Instant::now() + TRUST_WATCH);
}

/// Check once a second until the permission shows up or `until` passes.
fn watch_trust(until: Instant) {
    if tap::trusted() {
        log::info!("Accessibility permission granted");
        with_app(App::ensure_tap);
        return;
    }
    if Instant::now() >= until {
        log::info!("stopped waiting for the Accessibility permission");
        return;
    }
    let when = DispatchTime::NOW.time(1_000_000_000);
    if DispatchQueue::main()
        .after(when, move || watch_trust(until))
        .is_err()
    {
        log::warn!("could not schedule the permission check");
    }
}

// ---------------------------------------------------------------------------
// Keyboard and mouse
// ---------------------------------------------------------------------------

/// Event tap handler: swallow keys while streaming in the focused window.
fn on_tap_key(vk: u16, kind: KeyKind, flags: u64, repeat: bool) -> bool {
    with_app(|a| a.capturing() && a.on_key(vk, kind, flags, repeat)).unwrap_or(false)
}

/// App local monitor: keyboard when the tap is off, and the mouse.
fn install_monitor() -> Option<Retained<AnyObject>> {
    let mask = NSEventMask::KeyDown
        | NSEventMask::KeyUp
        | NSEventMask::FlagsChanged
        | NSEventMask::MouseMoved
        | NSEventMask::LeftMouseDown
        | NSEventMask::LeftMouseUp
        | NSEventMask::LeftMouseDragged
        | NSEventMask::RightMouseDown
        | NSEventMask::RightMouseUp
        | NSEventMask::RightMouseDragged
        | NSEventMask::OtherMouseDown
        | NSEventMask::OtherMouseUp
        | NSEventMask::OtherMouseDragged
        | NSEventMask::ScrollWheel;
    let block = RcBlock::new(|ev: NonNull<NSEvent>| -> *mut NSEvent {
        let e = unsafe { ev.as_ref() };
        let swallow = with_app(|a| a.on_ns_event(e)).unwrap_or(false);
        if swallow {
            std::ptr::null_mut()
        } else {
            ev.as_ptr()
        }
    });
    unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) }
}

fn mouse_button(n: isize) -> Option<Button> {
    match n {
        0 => Some(Button::Left),
        1 => Some(Button::Right),
        2 => Some(Button::Middle),
        3 => Some(Button::Back),
        4 => Some(Button::Forward),
        _ => None,
    }
}

/// How far the viewport moves, y downwards. AppKit's deltas say where the
/// content moves instead.
fn wheel_pixels(e: &NSEvent) -> (f64, f64) {
    let k = if e.hasPreciseScrollingDeltas() {
        1.0
    } else {
        LINE_PIXELS
    };
    (-e.scrollingDeltaX() * k, -e.scrollingDeltaY() * k)
}

impl App {
    fn save_config(&self) {
        if let Some(p) = &self.config_path
            && let Err(e) = self.config.save(p)
        {
            log::warn!("could not save {}: {e}", p.display());
        }
    }

    fn stream(&mut self) -> Option<&mut Stream> {
        match &mut self.state {
            State::Streaming(s) => Some(s),
            _ => None,
        }
    }

    /// Keys go to the host only while connected and our window has focus.
    fn capturing(&self) -> bool {
        matches!(self.state, State::Streaming(_))
            && !self.menu_open
            && self.ui.window.isKeyWindow()
            && NSApplication::sharedApplication(self.mtm).isActive()
    }

    /// One key event from the tap or the monitor. Returns true when it was
    /// consumed (sent to the host, or a key we deliberately drop).
    fn on_key(&mut self, vk: u16, kind: KeyKind, flags: u64, repeat: bool) -> bool {
        let Some(s) = self.stream() else {
            return false;
        };
        let Some(code) = keymap::dom_code(vk) else {
            log::debug!("unmapped key code 0x{vk:02x}");
            return true;
        };
        let edges: Vec<bool> = match kind {
            KeyKind::Down => vec![true],
            KeyKind::Up => vec![false],
            KeyKind::Flags => match keymap::modifier_down(vk, flags) {
                // Caps lock toggles: press and release on every change.
                Some(_) if code == "CapsLock" => vec![true, false],
                Some(d) => vec![d],
                None => vec![],
            },
        };
        let mut escape = false;
        let mut toggle_game = false;
        for down in edges {
            match s.keyboard.handle(code, down, repeat) {
                KeyAction::Send(evs) => evs.into_iter().for_each(|e| s.session.send_input(e)),
                KeyAction::Escape(evs) => {
                    evs.into_iter().for_each(|e| s.session.send_input(e));
                    escape = true;
                }
                KeyAction::ToggleGame(evs) => {
                    evs.into_iter().for_each(|e| s.session.send_input(e));
                    toggle_game = true;
                }
            }
        }
        if toggle_game {
            self.toggle_game();
        }
        if escape {
            self.end_stream(Some("Disconnected. Keyboard released."));
        }
        true
    }

    /// Key-ups for everything held and mouse-ups for pressed buttons, e.g.
    /// when the window loses focus.
    fn release_input(&mut self) {
        self.stop_game();
        if let Some(s) = self.stream() {
            for e in s.keyboard.release_all() {
                s.session.send_input(e);
            }
            for b in std::mem::take(&mut s.buttons_down) {
                s.session.send_input(InputEvent::MouseButton {
                    button: b,
                    down: false,
                    x: 0.5,
                    y: 0.5,
                    mods: 0,
                });
            }
        }
    }

    /// Returns true to swallow the event.
    fn on_ns_event(&mut self, e: &NSEvent) -> bool {
        if !matches!(self.state, State::Streaming(_)) {
            return false;
        }
        let ty = e.r#type();
        match ty {
            NSEventType::KeyDown | NSEventType::KeyUp | NSEventType::FlagsChanged => {
                let kind = match ty {
                    NSEventType::KeyDown => KeyKind::Down,
                    NSEventType::KeyUp => KeyKind::Up,
                    _ => KeyKind::Flags,
                };
                let repeat = kind == KeyKind::Down && e.isARepeat();
                let flags = e.modifierFlags().0 as u64;
                self.on_key(e.keyCode(), kind, flags, repeat)
            }
            _ => self.on_mouse(e, ty),
        }
    }

    /// The mouse while in game mode: everything goes to the host.
    fn on_game_mouse(&mut self, e: &NSEvent, ty: NSEventType) -> bool {
        let Some(link) = self.stream().and_then(|s| s.mouse.as_mut()) else {
            return false;
        };
        let m = &mut link.sender;
        let packet = match ty {
            NSEventType::MouseMoved
            | NSEventType::LeftMouseDragged
            | NSEventType::RightMouseDragged
            | NSEventType::OtherMouseDragged => m.motion(e.deltaX(), e.deltaY()),
            NSEventType::LeftMouseDown
            | NSEventType::RightMouseDown
            | NSEventType::OtherMouseDown => {
                mouse_button(e.buttonNumber()).and_then(|b| m.button(b, true))
            }
            NSEventType::LeftMouseUp | NSEventType::RightMouseUp | NSEventType::OtherMouseUp => {
                mouse_button(e.buttonNumber()).and_then(|b| m.button(b, false))
            }
            NSEventType::ScrollWheel => {
                let (dx, dy) = wheel_pixels(e);
                m.wheel(dx, dy)
            }
            _ => return false,
        };
        if let Some(p) = packet {
            link.send(p);
        }
        true
    }

    fn on_mouse(&mut self, e: &NSEvent, ty: NSEventType) -> bool {
        if self.game.is_some() {
            return self.on_game_mouse(e, ty);
        }
        let same_window = e
            .window(self.mtm)
            .is_some_and(|w| Retained::as_ptr(&w) == Retained::as_ptr(&self.ui.window));
        if !same_window {
            return false;
        }
        // The toolbar gets its own clicks; a drag that started on the
        // picture stays with the host.
        let over_bar = self.ui.bar.hit(e.locationInWindow());
        self.ui.bar.hover(over_bar.then(|| e.locationInWindow()));
        if over_bar && self.stream().is_some_and(|s| s.buttons_down.is_empty()) {
            return ty == NSEventType::ScrollWheel;
        }
        let view = &self.ui.video_view;
        let p = view.convertPoint_fromView(e.locationInWindow(), None);
        let b = view.bounds();
        // AppKit views count y from the bottom; the host from the top.
        let (px, py) = (p.x, b.size.height - p.y);
        let dims = self
            .video
            .dims()
            .or_else(|| self.stream().map(|s| s.display_size))
            .unwrap_or((0, 0));
        let Some(rect) = geometry::fit(b.size.width, b.size.height, dims.0 as f64, dims.1 as f64)
        else {
            return false;
        };
        let inside = px >= 0.0 && py >= 0.0 && px <= b.size.width && py <= b.size.height;
        let (x, y) = geometry::normalize(rect, px, py);
        let Some(s) = self.stream() else {
            return false;
        };
        let mods = s.keyboard.mods();
        match ty {
            NSEventType::MouseMoved
            | NSEventType::LeftMouseDragged
            | NSEventType::RightMouseDragged
            | NSEventType::OtherMouseDragged => {
                if !inside && s.buttons_down.is_empty() {
                    return false;
                }
                s.session.send_input(InputEvent::MouseMove { x, y, mods });
                true
            }
            NSEventType::LeftMouseDown
            | NSEventType::RightMouseDown
            | NSEventType::OtherMouseDown => {
                // Clicks on the title bar or the resize edge stay local.
                if !inside {
                    return false;
                }
                let Some(btn) = mouse_button(e.buttonNumber()) else {
                    return true;
                };
                if !s.buttons_down.contains(&btn) {
                    s.buttons_down.push(btn);
                }
                s.session.send_input(InputEvent::MouseButton {
                    button: btn,
                    down: true,
                    x,
                    y,
                    mods,
                });
                true
            }
            NSEventType::LeftMouseUp | NSEventType::RightMouseUp | NSEventType::OtherMouseUp => {
                let Some(btn) = mouse_button(e.buttonNumber()) else {
                    return inside;
                };
                let Some(i) = s.buttons_down.iter().position(|b| *b == btn) else {
                    return inside;
                };
                s.buttons_down.remove(i);
                s.session.send_input(InputEvent::MouseButton {
                    button: btn,
                    down: false,
                    x,
                    y,
                    mods,
                });
                true
            }
            NSEventType::ScrollWheel => {
                if !inside {
                    return false;
                }
                let (dx, dy) = wheel_pixels(e);
                let (dx, dy) = (dx as f32, dy as f32);
                if dx != 0.0 || dy != 0.0 {
                    s.session.send_input(InputEvent::Wheel { dx, dy, mods });
                }
                true
            }
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Host list and connecting
// ---------------------------------------------------------------------------

impl App {
    fn refresh_host_list(&mut self) {
        let last = self
            .config
            .last_host
            .as_deref()
            .map(|url| (url, self.config.displays.get(url).map(String::as_str)));
        self.picks = hosts::build(&self.hosts, last);
        self.ui.set_hosts(self.mtm, &self.picks);
    }

    fn start_scan(&mut self) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        if matches!(self.state, State::Picker) {
            self.ui.set_status("Looking for hosts on the tailnet…");
        }
        std::thread::spawn(|| {
            let result = discovery::read_tailnet()
                .map(|t| discovery::scan(&t, DEFAULT_PORT, Duration::from_secs(3)))
                .map_err(|e| e.to_string());
            DispatchQueue::main().exec_async(move || {
                with_app(|a| a.on_scan(result));
            });
        });
    }

    fn on_scan(&mut self, result: Result<Vec<FoundHost>, String>) {
        self.scanning = false;
        match &result {
            Ok(h) => log::info!(
                "scan: {} host(s): {}",
                h.len(),
                h.iter()
                    .map(|h| h.status.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Err(e) => log::warn!("scan failed: {e}"),
        }
        let msg = match result {
            Ok(hosts) => {
                let n = hosts.len();
                self.hosts = hosts;
                self.refresh_host_list();
                match n {
                    0 => "No TailRemote hosts found on the tailnet.".to_string(),
                    1 => "1 host found.".to_string(),
                    n => format!("{n} hosts found."),
                }
            }
            Err(e) => format!("Could not read the tailnet: {e}"),
        };
        if matches!(self.state, State::Picker) {
            self.ui.set_status(&msg);
        }
    }

    /// `display`: a display id, or `None` for the one last used on that
    /// host (the primary when there is none).
    fn connect_to(&mut self, host: String, display: Option<String>) {
        if !matches!(self.state, State::Picker) {
            return;
        }
        let display = display.or_else(|| self.config.displays.get(&host).cloned());
        self.generation += 1;
        let generation = self.generation;
        self.state = State::Connecting { generation };
        self.ui.set_status(&format!(
            "Connecting to {}… (this replaces any other viewer on that host)",
            hosts::short_name(&host)
        ));
        let options = connect::Options {
            audio: self.config.audio,
            data_saver: self.config.data_saver,
            viewer_hz: self.viewer_hz(),
            client_id: self.config.client_id.clone(),
        };
        let notify = make_notify(self.wake_pending.clone());
        std::thread::spawn(move || {
            let result = connect::connect(&host, display.as_deref(), options, notify);
            DispatchQueue::main().exec_async(move || {
                // If the app state is gone or busy the session is dropped,
                // which closes it on the host.
                with_app(|a| a.on_connected(generation, result));
            });
        });
    }

    fn on_connected(&mut self, generation: u64, result: Result<Connected, String>) {
        if !matches!(self.state, State::Connecting { generation: g } if g == generation) {
            if let Ok(c) = result {
                self.close_session(c.session, false);
            }
            return;
        }
        let c = match result {
            Ok(c) => c,
            Err(e) => {
                self.state = State::Picker;
                self.ui.set_status(&format!("Could not connect: {e}"));
                return;
            }
        };
        log::info!(
            "connected to {} ({}), session {}",
            c.status.name,
            c.url,
            c.session.session_id
        );
        self.config.last_host = Some(c.url.clone());
        self.config
            .displays
            .insert(c.url.clone(), c.display.id.clone());
        self.save_config();
        let display_size = (c.display.pixel_width, c.display.pixel_height);
        let keyboard = Keyboard::new(self.config.hotkey(), self.config.game_hotkey());
        let changes = apply_changes(c.session.control(), generation);
        self.video.reset();
        self.ui.show_video(true);
        self.state = State::Streaming(Box::new(Stream {
            session: c.session,
            keyboard,
            url: c.url,
            name: c.status.name,
            display_size,
            display_id: c.display.id.clone(),
            displays: c.status.displays,
            input_ready: false,
            last_keyframe_request: None,
            window_sized: false,
            buttons_down: Vec::new(),
            pad: self.pad_link(c.host_ip),
            mouse: self.mouse_link(c.host_ip),
            frames: Frames::default(),
            audio: self
                .config
                .audio
                .then(audio::Player::new)
                .and_then(|r| r.map_err(|e| log::warn!("audio off: {e}")).ok()),
            has_audio: self.config.audio,
            changes,
        }));
        self.show_title();
        self.start_pads();
        self.fit_window(display_size);
        self.fill_display_menu();
        self.start_bar();
        if self.config.capture_system_keys {
            if tap::trusted() {
                self.ensure_tap();
            } else {
                // Ask after this borrow ends: the alert is modal.
                DispatchQueue::main().exec_async(ask_trust_then_capture);
            }
        }
        self.drain_session();
    }

    /// Window title: host, screen if it has several, and the way out.
    fn show_title(&self) {
        let State::Streaming(s) = &self.state else {
            return;
        };
        let screen = s
            .displays
            .iter()
            .find(|d| d.id == s.display_id && s.displays.len() > 1)
            .map(|d| format!(" ({})", hosts::display_label(d)))
            .unwrap_or_default();
        self.ui.window.setTitle(&NSString::from_str(&format!(
            "{}{screen}: {} releases the keyboard",
            s.name,
            self.config.hotkey()
        )));
    }

    /// Refresh rate of the screen the window is on.
    fn viewer_hz(&self) -> u32 {
        self.ui
            .window
            .screen()
            .or_else(|| NSScreen::mainScreen(self.mtm))
            .and_then(|s| u32::try_from(s.maximumFramesPerSecond()).ok())
            .unwrap_or(60)
    }

    fn start_bar(&mut self) {
        let State::Streaming(s) = &self.state else {
            return;
        };
        let labels: Vec<String> = s.displays.iter().map(hosts::display_label).collect();
        self.ui
            .bar
            .set_displays(self.mtm, &self.ui.controller, &labels);
        self.reveal = Reveal::new(self.config.toolbar_pinned, Instant::now());
        self.update_bar();
        // After this borrow ends.
        DispatchQueue::main().exec_async(bar_tick);
    }

    /// Make the toolbar match the state.
    fn update_bar(&self) {
        let State::Streaming(s) = &self.state else {
            return;
        };
        self.ui.bar.update(&bar::Model {
            pinned: self.reveal.pinned(),
            display: s.displays.iter().position(|d| d.id == s.display_id),
            data_saver: self.config.data_saver,
            sound: s.audio.is_some(),
            game: self.game.is_some(),
            game_shortcut: self.config.game_hotkey().to_string(),
            stats: self.config.show_stats,
        });
        self.ui.bar.show(self.reveal.visible());
    }

    fn bar_tick(&mut self) -> Option<Duration> {
        self.stream()?;
        let over = self
            .ui
            .bar
            .hit(self.ui.window.mouseLocationOutsideOfEventStream());
        let next = self.reveal.tick(Instant::now(), over || self.menu_open);
        if !over {
            self.ui.bar.hover(None);
        }
        if !self.reveal.visible() {
            self.ui.bar.show(false);
        }
        next
    }

    fn set_data_saver(&mut self, on: bool) {
        if self.config.data_saver == on {
            return;
        }
        self.config.data_saver = on;
        self.save_config();
        if let Some(mode) = self.mode() {
            self.change(Change::Mode(mode));
        }
        self.update_bar();
    }

    /// The stream mode for the current settings and display.
    fn mode(&self) -> Option<StreamMode> {
        let State::Streaming(s) = &self.state else {
            return None;
        };
        let d = s.displays.iter().find(|d| d.id == s.display_id)?;
        Some(StreamMode::choose(
            self.config.data_saver,
            d,
            self.viewer_hz(),
        ))
    }

    fn change(&mut self, c: Change) {
        if let Some(s) = self.stream()
            && s.changes.send(c).is_err()
        {
            log::warn!("the session's worker is gone");
        }
    }

    fn on_changed(&mut self, generation: u64, what: &str, result: Result<(), String>) {
        // A leftover from a session that already ended.
        if generation != self.generation {
            return;
        }
        let Some(s) = self.stream() else {
            return;
        };
        match result {
            Ok(()) => {
                log::info!("{what} changed on the running session");
                s.session.request_keyframe();
            }
            // Without it the game still works, only its menus lack a cursor.
            Err(e) if what == CURSOR => log::warn!("could not change the {what}: {e}"),
            Err(e) => {
                log::warn!("could not change the {what}: {e}; reconnecting");
                self.reconnect();
            }
        }
    }

    /// Mute stops playing here; the host keeps sending, so unmuting is
    /// immediate.
    fn toggle_sound(&mut self) {
        let Some(s) = self.stream() else {
            return;
        };
        let on = s.audio.is_none();
        let has_audio = s.has_audio;
        if !on {
            s.audio = None;
        } else if has_audio {
            s.audio = audio::Player::new()
                .map_err(|e| log::warn!("audio off: {e}"))
                .ok();
        }
        self.config.audio = on;
        self.save_config();
        if on && !has_audio {
            // Connected muted, so the session has no audio track.
            self.reconnect();
            return;
        }
        self.update_bar();
    }

    /// Start over on the same host and display with the current settings.
    fn reconnect(&mut self) {
        let Some(s) = self.stream() else {
            return;
        };
        let (url, id) = (s.url.clone(), s.display_id.clone());
        self.end_stream(None);
        self.connect_to(url, Some(id));
    }

    fn pad_link(&self, host_ip: Option<IpAddr>) -> Option<PadLink> {
        if !self.config.gamepad {
            return None;
        }
        let Some(ip) = host_ip else {
            log::info!("gamepad off: the host's tailnet address is unknown");
            return None;
        };
        let socket =
            match UdpSocket::bind("0.0.0.0:0").and_then(|s| s.set_nonblocking(true).map(|()| s)) {
                Ok(s) => s,
                Err(e) => {
                    log::warn!("gamepad off: {e}");
                    return None;
                }
            };
        let addr = SocketAddr::new(ip, self.config.gamepad_port);
        log::info!("gamepads go to tr-pad at udp {addr}");
        Some(PadLink {
            sender: PadSender::new(PadSender::random_session()),
            socket,
            addr,
        })
    }

    fn mouse_link(&self, host_ip: Option<IpAddr>) -> Option<MouseLink> {
        let addr = SocketAddr::new(host_ip?, self.config.gamepad_port);
        MouseLink::open(addr)
            .map_err(|e| log::warn!("game mouse off: {e}"))
            .ok()
    }

    fn toggle_game(&mut self) {
        if self.game.is_some() {
            self.stop_game();
        } else {
            self.start_game();
        }
    }

    fn start_game(&mut self) {
        self.release_input();
        let shortcut = self.config.game_hotkey();
        let window = self.ui.window.frame();
        let mtm = self.mtm;
        let Some(link) = self.stream().and_then(|s| s.mouse.as_mut()) else {
            self.notify("Game mouse is not available: the host's address is unknown");
            return;
        };
        let p = link.sender.start(Instant::now());
        link.send(p);
        self.game = Some(pointer::Capture::start(mtm, window));
        self.change(Change::Cursor(true));
        self.notify(&format!("Game mouse on. {shortcut} gives the mouse back"));
        self.update_bar();
        log::info!("game mouse on");
    }

    fn stop_game(&mut self) {
        // Dropping it gives the pointer back.
        if self.game.take().is_none() {
            return;
        }
        if let Some(link) = self.stream().and_then(|s| s.mouse.as_mut()) {
            for p in link.sender.stop() {
                link.send(p);
            }
        }
        self.change(Change::Cursor(false));
        self.notice = None;
        self.update_bar();
        log::info!("game mouse off");
    }

    fn notify(&mut self, text: &str) {
        self.notice = Some((text.to_string(), Instant::now() + NOTICE_TIME));
        self.stats_shown = None;
    }

    /// Keepalive and ping of the game mouse, and whether it works at all.
    fn mouse_tick(&mut self, now: Instant) {
        let measure = self.config.show_stats;
        let Some(link) = self.stream().and_then(|s| s.mouse.as_mut()) else {
            return;
        };
        while let Ok((ack, at)) = link.acks.try_recv() {
            link.sender.on_ack(ack, at);
        }
        if let Some(p) = link.sender.tick(now, measure) {
            link.send(p);
        }
        let problem = match link.sender.health(now) {
            Health::Ok => return,
            Health::NoAnswer => {
                "Game mouse off: no answer from tr-pad, install or update it on the host"
            }
            Health::NoDevice => {
                "Game mouse off: tr-pad cannot create a mouse, check /dev/uinput on the host"
            }
        };
        log::warn!("{problem}");
        self.stop_game();
        self.notify(problem);
    }

    /// The text over the picture: a notice, else the numbers if wanted.
    fn show_stats(&mut self, now: Instant) {
        if self
            .stats_shown
            .is_some_and(|t| now.saturating_duration_since(t) < STATS_INTERVAL)
        {
            return;
        }
        self.stats_shown = Some(now);
        if self.notice.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.notice = None;
        }
        let text = match &self.notice {
            Some((t, _)) => Some(t.clone()),
            None if self.config.show_stats => self.stream().map(|s| {
                let ping = s.mouse.as_mut().and_then(|m| m.sender.ping(now));
                meter::text(s.frames.fps(now), ping)
            }),
            None => None,
        };
        self.ui.overlay.show(text.as_deref());
    }

    /// Start the timer behind the controllers, the game mouse and the
    /// numbers.
    fn start_pads(&mut self) {
        if self.pad_timer.is_some() {
            return;
        }
        if self.stream().is_some_and(|s| s.pad.is_some()) {
            gamepad::set_system_gestures(false);
        }
        let block = RcBlock::new(|_t: NonNull<NSTimer>| {
            with_app(App::pad_tick);
        });
        let timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_repeats_block(1.0 / 120.0, true, &block)
        };
        // Keep polling while a menu is open or the window is being resized.
        unsafe { NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
        self.pad_timer = Some(timer);
    }

    fn stop_pads(&mut self) {
        if let Some(t) = self.pad_timer.take() {
            t.invalidate();
            gamepad::set_system_gestures(true);
        }
    }

    fn pad_tick(&mut self) {
        let now = Instant::now();
        self.mouse_tick(now);
        self.show_stats(now);
        let focused = self.capturing();
        let Some(link) = self.stream().and_then(|s| s.pad.as_mut()) else {
            return;
        };
        let mut states = gamepad::read();
        if !focused {
            states = pads::at_rest(&states);
        }
        let packets = link.sender.tick(Instant::now(), &states);
        link.send(packets);
    }

    /// Install the keyboard tap if capture is wanted, allowed and useful
    /// (connected), and not already on.
    fn ensure_tap(&mut self) {
        if self.tap.is_some()
            || !self.config.capture_system_keys
            || !matches!(self.state, State::Streaming(_))
            || !tap::trusted()
        {
            return;
        }
        self.tap = Tap::install(on_tap_key);
        if self.tap.is_none() {
            log::warn!("could not install the keyboard tap");
        }
    }

    /// Size the window to the video's aspect, as large as fits on screen.
    fn fit_window(&mut self, dims: (u32, u32)) {
        let full = self
            .ui
            .window
            .styleMask()
            .contains(NSWindowStyleMask::FullScreen);
        if full {
            return;
        }
        let Some(screen) = self
            .ui
            .window
            .screen()
            .or_else(|| NSScreen::mainScreen(self.mtm))
        else {
            return;
        };
        let vf = screen.visibleFrame();
        // Leave room for the title bar.
        let Some(r) = geometry::fit(
            vf.size.width * 0.9,
            vf.size.height * 0.9 - 28.0,
            dims.0 as f64,
            dims.1 as f64,
        ) else {
            return;
        };
        self.ui
            .window
            .setContentSize(NSSize::new(r.w.floor(), r.h.floor()));
        self.ui.window.center();
        if let Some(s) = self.stream() {
            s.window_sized = true;
        }
    }

    /// Closing joins the network thread and DELETEs the session on the host,
    /// which can take seconds if the host is gone: keep it off the main
    /// thread. `linger` gives queued key-ups a moment to leave first.
    fn close_session(&self, session: Session, linger: bool) {
        self.closing.run(move || {
            if linger {
                std::thread::sleep(Duration::from_millis(100));
            }
            session.close();
        });
    }

    /// Back to the connection screen. `message` goes in the status line.
    fn end_stream(&mut self, message: Option<&str>) {
        self.stop_game();
        self.notice = None;
        self.generation += 1;
        let old = std::mem::replace(&mut self.state, State::Picker);
        self.tap = None;
        self.stop_pads();
        if let State::Streaming(mut s) = old {
            for e in s.keyboard.release_all() {
                s.session.send_input(e);
            }
            if let Some(p) = s.audio.take() {
                let (underruns, dropped) = p.stats();
                log::info!("audio: {underruns} underrun(s), {dropped} frame(s) dropped");
            }
            if let Some(mut link) = s.pad.take() {
                let packets = link.sender.disconnect_all();
                link.send(packets);
            }
            log::info!("leaving {} ({})", s.name, s.url);
            self.close_session(s.session, true);
        }
        self.video.reset();
        self.ui.show_video(false);
        self.ui.window.setTitle(&NSString::from_str("TailRemote"));
        self.fill_display_menu();
        if let Some(m) = message {
            self.ui.set_status(m);
        }
        self.refresh_host_list();
        self.start_scan();
    }

    /// The Display menu lists the host's displays while streaming, with the
    /// current one checked; it is empty otherwise.
    fn fill_display_menu(&self) {
        self.fill_menu_with_displays(&self.display_menu);
    }

    fn fill_menu_with_displays(&self, menu: &NSMenu) {
        let (labels, current) = match &self.state {
            State::Streaming(s) => (
                s.displays.iter().map(hosts::display_label).collect(),
                s.displays.iter().position(|d| d.id == s.display_id),
            ),
            _ => (Vec::new(), None),
        };
        ui::fill_display_menu(self.mtm, menu, &self.ui.controller, &labels, current);
    }

    /// Show another display of the same host, on the same session. The
    /// window follows once the first picture in the new shape arrives.
    fn switch_display(&mut self, index: isize) {
        let Some(s) = self.stream() else {
            return;
        };
        let Some(d) = usize::try_from(index).ok().and_then(|i| s.displays.get(i)) else {
            return;
        };
        if d.id == s.display_id {
            return;
        }
        let id = d.id.clone();
        s.display_size = (d.pixel_width, d.pixel_height);
        s.display_id = id.clone();
        let url = s.url.clone();
        self.release_input();
        self.config.displays.insert(url, id.clone());
        self.save_config();
        if let Some(mode) = self.mode() {
            self.change(Change::Display(id, mode));
        }
        self.show_title();
        self.fill_display_menu();
        self.update_bar();
    }

    fn drain_session(&mut self) {
        self.wake_pending.store(false, Ordering::Release);
        loop {
            let Some(s) = self.stream() else {
                return;
            };
            let ev = match s.session.events().try_recv() {
                Ok(ev) => ev,
                Err(_) => return,
            };
            match ev {
                SessionEvent::Connected => log::info!("media connected"),
                SessionEvent::InputReady => s.input_ready = true,
                SessionEvent::Video(f) => {
                    s.frames.push(Instant::now());
                    let before = self.video.dims();
                    let r = self.video.push(&f);
                    let Some(s) = self.stream() else { return };
                    if r == Push::NeedKeyframe
                        && s.last_keyframe_request
                            .is_none_or(|t| t.elapsed() >= KEYFRAME_INTERVAL)
                    {
                        log::debug!("requesting keyframe");
                        s.session.request_keyframe();
                        s.last_keyframe_request = Some(Instant::now());
                    }
                    // The window was sized from the display's size; follow
                    // the picture if it differs, and later on when another
                    // display has another shape.
                    let sized_for = before.unwrap_or(s.display_size);
                    if let Some(d) = self.video.dims()
                        && d != sized_for
                        && (before.is_none() || !geometry::same_shape(sized_for, d))
                    {
                        self.fit_window(d);
                    }
                }
                SessionEvent::Audio(a) => {
                    if let Some(p) = s.audio.as_mut() {
                        p.push(&a.data);
                    }
                }
                SessionEvent::HostText(t) => log::info!("host says: {t}"),
                SessionEvent::HostBinary(_) => {}
                SessionEvent::Closed(reason) => {
                    self.end_stream(Some(&format!("Disconnected: {reason}.")));
                    return;
                }
            }
        }
    }
}

const CURSOR: &str = "remote cursor";

/// Pass answers on until the link is dropped.
fn receive_acks(socket: &UdpSocket, tx: &Sender<(Ack, Instant)>, link: &Weak<()>) {
    let mut buf = [0u8; 64];
    while link.strong_count() > 0 {
        match socket.recv(&mut buf) {
            Ok(n) => {
                let at = Instant::now();
                if let Some(ack) = Ack::decode(&buf[..n])
                    && tx.send((ack, at)).is_err()
                {
                    return;
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            // Likely refused: nobody listens on the port right now.
            Err(e) => {
                log::trace!("ack: {e}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

/// Worker that applies changes to a running session one at a time, so quick
/// clicks reach the host in order. Ends when the stream drops the sender.
fn apply_changes(control: SessionControl, generation: u64) -> Sender<Change> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for change in rx {
            let (what, result) = match change {
                Change::Mode(mode) => ("stream mode", control.set_mode(mode)),
                Change::Display(id, mode) => ("display", control.switch_display(&id, mode)),
                Change::Cursor(show) => (CURSOR, control.show_cursor(show)),
            };
            let result = result.map_err(|e| e.to_string());
            DispatchQueue::main().exec_async(move || {
                with_app(|a| a.on_changed(generation, what, result));
            });
        }
    });
    tx
}

/// Wake the main thread when the session has events, coalescing bursts into
/// one drain.
fn make_notify(pending: Arc<AtomicBool>) -> Notify {
    Box::new(move || {
        if !pending.swap(true, Ordering::AcqRel) {
            DispatchQueue::main().exec_async(|| {
                if with_app(App::drain_session).is_none() {
                    // Busy: try again on the next turn rather than lose the
                    // wake-up.
                    defer(App::drain_session);
                }
            });
        }
    })
}
