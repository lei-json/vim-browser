/// Starter Safari/WebKit Content Blocker JSON rule list blocking common
/// third-party ad and tracker domains while preserving Google APIs/CDNs.
pub const STARTER_FILTERS_JSON: &str = r#"[
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?doubleclick\\.net[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?googlesyndication\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?googleadservices\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?google-analytics\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?googletagmanager\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?ads-twitter\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?analytics\\.tiktok\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?scorecardresearch\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?quantserve\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?taboola\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?outbrain\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?criteo\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?pubmatic\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?rubiconproject\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?adnxs\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?hotjar\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?mixpanel\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?segment\\.io[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?amplitude\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?amazon-adsystem\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?moatads\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?zedo\\.com[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?popads\\.net[:/]","load-type":["third-party"]},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^https?://([^/]+\\.)?connect\\.facebook\\.net[:/]","load-type":["third-party"]},"action":{"type":"block"}}
]"#;

/// Parsed HTTP(S)/WS(S) origin with normalized lowercase scheme, host, and effective port.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UrlOrigin {
    pub scheme: String,
    pub host: String,
    pub port: u16,
}

impl UrlOrigin {
    pub fn as_key(&self) -> String {
        format!("{}://{}:{}", self.scheme, self.host, self.port)
    }
}

/// Parses an `http://`, `https://`, `ws://`, or `wss://` URL origin strictly.
///
/// Stops authority scanning at `/`, `\`, `?`, or `#` (matching WHATWG URL
/// separators), strips userinfo, rejects control characters/whitespace/invalid
/// hostnames, and preserves bracketed IPv6 literals such as `[::1]`.
pub fn parse_origin(url: &str) -> Option<UrlOrigin> {
    let trimmed = url.trim();
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let (scheme, default_port, rest) = strip_supported_scheme(trimmed)?;
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or("");
    if authority.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return None;
    }
    let host_port = authority.rsplit('@').next().unwrap_or("");
    if host_port.is_empty() {
        return None;
    }

    let (host_raw, port) = if let Some(after_bracket) = host_port.strip_prefix('[') {
        let (inner, after) = after_bracket.split_once(']')?;
        let ip = inner.parse::<std::net::Ipv6Addr>().ok()?;
        let port = if after.is_empty() {
            default_port
        } else {
            let p_str = after.strip_prefix(':')?;
            p_str.parse::<u16>().ok()?
        };
        (format!("[{ip}]"), port)
    } else {
        let (h, port) = match host_port.split_once(':') {
            Some((h, p_str)) if !p_str.is_empty() => (h, p_str.parse::<u16>().ok()?),
            Some((h, _)) => (h, default_port),
            None => (host_port, default_port),
        };
        let normalized = h.trim_end_matches('.').to_ascii_lowercase();
        if let Some(ip) = crate::url::parse_ipv4_liberal(&normalized) {
            (ip.to_string(), port)
        } else {
            if !is_valid_hostname(&normalized) {
                return None;
            }
            (normalized, port)
        }
    };

    Some(UrlOrigin {
        scheme: scheme.to_string(),
        host: host_raw,
        port,
    })
}

fn strip_supported_scheme(input: &str) -> Option<(&'static str, u16, &str)> {
    let bytes = input.as_bytes();
    if bytes
        .get(..7)
        .is_some_and(|s| s.eq_ignore_ascii_case(b"http://"))
    {
        Some(("http", 80, &input[7..]))
    } else if bytes
        .get(..8)
        .is_some_and(|s| s.eq_ignore_ascii_case(b"https://"))
    {
        Some(("https", 443, &input[8..]))
    } else if bytes
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case(b"ws://"))
    {
        Some(("ws", 80, &input[5..]))
    } else if bytes
        .get(..6)
        .is_some_and(|s| s.eq_ignore_ascii_case(b"wss://"))
    {
        Some(("wss", 443, &input[6..]))
    } else {
        None
    }
}

fn is_valid_hostname(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return false;
        }
    }
    true
}

/// Extracts the normalized full origin key (`scheme://host:port`) for `http(s)` URLs.
pub fn origin_from_url(url: &str) -> Option<String> {
    let origin = parse_origin(url)?;
    if matches!(origin.scheme.as_str(), "http" | "https") {
        Some(origin.as_key())
    } else {
        None
    }
}

