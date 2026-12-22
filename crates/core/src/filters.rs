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

/// Extracts the lowercase host from an `http://` or `https://` URL.
///
/// Strips userinfo, port, path, query, and fragment, and preserves bracketed
/// IPv6 literals such as `[::1]`. Returns `None` for non-HTTP(S) schemes and
/// empty or malformed authorities.
pub fn host_from_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let rest = if let Some(after) = trimmed
        .get(..7)
        .filter(|s| s.eq_ignore_ascii_case("http://"))
        .map(|_| &trimmed[7..])
    {
        after
    } else {
        trimmed
            .get(..8)
            .filter(|s| s.eq_ignore_ascii_case("https://"))
            .map(|_| &trimmed[8..])?
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    if host_port.is_empty() {
        return None;
    }

    let host = if host_port.starts_with('[') {
        let end = host_port.find(']')?;
        &host_port[..=end]
    } else {
        host_port.split(':').next().unwrap_or("")
    };

    if host.is_empty() || host == "[]" {
        None
    } else {
        Some(host.to_ascii_lowercase())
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
            host_from_url("https://[2001:DB8::1]/"),
            Some("[2001:db8::1]".to_string())
        );
        assert_eq!(host_from_url("http://[::1"), None);
        assert_eq!(host_from_url("about:blank"), None);
        assert_eq!(host_from_url("file:///tmp/index.html"), None);
        assert_eq!(host_from_url("data:text/html,hi"), None);
        assert_eq!(host_from_url(""), None);
        assert_eq!(host_from_url("https:///nohost"), None);
    }
}
