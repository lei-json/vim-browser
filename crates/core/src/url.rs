use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const TRACKING_PARAMS: &[&str] = &[
    "fbclid",
    "gclid",
    "gclsrc",
    "dclid",
    "msclkid",
    "mc_cid",
    "mc_eid",
    "yclid",
    "igshid",
    "mkt_tok",
    "oly_anon_id",
    "oly_enc_id",
    "rb_clickid",
    "vero_id",
    "_ga",
    "_gl",
];

pub fn resolve_input(raw: &str, search_template: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "about:blank".to_string();
    }

    if has_explicit_scheme(trimmed) {
        return trimmed.to_string();
    }

    if !trimmed.contains(char::is_whitespace) {
        if is_localhost_or_ip(trimmed) {
            return format!("http://{trimmed}");
        }
        if looks_like_domain(trimmed) {
            return format!("https://{trimmed}");
        }
    }

    let encoded = percent_encode(trimmed);
    if search_template.contains("{query}") {
        search_template.replace("{query}", &encoded)
    } else if search_template.contains("%s") {
        search_template.replace("%s", &encoded)
    } else {
        format!("{search_template}{encoded}")
    }
}

/// Strips known tracking query parameters from `http://` and `https://` URLs
/// while preserving parameter order, raw percent-encoding, and any `#fragment`.
pub fn strip_tracking_params(url: &str) -> String {
    if !is_http_scheme(url) {
        return url.to_string();
    }
    let (without_fragment, fragment) = match url.split_once('#') {
        Some((before, after)) => (before, Some(after)),
        None => (url, None),
    };
    let Some((base, query)) = without_fragment.split_once('?') else {
        return url.to_string();
    };

    let mut kept = Vec::new();
    let mut dropped = false;
    for pair in query.split('&') {
        let key = pair.split_once('=').map_or(pair, |(k, _)| k);
        if is_tracking_param(key) {
            dropped = true;
        } else {
            kept.push(pair);
        }
    }

    if !dropped {
        return url.to_string();
    }

    let mut out = String::with_capacity(url.len());
    out.push_str(base);
    if !kept.is_empty() {
        out.push('?');
        for (i, pair) in kept.iter().enumerate() {
            if i > 0 {
                out.push('&');
            }
            out.push_str(pair);
        }
    }
    if let Some(frag) = fragment {
        out.push('#');
        out.push_str(frag);
    }
    out
}

/// Upgrades `http://` URLs to `https://` except for localhost, `.local`, and
/// loopback, private, or link-local IP addresses.
pub fn upgrade_to_https(url: &str) -> String {
    let Some(rest) = url
        .as_bytes()
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case(b"http://"))
        .and_then(|_| url.get(7..))
    else {
        return url.to_string();
    };

    let authority_end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return url.to_string();
    }
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, hp)| hp);

    let host = if let Some(after_bracket) = host_port.strip_prefix('[') {
        let Some((inner, _)) = after_bracket.split_once(']') else {
            return url.to_string();
        };
        inner
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    };

    let host_trimmed = host.trim_end_matches('.');
    if host_trimmed.is_empty() || is_local_or_private_host(host_trimmed) {
        return url.to_string();
    }

    format!("https://{rest}")
}

/// Applies tracking-parameter stripping and HTTPS-only upgrade according to flags.
pub fn sanitize_navigation_url(url: &str, strip_tracking: bool, https_only: bool) -> String {
    let out = if strip_tracking {
        strip_tracking_params(url)
    } else {
        url.to_string()
    };
    if https_only {
        upgrade_to_https(&out)
    } else {
        out
    }
}

fn is_http_scheme(url: &str) -> bool {
    let bytes = url.as_bytes();
    bytes
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"http://"))
        || bytes
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"https://"))
}

fn is_tracking_param(key: &str) -> bool {
    if key
        .as_bytes()
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"utm_"))
    {
        return true;
    }
    TRACKING_PARAMS
        .iter()
        .any(|known| key.eq_ignore_ascii_case(known))
}

fn is_local_or_private_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") || lower.ends_with(".local") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => is_local_ipv4(ip),
        Ok(IpAddr::V6(ip)) => is_local_ipv6(ip),
        Err(_) => false,
    }
}

fn is_local_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    let is_cgnat = octets[0] == 100 && (64..=127).contains(&octets[1]);
    let is_this_net = octets[0] == 0;
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || is_this_net
        || is_cgnat
}

fn is_local_ipv6(ip: Ipv6Addr) -> bool {
    let seg0 = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || (seg0 & 0xffc0) == 0xfe80
        || (seg0 & 0xfe00) == 0xfc00
        || ip.to_ipv4_mapped().is_some_and(is_local_ipv4)
}

fn has_explicit_scheme(input: &str) -> bool {
    let lower = input.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("file://")
        || lower.starts_with("about:")
        || lower.starts_with("data:")
        || lower.starts_with("blob:")
        || lower.starts_with("view-source:")
}

fn is_localhost_or_ip(input: &str) -> bool {
    let host_port = input.split('/').next().unwrap_or(input);
    let host = if host_port.starts_with('[') {
        host_port
            .split(']')
            .next()
            .unwrap_or("")
            .trim_start_matches('[')
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    };
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<std::net::IpAddr>().is_ok()
}

