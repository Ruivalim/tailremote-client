//! Turning "main" or a URL into a running session. Blocking: call it from a
//! worker thread, never the UI thread.

use std::net::IpAddr;
use std::time::Duration;

use tr_core::api::{ApiError, Display, StreamMode};
use tr_core::discovery::{self, DEFAULT_PORT, Tailnet};
use tr_core::session::{Notify, SessionError};
use tr_core::{Codec, HostClient, HostStatus, Session, SessionConfig};

pub struct Connected {
    pub session: Session,
    pub url: String,
    pub status: HostStatus,
    /// The display being streamed; its pixel size sizes the window before
    /// the first keyframe tells us the real one.
    pub display: Display,
    /// The host's tailnet IPv4, for the gamepad side channel.
    pub host_ip: Option<IpAddr>,
}

/// Tailnet IPv4 of the peer a host URL points at (by MagicDNS name or by
/// IP literal).
pub fn peer_ip(tailnet: &Tailnet, url: &str) -> Option<IpAddr> {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let host = rest.split([':', '/']).next()?;
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(ip);
    }
    tailnet
        .online_peers()
        .find(|n| n.fqdn().is_some_and(|f| f.eq_ignore_ascii_case(host)))
        .and_then(|n| n.ipv4())
}

/// The display to stream: `wanted` when the host still has it, else the
/// primary (a remembered monitor may have been unplugged).
pub fn choose_display<'a>(status: &'a HostStatus, wanted: Option<&str>) -> Option<&'a Display> {
    wanted
        .and_then(|w| status.displays.iter().find(|d| d.id == w))
        .or_else(|| status.primary_display())
}

/// URL for a host given as a URL (kept as is) or a tailnet peer name
/// (`main` or `main.tailnet.ts.net`).
pub fn resolve_url(tailnet: &Tailnet, host: &str) -> Result<String, String> {
    let host = host.trim();
    if host.starts_with("https://") || host.starts_with("http://") {
        return Ok(host.trim_end_matches('/').to_string());
    }
    let node = tailnet
        .online_peers()
        .find(|n| {
            n.host_name.eq_ignore_ascii_case(host)
                || n.fqdn().is_some_and(|f| {
                    f.eq_ignore_ascii_case(host)
                        || f.to_ascii_lowercase()
                            .starts_with(&format!("{}.", host.to_ascii_lowercase()))
                })
        })
        .ok_or_else(|| format!("no online tailnet peer named {host}"))?;
    let fqdn = node
        .fqdn()
        .ok_or_else(|| format!("{host} has no MagicDNS name"))?;
    Ok(format!("https://{fqdn}:{DEFAULT_PORT}"))
}

/// Message for the user, with the host's error codes spelled out.
pub fn describe(e: &SessionError) -> String {
    match e {
        SessionError::Api(ApiError::Host {
            status,
            code,
            message,
            ..
        }) => match (status, code.as_deref()) {
            (403, _) => format!("the host refused the connection: {message}"),
            (404, _) => "the host's display is not available".into(),
            (409, Some("reverse-control")) => {
                "the host is controlling another machine right now".into()
            }
            (429, _) => "the host has reached its session limit".into(),
            _ => e.to_string(),
        },
        _ => e.to_string(),
    }
}

/// What the user's settings and this Mac say about the stream.
pub struct Options {
    pub audio: bool,
    pub data_saver: bool,
    /// Refresh rate of the screen the window is on.
    pub viewer_hz: u32,
    pub client_id: String,
}

