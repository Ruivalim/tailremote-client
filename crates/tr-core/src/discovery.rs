//! Find TailRemote hosts on the tailnet.
//!
//! Reads peers from `tailscale status --json`, then asks each online peer for
//! `/api/status` on the TailRemote HTTPS port. Whoever answers is a host.

use std::net::IpAddr;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Duration;

use serde::Deserialize;

use crate::api::{HostClient, HostStatus};

pub const DEFAULT_PORT: u16 = 7443;

#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    #[error("tailscale CLI not found (set TAILSCALE_CLI to its path)")]
    CliNotFound,
    #[error("tailscale status failed: {0}")]
    Cli(String),
    #[error("could not parse tailscale status: {0}")]
    Parse(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Node {
    #[serde(default, rename = "HostName")]
    pub host_name: String,
    #[serde(default, rename = "DNSName")]
    pub dns_name: String,
    #[serde(default, rename = "OS")]
    pub os: String,
    #[serde(default)]
    pub online: bool,
    #[serde(default, rename = "TailscaleIPs")]
    pub tailscale_ips: Vec<IpAddr>,
}

impl Node {
    /// MagicDNS name without the trailing dot, or `None` when MagicDNS is off.
    pub fn fqdn(&self) -> Option<&str> {
        let n = self.dns_name.trim_end_matches('.');
        (!n.is_empty()).then_some(n)
    }

    pub fn ipv4(&self) -> Option<IpAddr> {
        self.tailscale_ips.iter().copied().find(IpAddr::is_ipv4)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Tailnet {
    #[serde(rename = "Self")]
    pub me: Node,
    #[serde(default)]
    pub peer: std::collections::BTreeMap<String, Node>,
}

impl Tailnet {
    pub fn parse(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }

    pub fn online_peers(&self) -> impl Iterator<Item = &Node> {
        self.peer.values().filter(|n| n.online)
    }
}

fn cli_candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(p) = std::env::var_os("TAILSCALE_CLI") {
        v.push(PathBuf::from(p));
    }
    v.push(PathBuf::from("tailscale"));
    // Apps opened from Finder get a bare PATH (/usr/bin:/bin:...), so look
    // in the usual install places by full path too.
    v.push(PathBuf::from("/usr/local/bin/tailscale"));
    v.push(PathBuf::from("/opt/homebrew/bin/tailscale"));
    // The Mac App Store / standalone app ships the CLI inside the bundle.
    v.push(PathBuf::from(
        "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
    ));
    v
}

/// Turn the CLI's stdout into a [`Tailnet`]. Anything that is not JSON is
/// reported with the CLI's own first line, which says what went wrong far
/// better than a parse error at column 1.
fn parse_status_output(stdout: &str) -> Result<Tailnet, DiscoveryError> {
    let trimmed = stdout.trim_start();
    if !trimmed.starts_with('{') {
        let first = trimmed.lines().next().unwrap_or("").trim();
        let msg = if first.is_empty() {
            "no output".to_string()
        } else {
            first.to_string()
        };
        return Err(DiscoveryError::Cli(msg));
    }
    Ok(Tailnet::parse(trimmed)?)
}

pub fn read_tailnet() -> Result<Tailnet, DiscoveryError> {
    for cli in cli_candidates() {
        let out = match Command::new(&cli)
            .args(["status", "--json"])
            // The macOS app's binary runs as the CLI only when it thinks a
            // shell started it; launched from an app it tries to open its
            // GUI instead and prints an error. This forces CLI mode; other
            // builds of the CLI ignore it.
            .env("TAILSCALE_BE_CLI", "1")
            .output()
        {
            Ok(o) => o,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(DiscoveryError::Cli(e.to_string())),
        };
        if !out.status.success() {
            return Err(DiscoveryError::Cli(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        return parse_status_output(&String::from_utf8_lossy(&out.stdout));
    }
    Err(DiscoveryError::CliNotFound)
}

#[derive(Debug, Clone)]
pub struct FoundHost {
    pub url: String,
    pub node: Node,
    pub status: HostStatus,
}

/// Probe every online peer in parallel. Peers without MagicDNS are skipped:
/// the host's certificate is only valid for its `*.ts.net` name.
pub fn scan(tailnet: &Tailnet, port: u16, timeout: Duration) -> Vec<FoundHost> {
    let handles: Vec<_> = tailnet
        .online_peers()
        .filter_map(|n| n.fqdn().map(|f| (n.clone(), format!("https://{f}:{port}"))))
        .map(|(node, url)| {
            thread::spawn(move || {
                let status = HostClient::new(&url, timeout).status().ok()?;
                Some(FoundHost { url, node, status })
            })
        })
        .collect();
    let mut found: Vec<FoundHost> = handles
        .into_iter()
        .filter_map(|h| h.join().ok().flatten())
        .collect();
    found.sort_by(|a, b| a.status.name.cmp(&b.status.name));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "Self": {"HostName":"macbook","DNSName":"macbook.tail1.ts.net.","OS":"macOS",
               "Online":true,"TailscaleIPs":["100.122.204.61","fd7a:115c:a1e0::1"]},
      "Peer": {
        "nodekey:a": {"HostName":"main","DNSName":"main.tail1.ts.net.","OS":"linux",
                      "Online":true,"TailscaleIPs":["100.64.0.2"]},
        "nodekey:b": {"HostName":"phone","DNSName":"phone.tail1.ts.net.","OS":"android",
                      "Online":false,"TailscaleIPs":["100.64.0.3"]},
        "nodekey:c": {"HostName":"nodns","DNSName":"","Online":true,"TailscaleIPs":[]}
      }
    }"#;

    #[test]
    fn parses_self_and_filters_offline() {
        let t = Tailnet::parse(SAMPLE).unwrap();
        assert_eq!(t.me.ipv4().unwrap().to_string(), "100.122.204.61");
        let online: Vec<_> = t.online_peers().map(|n| n.host_name.as_str()).collect();
        assert_eq!(online, ["main", "nodns"]);
    }

    #[test]
    fn fqdn_strips_dot_and_handles_missing_dns() {
        let t = Tailnet::parse(SAMPLE).unwrap();
        assert_eq!(t.peer["nodekey:a"].fqdn(), Some("main.tail1.ts.net"));
        assert_eq!(t.peer["nodekey:c"].fqdn(), None);
    }

    #[test]
    fn non_json_output_reports_the_cli_message() {
        // What the Tailscale.app binary prints when it starts in GUI mode.
        let err = parse_status_output(
            "The Tailscale GUI failed to start: The operation couldn't be completed.\n\n",
        )
        .unwrap_err();
        assert!(err.to_string().contains("GUI failed to start"), "{err}");
        assert!(
            parse_status_output("")
                .unwrap_err()
                .to_string()
                .contains("no output")
        );
        assert!(parse_status_output("  \n").is_err());
    }

    #[test]
    fn json_after_leading_whitespace_still_parses() {
        let t = parse_status_output(&format!("\n  {SAMPLE}")).unwrap();
        assert_eq!(t.me.host_name, "macbook");
        // Starts like JSON but is broken: a parse error, not a panic.
        assert!(matches!(
            parse_status_output("{oops"),
            Err(DiscoveryError::Parse(_))
        ));
    }

    #[test]
    fn tolerates_missing_peer_map() {
        // A fresh tailnet with no peers omits "Peer" entirely.
        let t = Tailnet::parse(r#"{"Self":{"HostName":"x","Online":true}}"#).unwrap();
        assert_eq!(t.online_peers().count(), 0);
        assert!(t.me.ipv4().is_none());
    }
}
