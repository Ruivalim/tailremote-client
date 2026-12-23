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
            .send_json(req)?;
        Self::check(&mut resp)?;
        resp.body_mut()
            .read_json()
            .map_err(|e| ApiError::Decode(e.to_string()))
    }

    /// Tell the host the session is over, so it frees capture right away
    /// instead of waiting for the ICE timeout.
    pub fn close_session(&self, session_id: &str) -> Result<(), ApiError> {
        let mut resp = self
            .agent
            .delete(format!("{}/api/sessions/{}", self.base, session_id))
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
        };
        let v = serde_json::to_value(&req).unwrap();
        assert_eq!(v["displayID"], "DP-1");
        assert_eq!(v["clientId"], "abc");
        assert_eq!(v["preferredCodec"], "H264");
        assert_eq!(v["showCursor"], false);
        assert!(v.get("maxWidth").is_none());
    }
}
