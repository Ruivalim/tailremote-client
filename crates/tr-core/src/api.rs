//! HTTP signaling against a TailRemote host.
//!
//! Over the tailnet the host is reached through `tailscale serve` on HTTPS
//! (default port 7443) and trusts tailnet identity, so no token is needed.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use ureq::Agent;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("network error talking to host: {0}")]
    Transport(#[from] ureq::Error),
    #[error("host answered {status}: {message}")]
    Host {
        status: u16,
        message: String,
        code: Option<String>,
        auth_required: bool,
    },
    #[error("unexpected response from host: {0}")]
    Decode(String),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Display {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub pixel_width: u32,
    #[serde(default)]
    pub pixel_height: u32,
    #[serde(default)]
    pub refresh_rate: f64,
    #[serde(default)]
    pub primary: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    pub name: String,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub codecs: Vec<String>,
    /// True when the request came from the host machine itself; the host
    /// refuses offers in that case.
    #[serde(default)]
    pub same_device: bool,
    #[serde(default)]
    pub displays: Vec<Display>,
    #[serde(default)]
    pub connections: u32,
}

impl HostStatus {
    pub fn primary_display(&self) -> Option<&Display> {
        self.displays
            .iter()
            .find(|d| d.primary)
            .or_else(|| self.displays.first())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Codec {
    H264,
    H265,
}

/// Frame rate and bitrate cap of a stream; can change while it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamMode {
    /// The host only takes 30, 60, 90 or 120.
    pub fps: u32,
    /// `None` is the host's own ceiling (50 Mbps).
    pub max_bitrate_mbps: Option<u32>,
}

/// Macroblocks per second of H.264 level 5.2, the highest level we offer.
/// Asking for more would make the host shrink the picture to fit.
const H264_MAX_MBPS: u64 = 2_073_600;

impl StreamMode {
    pub const DATA_SAVER: Self = Self {
        fps: 30,
        max_bitrate_mbps: Some(3),
    };

    /// The two modes of the web viewer. Data Saver is fixed; otherwise
    /// ("Maxxing") the highest rate that the host's display, our screen and
    /// the codec level all manage, with no bitrate cap.
    pub fn choose(data_saver: bool, display: &Display, viewer_hz: u32) -> Self {
        if data_saver {
            return Self::DATA_SAVER;
        }
        // Real refresh rates sit around the nominal one (59.94, 119.88,
        // 144): same thresholds as the web viewer.
        let host = match display.refresh_rate {
            hz if hz >= 110.0 => 120,
            hz if hz >= 82.0 => 90,
            _ => 60,
        };
        let blocks = |px: u32| u64::from(px.div_ceil(16));
        let mbs = blocks(display.pixel_width) * blocks(display.pixel_height);
        let fps = [120, 90]
            .into_iter()
            .find(|&f| f <= host && f <= viewer_hz && mbs * u64::from(f) <= H264_MAX_MBPS)
            .unwrap_or(60);
        Self {
            fps,
            max_bitrate_mbps: None,
        }
    }

    fn body(&self) -> serde_json::Value {
        serde_json::json!({
            "fps": self.fps,
            "updateBitrate": true,
            "maxBitrateMbps": self.max_bitrate_mbps,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferRequest {
    pub sdp: String,
    #[serde(rename = "displayID")]
    pub display_id: String,
    pub fps: u32,
    pub audio: bool,
    pub show_cursor: bool,
    /// Stable per install. The host replaces an older session from a
    /// different client id, and keeps sessions from the same one apart.
    pub client_id: String,
    pub preferred_codec: Codec,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_bitrate_mbps: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OfferAnswer {
    #[serde(rename = "sessionID")]
    pub session_id: String,
    pub sdp: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ErrorBody {
    #[serde(default)]
    error: String,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    auth_required: bool,
}

#[derive(Clone)]
pub struct HostClient {
    base: String,
    agent: Agent,
}

impl HostClient {
    /// `base` like `https://main.example.ts.net:7443`. A trailing slash is fine.
    pub fn new(base: &str, timeout: Duration) -> Self {
        let agent: Agent = Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            base: base.trim_end_matches('/').to_string(),
            agent,
        }
    }

    /// Also sent as `Origin` on every request that changes something, as a
    /// browser would: macOS hosts answer 403 when it is missing.
    pub fn base(&self) -> &str {
        &self.base
    }

    fn check(resp: &mut ureq::http::Response<ureq::Body>) -> Result<(), ApiError> {
        let status = resp.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(());
        }
        let text = resp.body_mut().read_to_string().unwrap_or_default();
        let body: ErrorBody = serde_json::from_str(&text).unwrap_or_default();
        let message = if body.error.is_empty() {
            text
        } else {
            body.error
        };
        Err(ApiError::Host {
            status,
            message,
            code: body.code,
            auth_required: body.auth_required || status == 401,
        })
    }

    pub fn status(&self) -> Result<HostStatus, ApiError> {
        let mut resp = self.agent.get(format!("{}/api/status", self.base)).call()?;
        Self::check(&mut resp)?;
        resp.body_mut()
            .read_json()
            .map_err(|e| ApiError::Decode(e.to_string()))
    }

    pub fn offer(&self, req: &OfferRequest) -> Result<OfferAnswer, ApiError> {
        let mut resp = self
            .agent
            .post(format!("{}/api/offer", self.base))
            .header("Origin", &self.base)
            .send_json(req)?;
        Self::check(&mut resp)?;
        resp.body_mut()
            .read_json()
            .map_err(|e| ApiError::Decode(e.to_string()))
    }

    /// Change frame rate and bitrate cap of a running session.
    pub fn set_stream_mode(&self, session_id: &str, mode: StreamMode) -> Result<(), ApiError> {
        self.post_session(session_id, "stream", &mode.body())
    }

    /// Have the host draw its cursor into the picture, or stop. Off by
    /// default, since the app shows the local one.
    pub fn set_show_cursor(&self, session_id: &str, show: bool) -> Result<(), ApiError> {
        self.post_session(
            session_id,
            "stream",
            &serde_json::json!({"showCursor": show}),
        )
    }

    /// Point a running session at another display. The stream goes on over
    /// the same connection, starting with a keyframe in the new size.
    pub fn switch_display(
        &self,
        session_id: &str,
        display_id: &str,
        mode: StreamMode,
    ) -> Result<(), ApiError> {
        let mut body = mode.body();
        body["displayId"] = display_id.into();
        self.post_session(session_id, "display", &body)
    }

    fn post_session(
        &self,
        session_id: &str,
        what: &str,
        body: &serde_json::Value,
    ) -> Result<(), ApiError> {
        let mut resp = self
            .agent
            .post(format!("{}/api/sessions/{session_id}/{what}", self.base))
            .header("Origin", &self.base)
            .send_json(body)?;
        Self::check(&mut resp)
    }

    /// Tell the host the session is over, so it frees capture right away
    /// instead of waiting for the ICE timeout.
    pub fn close_session(&self, session_id: &str) -> Result<(), ApiError> {
        let mut resp = self
            .agent
            .delete(format!("{}/api/sessions/{}", self.base, session_id))
            .header("Origin", &self.base)
            .call()?;
        Self::check(&mut resp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_status_payload() {
        // Trimmed from a live Linux host (2.4.0).
        let json = r#"{"name":"main","platform":"linux","codecs":["H265","H264"],
            "sameDevice":false,"displays":[
            {"id":"DP-1","name":"A","width":1920,"height":1080,"pixelWidth":1920,
             "pixelHeight":1080,"refreshRate":60,"primary":false,"isVirtual":false,"modes":[]},
            {"id":"DP-2","name":"B","width":2560,"height":1080,"pixelWidth":2560,
             "pixelHeight":1080,"refreshRate":60,"primary":true,"isVirtual":false,"modes":[]}],
            "connections":1,"update":{"current":"2.4.0"}}"#;
        let s: HostStatus = serde_json::from_str(json).unwrap();
        assert_eq!(s.codecs, ["H265", "H264"]);
        assert_eq!(s.primary_display().unwrap().id, "DP-2");
    }

    #[test]
    fn status_without_displays_has_no_primary() {
        let s: HostStatus = serde_json::from_str(r#"{"name":"x"}"#).unwrap();
        assert!(s.primary_display().is_none());
    }

    #[test]
    fn offer_request_uses_host_field_names() {
        let req = OfferRequest {
            sdp: "v=0".into(),
            display_id: "DP-1".into(),
            fps: 60,
            audio: false,
            show_cursor: false,
            client_id: "abc".into(),
            preferred_codec: Codec::H264,
            max_width: None,
            max_height: None,
            max_bitrate_mbps: None,
        };
        let v = serde_json::to_value(&req).unwrap();
        assert_eq!(v["displayID"], "DP-1");
        assert_eq!(v["clientId"], "abc");
        assert_eq!(v["preferredCodec"], "H264");
        assert_eq!(v["showCursor"], false);
        assert!(v.get("maxWidth").is_none());
        assert!(v.get("maxBitrateMbps").is_none());
        let capped = OfferRequest {
            max_bitrate_mbps: Some(3),
            ..req
        };
        assert_eq!(serde_json::to_value(&capped).unwrap()["maxBitrateMbps"], 3);
    }

    fn display(w: u32, h: u32, hz: f64) -> Display {
        serde_json::from_value(serde_json::json!({
            "id": "D", "pixelWidth": w, "pixelHeight": h, "refreshRate": hz
        }))
        .unwrap()
    }

    #[test]
    fn maxxing_takes_the_highest_rate_everyone_manages() {
        let fps = |w, h, hz, viewer| StreamMode::choose(false, &display(w, h, hz), viewer).fps;
        assert_eq!(fps(1920, 1080, 143.9, 120), 120);
        assert_eq!(fps(1920, 1080, 119.88, 60), 60, "our screen is the limit");
        assert_eq!(fps(1920, 1080, 59.94, 120), 60, "their display is");
        assert_eq!(fps(1920, 1080, 100.0, 120), 90);
        assert_eq!(fps(3840, 2160, 144.0, 120), 60, "level 5.2 is");
        // Hosts that do not say, and a screen we could not ask.
        assert_eq!(fps(0, 0, 0.0, 0), 60);
        assert_eq!(fps(u32::MAX, u32::MAX, 1e9, u32::MAX), 60);
        let m = StreamMode::choose(false, &display(1920, 1080, 60.0), 60);
        assert_eq!(m.max_bitrate_mbps, None);
    }

    #[test]
    fn data_saver_ignores_the_displays() {
        let m = StreamMode::choose(true, &display(1920, 1080, 144.0), 120);
        assert_eq!(m, StreamMode::DATA_SAVER);
    }

    /// Answer one request with `status` and `reply`; gives back the request.
    fn serve_once(status: &str, reply: &str) -> (HostClient, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = HostClient::new(
            &format!("http://{}/", l.local_addr().unwrap()),
            Duration::from_secs(5),
        );
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
            reply.len()
        );
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            // The bodies here are one flat JSON object: `}` ends them.
            while !got.ends_with(b"}") {
                let n = s.read(&mut buf).unwrap();
                assert!(n > 0, "request cut short");
                got.extend_from_slice(&buf[..n]);
            }
            s.write_all(reply.as_bytes()).unwrap();
            String::from_utf8(got).unwrap()
        });
        (client, t)
    }

    fn json_body(request: &str) -> serde_json::Value {
        serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
    }

    #[test]
    fn stream_mode_lifts_the_cap_with_an_explicit_null() {
        let (client, t) = serve_once("200 OK", "{}");
        let mode = StreamMode {
            fps: 60,
            max_bitrate_mbps: None,
        };
        client.set_stream_mode("s1", mode).unwrap();
        let req = t.join().unwrap();
        assert!(req.starts_with("POST /api/sessions/s1/stream "), "{req}");
        assert_eq!(
            json_body(&req),
            serde_json::json!({"fps": 60, "updateBitrate": true, "maxBitrateMbps": null})
        );
    }

    #[test]
    fn show_cursor_leaves_the_stream_mode_alone() {
        let (client, t) = serve_once("200 OK", "{}");
        client.set_show_cursor("s1", true).unwrap();
        let req = t.join().unwrap();
        assert!(req.starts_with("POST /api/sessions/s1/stream "), "{req}");
        assert_eq!(json_body(&req), serde_json::json!({"showCursor": true}));
    }

    #[test]
    fn changes_carry_the_host_as_origin() {
        // macOS hosts refuse a POST or DELETE without it.
        let (client, t) = serve_once("200 OK", "{}");
        client.set_show_cursor("s1", true).unwrap();
        let req = t.join().unwrap().to_ascii_lowercase();
        let origin = format!("\r\norigin: {}\r\n", client.base());
        assert!(req.contains(&origin), "{req}");
    }

    #[test]
    fn switch_display_names_the_display_and_reports_a_dead_session() {
        let (client, t) = serve_once("404 Not Found", r#"{"error":"Session closed"}"#);
        let err = client
            .switch_display("s1", "DP-2", StreamMode::DATA_SAVER)
            .unwrap_err();
        assert!(
            matches!(&err, ApiError::Host { status: 404, message, .. } if message == "Session closed"),
            "{err:?}"
        );
        let req = t.join().unwrap();
        assert!(req.starts_with("POST /api/sessions/s1/display "), "{req}");
        let body = json_body(&req);
        assert_eq!(body["displayId"], "DP-2");
        assert_eq!(body["maxBitrateMbps"], 3);
    }
}
