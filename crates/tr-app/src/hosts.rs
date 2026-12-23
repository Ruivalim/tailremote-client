//! What the connection screen offers: one entry per host, or one per
//! display when a host has several.

use tr_core::api::Display;
use tr_core::discovery::FoundHost;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub label: String,
    pub url: String,
    /// `None` means "the remembered one, else the primary".
    pub display: Option<String>,
}

/// Human name for a display: the monitor name without the trailing serial
/// the host appends (`LG ULTRAWIDE 0x01010101`), or the id when unnamed.
pub fn display_label(d: &Display) -> String {
    let mut words: Vec<&str> = d.name.split_whitespace().collect();
    if words.last().is_some_and(|w| {
        w.len() > 2 && w.starts_with("0x") && w[2..].chars().all(|c| c.is_ascii_hexdigit())
    }) {
        words.pop();
    }
    let name = words.join(" ");
    let name = if name.is_empty() { d.id.clone() } else { name };
    if d.pixel_width > 0 && d.pixel_height > 0 {
        format!("{name} ({}×{})", d.pixel_width, d.pixel_height)
    } else {
        name
    }
}

const LAST: &str = "  (last used)";

/// Entries for the found hosts. The last used host and display come first
/// and are marked; when the scan has not found the last host (yet), it is
/// still offered so reconnecting never waits for the scan.
pub fn build(hosts: &[FoundHost], last: Option<(&str, Option<&str>)>) -> Vec<Pick> {
    let mut picks = Vec::new();
    for h in hosts {
        let name = &h.status.name;
        match h.status.displays.as_slice() {
            [] | [_] => {
                let size = h
                    .status
                    .primary_display()
                    .filter(|d| d.pixel_width > 0)
                    .map(|d| format!(", {}×{}", d.pixel_width, d.pixel_height))
                    .unwrap_or_default();
                picks.push(Pick {
                    label: format!("{name} ({}{size})", h.status.platform),
                    url: h.url.clone(),
                    display: None,
                });
            }
            many => {
                for d in many {
                    picks.push(Pick {
                        label: format!("{name}: {}", display_label(d)),
                        url: h.url.clone(),
                        display: Some(d.id.clone()),
                    });
                }
            }
        }
    }

    let Some((last_url, last_display)) = last else {
        return picks;
    };
    // The entry for the last host: its remembered display if listed
    // separately, else its single entry.
    let pos = picks
        .iter()
        .position(|p| {
            p.url == last_url && last_display.is_some() && p.display.as_deref() == last_display
        })
        .or_else(|| picks.iter().position(|p| p.url == last_url));
    match pos {
        Some(i) => {
            let mut p = picks.remove(i);
            p.label.push_str(LAST);
            picks.insert(0, p);
        }
        None => picks.insert(
            0,
            Pick {
                label: format!("{}{LAST}", short_name(last_url)),
                url: last_url.to_string(),
                display: last_display.map(str::to_string),
            },
        ),
    }
    picks
}

/// `main` from `https://main.tail1.ts.net:7443`; IP addresses stay whole.
pub fn short_name(url: &str) -> &str {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let host = rest.split([':', '/']).next().unwrap_or(rest);
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return host;
    }
    host.split('.')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tr_core::HostStatus;
    use tr_core::discovery::Node;

    fn display(id: &str, name: &str, w: u32, primary: bool) -> serde_json::Value {
        serde_json::json!({"id": id, "name": name, "pixelWidth": w, "pixelHeight": 1080, "primary": primary})
    }

    fn host(name: &str, displays: Vec<serde_json::Value>) -> FoundHost {
        let status: HostStatus = serde_json::from_value(serde_json::json!({
            "name": name, "platform": "linux", "displays": displays
        }))
        .unwrap();
        let node: Node = serde_json::from_value(serde_json::json!({"HostName": name})).unwrap();
        FoundHost {
            url: format!("https://{name}.t.ts.net:7443"),
            node,
            status,
        }
    }

    fn two_screens() -> FoundHost {
        host(
            "main",
            vec![
                display("DP-1", "HGC QUARTZO Q23C 0x00000001", 1920, true),
                display(
                    "DP-2",
                    "LG Electronics LG ULTRAWIDE 0x01010101",
                    2560,
                    false,
                ),
            ],
        )
    }

    #[test]
    fn label_drops_the_serial_and_falls_back_to_the_id() {
        let d: Display =
            serde_json::from_value(display("DP-2", "LG ULTRAWIDE 0x01010101", 2560, false))
                .unwrap();
        assert_eq!(display_label(&d), "LG ULTRAWIDE (2560×1080)");
        // A word that merely starts with 0x but is not hex stays.
        let d: Display = serde_json::from_value(display("X", "Monitor 0xZZ", 0, false)).unwrap();
        assert_eq!(display_label(&d), "Monitor 0xZZ");
        let d: Display = serde_json::from_value(display("HDMI-1", "  0xab ", 0, false)).unwrap();
        assert_eq!(display_label(&d), "HDMI-1");
    }

    #[test]
    fn one_entry_per_display_when_there_are_several() {
        let p = build(
            &[
                two_screens(),
                host("box", vec![display("0", "", 1280, true)]),
            ],
            None,
        );
        let labels: Vec<_> = p.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "main: HGC QUARTZO Q23C (1920×1080)",
                "main: LG Electronics LG ULTRAWIDE (2560×1080)",
                "box (linux, 1280×1080)",
            ]
        );
        assert_eq!(p[1].display.as_deref(), Some("DP-2"));
        assert_eq!(p[2].display, None, "single display: let the host pick");
    }

    #[test]
    fn last_display_moves_to_the_top_and_is_marked() {
        let url = "https://main.t.ts.net:7443";
        let p = build(&[two_screens()], Some((url, Some("DP-2"))));
        assert_eq!(p[0].display.as_deref(), Some("DP-2"));
        assert!(p[0].label.ends_with("(last used)"));
        assert!(!p[1].label.contains("last used"));
        assert_eq!(p.len(), 2, "moved, not duplicated");
    }

    #[test]
    fn unknown_last_display_marks_the_first_entry_of_that_host() {
        // The remembered monitor was unplugged: still offer the host.
        let url = "https://main.t.ts.net:7443";
        let p = build(&[two_screens()], Some((url, Some("HDMI-9"))));
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].display.as_deref(), Some("DP-1"));
        assert!(p[0].label.ends_with("(last used)"));
    }

    #[test]
    fn last_host_not_scanned_yet_is_still_offered() {
        let p = build(&[], Some(("https://main.t.ts.net:7443", Some("DP-2"))));
        assert_eq!(
            p,
            [Pick {
                label: "main  (last used)".into(),
                url: "https://main.t.ts.net:7443".into(),
                display: Some("DP-2".into()),
            }]
        );
    }

    #[test]
    fn short_name_takes_the_first_label() {
        assert_eq!(short_name("https://main.tail1.ts.net:7443"), "main");
        assert_eq!(short_name("main"), "main");
        assert_eq!(short_name("http://10.0.0.1:7443"), "10.0.0.1");
        assert_eq!(short_name(""), "");
    }
}
