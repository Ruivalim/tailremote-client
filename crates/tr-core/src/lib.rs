//! Core of the TailRemote client: host API, tailnet discovery, input wire
//! format and the WebRTC session. Platform code (window, decoder, keyboard
//! capture) lives in the app crates.

pub mod api;
pub mod discovery;
pub mod input;
pub mod mouse;
pub mod pad;
pub mod session;

pub use api::{Codec, HostClient, HostStatus};
pub use session::{AudioFrame, Session, SessionConfig, SessionEvent, VideoFrame};