/// Extracts the lowercase host from an `http://` or `https://` URL.
///
/// Strips userinfo, port, path, query, and fragment, stops authority scanning
/// at backslashes, rejects invalid hostnames/control characters, and preserves
/// bracketed IPv6 literals such as `[::1]`.
pub fn host_from_url(url: &str) -> Option<String> {
    let origin = parse_origin(url)?;
    if matches!(origin.scheme.as_str(), "http" | "https") {
        Some(origin.host)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_filters_block_trackers_without_breaking_google_docs() {
        assert!(!STARTER_FILTERS_JSON.trim().is_empty());
        assert!(STARTER_FILTERS_JSON.starts_with('['));
        assert!(STARTER_FILTERS_JSON.ends_with(']'));

        for blocked in [
            "doubleclick",
            "googlesyndication",
            "googleadservices",
            "google-analytics",
            "googletagmanager",
            "ads-twitter",
            "tiktok",
            "scorecardresearch",
            "quantserve",
            "taboola",
            "outbrain",
            "criteo",
            "pubmatic",
            "rubiconproject",
            "adnxs",
            "hotjar",
            "mixpanel",
            "segment",
            "amplitude",
            "amazon-adsystem",
            "moatads",
            "zedo",
            "popads",
            "facebook",
        ] {
            assert!(
                STARTER_FILTERS_JSON.contains(blocked),
                "missing expected tracker host '{blocked}'"
            );
        }

        for allowed in ["googleapis.com", "gstatic.com", "googleusercontent.com"] {
            assert!(
                !STARTER_FILTERS_JSON.contains(allowed),
                "starter filters must not block '{allowed}'"
            );
        }
    }

    #[test]
    fn extracts_lowercase_hosts_and_rejects_non_http_urls() {
        assert_eq!(
            host_from_url("https://Example.COM/path?q=1#frag"),
            Some("example.com".to_string())
        );
        assert_eq!(
            host_from_url("http://docs.rs:8080/crate"),
            Some("docs.rs".to_string())
        );
        assert_eq!(
            host_from_url("https://user:pass@Sub.Domain.Org:443/"),
            Some("sub.domain.org".to_string())
        );
        assert_eq!(
            host_from_url("http://[::1]:8080/test"),
            Some("[::1]".to_string())
        );
        assert_eq!(
            host_from_url("http://[::0001]:8080/test"),
            Some("[::1]".to_string())
        );
        assert_eq!(
            origin_from_url("http://[::0001]:8080/test"),
            Some("http://[::1]:8080".to_string())
        );
        for non_canonical in [
            "http://127.1/a",
            "http://0x7f000001/a",
            "http://0177.0.0.1/a",
            "http://2130706433/a",
        ] {
            assert_eq!(host_from_url(non_canonical), Some("127.0.0.1".to_string()));
        }
        assert_eq!(
            host_from_url("http://[::ffff:7f00:1]/test"),
            Some("[::ffff:127.0.0.1]".to_string())
        );
        assert_eq!(
            host_from_url("https://[2001:DB8::1]/"),
            Some("[2001:db8::1]".to_string())
        );
        assert_eq!(host_from_url("http://evil.example bad/"), None);
        assert_eq!(
            host_from_url("http://evil.example\\@localhost/"),
            Some("evil.example".to_string())
        );
        assert_eq!(host_from_url("https://evil.example\t@localhost/"), None);
        assert_eq!(host_from_url("http://evil.example\n@localhost/"), None);
        assert_eq!(host_from_url("http://evil.example\r@localhost/"), None);
        assert_eq!(host_from_url("http://evil..example/"), None);
        assert_eq!(host_from_url("http://-bad.example/"), None);
        assert_eq!(host_from_url("http://[::1"), None);
        assert_eq!(host_from_url("about:blank"), None);
        assert_eq!(host_from_url("file:///tmp/index.html"), None);
        assert_eq!(host_from_url("data:text/html,hi"), None);
        assert_eq!(host_from_url(""), None);
        assert_eq!(host_from_url("https:///nohost"), None);
    }
}