/// Resolve, check the host, and start the session.
pub fn connect(
    host: &str,
    display: Option<&str>,
    options: Options,
    notify: Notify,
) -> Result<Connected, String> {
    let tailnet = discovery::read_tailnet().map_err(|e| e.to_string())?;
    let url = resolve_url(&tailnet, host)?;
    let local_ip = tailnet
        .me
        .ipv4()
        .ok_or("this machine has no tailnet IPv4 address")?;
    let client = HostClient::new(&url, Duration::from_secs(10));
    let status = client
        .status()
        .map_err(|e| describe(&SessionError::Api(e)))?;
    if status.same_device {
        return Err("the host refuses connections from its own machine".into());
    }
    let display = choose_display(&status, display)
        .ok_or("the host reports no displays")?
        .clone();
    let session = Session::connect_with_notify(
        client,
        SessionConfig {
            display_id: display.id.clone(),
            mode: StreamMode::choose(options.data_saver, &display, options.viewer_hz),
            codec: Codec::H264,
            client_id: options.client_id,
            local_ip,
            max_size: None,
            audio: options.audio,
        },
        Some(notify),
    )
    .map_err(|e| describe(&e))?;
    let host_ip = peer_ip(&tailnet, &url);
    Ok(Connected {
        session,
        url,
        status,
        display,
        host_ip,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAILNET: &str = r#"{
      "Self": {"HostName":"mac","DNSName":"mac.t.ts.net.","Online":true,"TailscaleIPs":["100.1.1.1"]},
      "Peer": {
        "a": {"HostName":"Main","DNSName":"main.t.ts.net.","Online":true,"TailscaleIPs":["100.1.1.2"]},
        "b": {"HostName":"mainframe","DNSName":"mainframe.t.ts.net.","Online":true,"TailscaleIPs":[]},
        "c": {"HostName":"off","DNSName":"off.t.ts.net.","Online":false,"TailscaleIPs":[]},
        "d": {"HostName":"nodns","DNSName":"","Online":true,"TailscaleIPs":[]}
      }
    }"#;

    fn t() -> Tailnet {
        Tailnet::parse(TAILNET).unwrap()
    }

    #[test]
    fn urls_pass_through_without_trailing_slash() {
        assert_eq!(
            resolve_url(&t(), " https://x.ts.net:7443/ ").unwrap(),
            "https://x.ts.net:7443"
        );
    }

    #[test]
    fn short_name_matches_exactly_not_by_prefix() {
        // "main" must not pick "mainframe" just because it sorts first or
        // shares a prefix.
        assert_eq!(
            resolve_url(&t(), "main").unwrap(),
            "https://main.t.ts.net:7443"
        );
        assert_eq!(
            resolve_url(&t(), "MAINFRAME").unwrap(),
            "https://mainframe.t.ts.net:7443"
        );
        assert_eq!(
            resolve_url(&t(), "main.t.ts.net").unwrap(),
            "https://main.t.ts.net:7443"
        );
    }

    #[test]
    fn offline_unknown_and_dnsless_peers_fail() {
        assert!(resolve_url(&t(), "off").is_err());
        assert!(resolve_url(&t(), "nope").is_err());
        assert!(resolve_url(&t(), "nodns").unwrap_err().contains("MagicDNS"));
    }

    #[test]
    fn chooses_the_wanted_display_or_falls_back_to_primary() {
        let status: HostStatus = serde_json::from_str(
            r#"{"name":"main","displays":[
                {"id":"DP-1","primary":true},{"id":"DP-2","primary":false}]}"#,
        )
        .unwrap();
        assert_eq!(choose_display(&status, Some("DP-2")).unwrap().id, "DP-2");
        assert_eq!(choose_display(&status, None).unwrap().id, "DP-1");
        assert_eq!(choose_display(&status, Some("gone")).unwrap().id, "DP-1");
        let empty: HostStatus = serde_json::from_str(r#"{"name":"x"}"#).unwrap();
        assert!(choose_display(&empty, Some("DP-1")).is_none());
    }

    #[test]
    fn peer_ip_from_name_or_literal() {
        assert_eq!(
            peer_ip(&t(), "https://main.t.ts.net:7443")
                .unwrap()
                .to_string(),
            "100.1.1.2"
        );
        assert_eq!(
            peer_ip(&t(), "https://MAIN.t.ts.net:7443/")
                .unwrap()
                .to_string(),
            "100.1.1.2"
        );
        assert_eq!(
            peer_ip(&t(), "http://100.9.9.9:7443").unwrap().to_string(),
            "100.9.9.9"
        );
        assert!(
            peer_ip(&t(), "https://mainframe.t.ts.net:7443").is_none(),
            "no IPs"
        );
        assert!(peer_ip(&t(), "https://unknown.t.ts.net:7443").is_none());
    }

    #[test]
    fn host_errors_are_spelled_out() {
        let err = |status, code: Option<&str>| {
            SessionError::Api(ApiError::Host {
                status,
                message: "x".into(),
                code: code.map(Into::into),
                auth_required: false,
            })
        };
        // More than one thing answers 403: show the host's own reason.
        assert!(describe(&err(403, None)).ends_with(": x"));
        assert!(describe(&err(409, Some("reverse-control"))).contains("controlling"));
        assert!(describe(&err(429, None)).contains("limit"));
        assert!(describe(&err(500, None)).contains("500"));
    }
}