fn looks_like_domain(input: &str) -> bool {
    let authority = input.split('/').next().unwrap_or(input);
    let host = authority.split(':').next().unwrap_or(authority);
    let Some((left, right)) = host.rsplit_once('.') else {
        return false;
    };
    !left.is_empty()
        && !right.is_empty()
        && right.len() >= 2
        && right.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(hex_upper(byte >> 4));
            out.push(hex_upper(byte & 0x0f));
        }
    }
    out
}

fn hex_upper(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'A' + (nibble - 10)) as char,
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEMPLATE: &str = "https://duckduckgo.com/?q={query}";

    #[test]
    fn resolves_urls_hosts_and_search_queries() {
        assert_eq!(resolve_input("", TEMPLATE), "about:blank");
        assert_eq!(resolve_input("  https://example.com ", TEMPLATE), "https://example.com");
        assert_eq!(resolve_input("about:blank", TEMPLATE), "about:blank");
        assert_eq!(resolve_input("localhost:8080/app", TEMPLATE), "http://localhost:8080/app");
        assert_eq!(resolve_input("127.0.0.1:3000", TEMPLATE), "http://127.0.0.1:3000");
        assert_eq!(resolve_input("example.com/docs", TEMPLATE), "https://example.com/docs");
        assert_eq!(
            resolve_input("rust webkitgtk 6", TEMPLATE),
            "https://duckduckgo.com/?q=rust%20webkitgtk%206"
        );
        assert_eq!(
            resolve_input("c++ & rust", "https://search.example/?q=%s"),
            "https://search.example/?q=c%2B%2B%20%26%20rust"
        );
    }

    #[test]
    fn strips_known_tracking_params_conservatively() {
        assert_eq!(
            strip_tracking_params(
                "https://example.com/post?id=42&utm_source=news&UTM_MEDIUM=email&fbclid=abc&gclid=def&_gl=1&ref=home&si=xyz&q=a%20b#top"
            ),
            "https://example.com/post?id=42&ref=home&si=xyz&q=a%20b#top"
        );
        assert_eq!(
            strip_tracking_params("https://example.com/post?utm_campaign=launch&mc_eid=123#sec"),
            "https://example.com/post#sec"
        );
        assert_eq!(
            strip_tracking_params("https://example.com/post?gclsrc=aw&dclid=1&msclkid=2&mc_cid=3&yclid=4&igshid=5&mkt_tok=6&oly_anon_id=7&oly_enc_id=8&rb_clickid=9&vero_id=10&_ga=11"),
            "https://example.com/post"
        );
        assert_eq!(
            strip_tracking_params("https://example.com/post?id=1&code=2&token=3&state=4"),
            "https://example.com/post?id=1&code=2&token=3&state=4"
        );
        assert_eq!(
            strip_tracking_params("https://example.com/post#frag?utm_source=x"),
            "https://example.com/post#frag?utm_source=x"
        );
        assert_eq!(
            strip_tracking_params("file:///tmp/a.html?utm_source=x"),
            "file:///tmp/a.html?utm_source=x"
        );
        assert_eq!(
            strip_tracking_params("about:blank?utm_source=x"),
            "about:blank?utm_source=x"
        );
        assert_eq!(
            strip_tracking_params("http://example.com/?utm_source=x"),
            "http://example.com/"
        );
    }

    #[test]
    fn upgrades_public_http_and_skips_local_hosts() {
        assert_eq!(
            upgrade_to_https("http://example.com/path?a=1#h"),
            "https://example.com/path?a=1#h"
        );
        assert_eq!(
            upgrade_to_https("HTTP://Example.COM:8080/a"),
            "https://Example.COM:8080/a"
        );
        assert_eq!(
            upgrade_to_https("https://example.com/a"),
            "https://example.com/a"
        );
        assert_eq!(
            upgrade_to_https("file:///tmp/index.html"),
            "file:///tmp/index.html"
        );
        for local in [
            "http://localhost/app",
            "http://localhost:3000/app",
            "http://user:pass@localhost:3000/app",
            "http://app.localhost/app",
            "http://printer.local/status",
            "http://127.0.0.1:8080/",
            "http://10.0.0.1/",
            "http://192.168.1.1/",
            "http://169.254.1.1/",
            "http://172.16.0.1/",
            "http://172.31.255.254/",
            "http://[::1]:8080/a",
            "http://[fe80::1]/a",
            "http://[fd00::1]/a",
        ] {
            assert_eq!(upgrade_to_https(local), local, "should skip {local}");
        }
        assert_eq!(
            upgrade_to_https("http://172.15.0.1/"),
            "https://172.15.0.1/"
        );
        assert_eq!(
            upgrade_to_https("http://172.32.0.1/"),
            "https://172.32.0.1/"
        );
    }

    #[test]
    fn sanitizes_navigation_url_respecting_flags() {
        let raw = "http://example.com/p?utm_source=x&id=7#top";
        assert_eq!(
            sanitize_navigation_url(raw, true, true),
            "https://example.com/p?id=7#top"
        );
        assert_eq!(
            sanitize_navigation_url(raw, true, false),
            "http://example.com/p?id=7#top"
        );
        assert_eq!(
            sanitize_navigation_url(raw, false, true),
            "https://example.com/p?utm_source=x&id=7#top"
        );
        assert_eq!(sanitize_navigation_url(raw, false, false), raw);
    }
}
