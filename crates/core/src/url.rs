use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::filters::parse_origin;

const TRACKING_PARAMS: &[&str] = &[
    "fbclid",
    "gclid",
    "gclsrc",
    "dclid",
    "msclkid",
    "mc_cid",
    "mc_eid",
    "yclid",
    "ysclid",
    "igshid",
    "igsh",
    "ttclid",
    "twclid",
    "li_fat_id",
    "wbraid",
    "gbraid",
    "srsltid",
    "rdt_cid",
    "epik",
    "ScCid",
    "_hsenc",
    "_hsmi",
    "mkt_tok",
    "oly_anon_id",
    "oly_enc_id",
    "pk_campaign",
    "pk_kwd",
    "pk_source",
    "pk_medium",
    "pk_content",
    "pk_cid",
    "pk_cpn",
    "pk_vid",
    "pk_abe",
    "pk_abv",
    "rb_clickid",
    "vero_id",
    "_ga",
    "_gl",
];

const TRACKING_PARAM_PREFIXES: &[&str] = &["utm_", "mtm_", "_ga_"];

pub fn default_search_bangs() -> BTreeMap<String, String> {
    [
        ("ddg", "https://duckduckgo.com/?q={query}"),
        ("g", "https://www.google.com/search?q={query}"),
        ("gh", "https://github.com/search?q={query}"),
        (
            "w",
            "https://en.wikipedia.org/wiki/Special:Search?search={query}",
        ),
        ("yt", "https://www.youtube.com/results?search_query={query}"),
        ("crates", "https://crates.io/search?q={query}"),
        ("mdn", "https://developer.mozilla.org/en-US/search?q={query}"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

pub fn is_valid_bang_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 32
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub const MAX_SEARCH_BANGS: usize = 256;
pub const MAX_SEARCH_TEMPLATE_LEN: usize = 2048;

pub fn is_safe_search_template(template: &str) -> bool {
    let trimmed = template.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_SEARCH_TEMPLATE_LEN
        || !is_http_scheme(trimmed)
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
        || trimmed.chars().any(char::is_whitespace)
        || parse_origin(trimmed).is_none()
    {
        return false;
    }
    let Some((_, rest)) = trimmed.split_once("://") else {
        return false;
    };
    let authority_end = rest.find(['/', '?', '#']);
    let authority = authority_end.map_or(rest, |idx| &rest[..idx]);
    if authority.contains('@') {
        return false;
    }
    // Require a path/query separator after authority so suffix appends cannot mutate host/port.
    authority_end.is_some()
}

fn expand_search_template(template: &str, query: &str) -> String {
    let encoded = percent_encode(query);
    if template.contains("{query}") {
        template.replace("{query}", &encoded)
    } else if template.contains("%s") {
        template.replace("%s", &encoded)
    } else {
        format!("{template}{encoded}")
    }
}

fn origin_root(url: &str) -> Option<String> {
    let origin = parse_origin(url)?;
    let is_default_port = matches!(
        (origin.scheme.as_str(), origin.port),
        ("http", 80) | ("https", 443)
    );
    if is_default_port {
        Some(format!("{}://{}/", origin.scheme, origin.host))
    } else {
        Some(format!("{}://{}:{}/", origin.scheme, origin.host, origin.port))
    }
}

pub fn resolve_input_with_bangs(
    raw: &str,
    search_template: &str,
    bangs: &BTreeMap<String, String>,
) -> String {
    let trimmed = raw.trim();
    if let Some(after_bang) = trimmed.strip_prefix('!') {
        let (raw_tag, query) = match after_bang.split_once(char::is_whitespace) {
            Some((tag, rest)) => (tag, rest.trim()),
            None => (after_bang, ""),
        };
        let tag = raw_tag.to_ascii_lowercase();
        if is_valid_bang_key(&tag)
            && let Some(template) = bangs.get(&tag)
            && is_safe_search_template(template)
        {
            let safe_tpl = template.trim();
            if query.is_empty() {
                return origin_root(safe_tpl)
                    .unwrap_or_else(|| expand_search_template(safe_tpl, ""));
            }
            return expand_search_template(safe_tpl, query);
        }
    }
    resolve_input(trimmed, search_template)
}

pub fn resolve_input(raw: &str, search_template: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "about:blank".to_string();
    }

    direct_url(trimmed).unwrap_or_else(|| expand_search_template(search_template, trimmed))
}

pub(crate) fn direct_url(trimmed: &str) -> Option<String> {
    if has_explicit_scheme(trimmed) {
        return Some(trimmed.to_string());
    }

    if !trimmed.contains(char::is_whitespace) {
        if is_localhost_or_ip(trimmed) {
            return Some(format!("http://{trimmed}"));
        }
        if looks_like_domain(trimmed) {
            return Some(format!("https://{trimmed}"));
        }
    }

    None
}

/// Strips known tracking query parameters from `http://` and `https://` URLs
/// while preserving parameter order, raw percent-encoding, and any `#fragment`.
pub fn strip_tracking_params(url: &str) -> String {
    let url = url.trim();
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

    let mut kept: Vec<(Option<char>, &str)> = Vec::new();
    let mut dropped = false;
    let mut delim: Option<char> = None;
    let mut start = 0usize;
    for (idx, ch) in query.char_indices() {
        if ch == '&' || ch == ';' {
            let pair = &query[start..idx];
            let key = pair.split_once('=').map_or(pair, |(k, _)| k);
            if is_tracking_param(key) {
                dropped = true;
            } else {
                kept.push((delim, pair));
            }
            delim = Some(ch);
            start = idx + 1;
        }
    }
    let last_pair = &query[start..];
    let last_key = last_pair.split_once('=').map_or(last_pair, |(k, _)| k);
    if is_tracking_param(last_key) {
        dropped = true;
    } else {
        kept.push((delim, last_pair));
    }

    if !dropped {
        return url.to_string();
    }

    let mut out = String::with_capacity(url.len());
    out.push_str(base);
    if !kept.is_empty() {
        out.push('?');
        for (i, (orig_delim, pair)) in kept.iter().enumerate() {
            if i > 0 {
                out.push(orig_delim.unwrap_or('&'));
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
    let url = url.trim();
    let Some(rest) = url
        .as_bytes()
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case(b"http://"))
        .and_then(|_| url.get(7..))
    else {
        return url.to_string();
    };

    if rest.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return url.to_string();
    }
    let authority_end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, hp)| hp);

    let (host, stripped_host_port) = if let Some(after_bracket) = host_port.strip_prefix('[') {
        let Some((inner, tail)) = after_bracket.split_once(']') else {
            return url.to_string();
        };
        let hp = if tail == ":80" {
            format!("[{inner}]")
        } else {
            host_port.to_string()
        };
        let ip_part = inner.split_once('%').map_or(inner, |(ip, _)| ip);
        (ip_part, hp)
    } else if let Some((h, port)) = host_port.rsplit_once(':') {
        let hp = if port == "80" {
            h.to_string()
        } else {
            host_port.to_string()
        };
        (h, hp)
    } else {
        (host_port, host_port.to_string())
    };

    let host_trimmed = host.trim_end_matches('.');
    if host_trimmed.is_empty() || is_local_or_private_host(host_trimmed) {
        return url.to_string();
    }

    let userinfo_len = authority.len() - host_port.len();
    format!(
        "https://{}{}{}",
        &authority[..userinfo_len],
        stripped_host_port,
        &rest[authority_end..]
    )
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
    let decoded = percent_decode_ascii(key);
    if TRACKING_PARAM_PREFIXES.iter().any(|prefix| {
        decoded
            .as_bytes()
            .get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(prefix.as_bytes()))
    }) {
        return true;
    }
    TRACKING_PARAMS
        .iter()
        .any(|known| decoded.eq_ignore_ascii_case(known))
}

fn percent_decode_ascii(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Parses standard dotted-quad as well as WHATWG non-canonical IPv4 forms
/// (decimal integer, `0x` hex, `0`-prefixed octal, and 1..=4-part shorthand).
pub fn parse_ipv4_liberal(host: &str) -> Option<Ipv4Addr> {
    let trimmed = host.trim_end_matches('.');
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let mut numbers = Vec::with_capacity(parts.len());
    for part in &parts {
        if part.is_empty() {
            return None;
        }
        let val = if let Some(hex) = part
            .strip_prefix("0x")
            .or_else(|| part.strip_prefix("0X"))
        {
            if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            u64::from_str_radix(hex, 16).ok()?
        } else if part.len() > 1 && part.starts_with('0') {
            if !part.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
                return None;
            }
            u64::from_str_radix(&part[1..], 8).ok()?
        } else {
            if !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse::<u64>().ok()?
        };
        numbers.push(val);
    }
    let last = *numbers.last()?;
    for &n in &numbers[..numbers.len() - 1] {
        if n > 255 {
            return None;
        }
    }
    let remaining_bits = 8 * (5 - numbers.len() as u32);
    if last >= (1u64 << remaining_bits) {
        return None;
    }
    let mut ipv4 = last;
    for (i, &n) in numbers[..numbers.len() - 1].iter().enumerate() {
        let shift = 8 * (3 - i as u32);
        ipv4 += n << shift;
    }
    Some(Ipv4Addr::from(ipv4 as u32))
}

fn is_local_or_private_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "localhost" | "home.arpa" | "lan" | "internal" | "onion"
    ) || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".home.arpa")
        || lower.ends_with(".lan")
        || lower.ends_with(".internal")
        || lower.ends_with(".onion")
    {
        return true;
    }
    if let Some(v4) = parse_ipv4_liberal(host) {
        return is_local_ipv4(v4);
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
    let segs = ip.segments();
    let seg0 = segs[0];
    let ipv4_compat = segs[..6] == [0; 6] && (segs[6] != 0 || segs[7] > 1);
    let ipv4_compat_local = ipv4_compat && {
        let [hi, lo] = [segs[6], segs[7]];
        let v4 = Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8);
        is_local_ipv4(v4)
    };
    ip.is_loopback()
        || ip.is_unspecified()
        || (seg0 & 0xffc0) == 0xfe80
        || (seg0 & 0xfe00) == 0xfc00
        || ip.to_ipv4_mapped().is_some_and(is_local_ipv4)
        || ipv4_compat_local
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
        || lower.starts_with("javascript:")
        || lower.starts_with("mailto:")
        || lower.starts_with("ftp://")
        || lower.starts_with("ws://")
        || lower.starts_with("wss://")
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
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    HEX[usize::from(nibble & 0x0f)] as char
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
        assert_eq!(
            strip_tracking_params("https://example.com/p?%75tm_source=enc&id=1;%66bclid=2;ok=3"),
            "https://example.com/p?id=1;ok=3"
        );
        assert_eq!(
            strip_tracking_params("https://example.com/p?%55TM_CAMPAIGN=cap&keep=1;fbclid=9"),
            "https://example.com/p?keep=1"
        );
        assert_eq!(
            strip_tracking_params("https://example.com/p?id=1;utm_campaign=x;k=2"),
            "https://example.com/p?id=1;k=2"
        );
        assert_eq!(
            strip_tracking_params(
                "https://example.com/p?id=1&igsh=a&ttclid=b&twclid=c&li_fat_id=d&wbraid=e&gbraid=f&srsltid=g&rdt_cid=h&epik=i&ScCid=j&_hsenc=k&_hsmi=l&ysclid=m&mtm_source=n&pk_campaign=o&pk_kwd=q&_ga_XYZ=p&mtm=keep&pk=keep&pk_id=42&pk_key=abc&pk_token=tok&_gap=keep"
            ),
            "https://example.com/p?id=1&mtm=keep&pk=keep&pk_id=42&pk_key=abc&pk_token=tok&_gap=keep"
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
            "http://[::0001]:8080/a",
            "http://[::ffff:127.0.0.1]:8080/a",
            "http://[::ffff:7f00:1]:8080/a",
            "http://2130706433/",
            "http://0x7f000001/",
            "http://127.1/",
            "http://0177.0.0.1/",
            "http://[fe80::1]/a",
            "http://[fe80::1%25eth0]/a",
            "http://[::127.0.0.1]/a",
            "http://[fd00::1]/a",
            "http://example.com/\x01bad",
        ] {
            assert_eq!(upgrade_to_https(local), local, "should skip {local}");
        }
        assert_eq!(parse_ipv4_liberal("0x01754a90"), Some(Ipv4Addr::new(1, 117, 74, 144)));
        assert_eq!(parse_ipv4_liberal("24464016"), Some(Ipv4Addr::new(1, 117, 74, 144)));
        assert_eq!(parse_ipv4_liberal("01.0165.0112.0220"), Some(Ipv4Addr::new(1, 117, 74, 144)));
        assert_eq!(parse_ipv4_liberal("127.1"), Some(Ipv4Addr::new(127, 0, 0, 1)));
        assert_eq!(parse_ipv4_liberal("0x7f000001"), Some(Ipv4Addr::new(127, 0, 0, 1)));
        assert_eq!(parse_ipv4_liberal("2130706433"), Some(Ipv4Addr::new(127, 0, 0, 1)));
        assert_eq!(parse_ipv4_liberal("example.com"), None);
        assert_eq!(
            upgrade_to_https("http://172.15.0.1/"),
            "https://172.15.0.1/"
        );
        assert_eq!(
            upgrade_to_https("http://172.32.0.1/"),
            "https://172.32.0.1/"
        );
        assert_eq!(
            upgrade_to_https("http://evil.example\\@localhost/"),
            "https://evil.example\\@localhost/"
        );
        assert_eq!(
            upgrade_to_https("  http://example.com:80/path?a=1  "),
            "https://example.com/path?a=1"
        );
        assert_eq!(
            upgrade_to_https("http://user:pass@example.com:80/path"),
            "https://user:pass@example.com/path"
        );
        assert_eq!(
            upgrade_to_https("http://[2001:db8::1]:80/path"),
            "https://[2001:db8::1]/path"
        );
        for private_tld in [
            "http://router.home.arpa/",
            "http://nas.lan/",
            "http://api.internal/",
            "http://example.onion/",
        ] {
            assert_eq!(
                upgrade_to_https(private_tld),
                private_tld,
                "should skip {private_tld}"
            );
        }
        assert_eq!(
            strip_tracking_params("  https://example.com/p?utm_source=x&id=1  "),
            "https://example.com/p?id=1"
        );
    }

    #[test]
    fn resolves_search_bangs_and_rejects_unsafe_templates_and_keys() {
        let bangs = default_search_bangs();
        assert_eq!(bangs.len(), 7);
        assert_eq!(
            resolve_input_with_bangs("!g rust webkitgtk", TEMPLATE, &bangs),
            "https://www.google.com/search?q=rust%20webkitgtk"
        );
        assert_eq!(
            resolve_input_with_bangs("!GH tokio", TEMPLATE, &bangs),
            "https://github.com/search?q=tokio"
        );
        assert_eq!(
            resolve_input_with_bangs("!w rust programming", TEMPLATE, &bangs),
            "https://en.wikipedia.org/wiki/Special:Search?search=rust%20programming"
        );
        assert_eq!(
            resolve_input_with_bangs("!ddg c++ & rust", TEMPLATE, &bangs),
            "https://duckduckgo.com/?q=c%2B%2B%20%26%20rust"
        );
        assert_eq!(
            resolve_input_with_bangs("!yt lofi", TEMPLATE, &bangs),
            "https://www.youtube.com/results?search_query=lofi"
        );
        assert_eq!(
            resolve_input_with_bangs("!crates mlua", TEMPLATE, &bangs),
            "https://crates.io/search?q=mlua"
        );
        assert_eq!(
            resolve_input_with_bangs("!mdn fetch api", TEMPLATE, &bangs),
            "https://developer.mozilla.org/en-US/search?q=fetch%20api"
        );
        assert_eq!(
            resolve_input_with_bangs("  !gh  ", TEMPLATE, &bangs),
            "https://github.com/"
        );
        assert_eq!(
            resolve_input_with_bangs("!nope foo", TEMPLATE, &bangs),
            "https://duckduckgo.com/?q=%21nope%20foo"
        );
        assert_eq!(
            resolve_input_with_bangs("!", TEMPLATE, &bangs),
            "https://duckduckgo.com/?q=%21"
        );
        assert_eq!(
            resolve_input_with_bangs("! foo", TEMPLATE, &bangs),
            "https://duckduckgo.com/?q=%21%20foo"
        );
        assert_eq!(
            resolve_input_with_bangs("https://example.com", TEMPLATE, &bangs),
            "https://example.com"
        );

        let mut custom = BTreeMap::new();
        custom.insert("local".to_string(), "http://localhost:8080/search?q=%s".to_string());
        custom.insert("js".to_string(), "javascript:alert({query})".to_string());
        custom.insert("file".to_string(), "file:///etc/passwd?{query}".to_string());
        custom.insert("data".to_string(), "data:text/html,{query}".to_string());
        assert_eq!(
            resolve_input_with_bangs("!local", TEMPLATE, &custom),
            "http://localhost:8080/"
        );
        assert_eq!(
            resolve_input_with_bangs("!local hi", TEMPLATE, &custom),
            "http://localhost:8080/search?q=hi"
        );
        for unsafe_input in ["!js x", "!file x", "!data x"] {
            assert!(
                resolve_input_with_bangs(unsafe_input, TEMPLATE, &custom)
                    .starts_with("https://duckduckgo.com/?q="),
                "unsafe bang should fall back: {unsafe_input}"
            );
        }

        assert!(is_valid_bang_key("gh"));
        assert!(is_valid_bang_key("docs_v2-1"));
        assert!(is_valid_bang_key("GH"));
        assert!(!is_valid_bang_key(""));
        assert!(!is_valid_bang_key(&"a".repeat(33)));
        assert!(!is_valid_bang_key("a b"));
        assert!(!is_valid_bang_key("a/b"));
        assert!(!is_valid_bang_key("!gh"));

        assert!(is_safe_search_template("https://example.com/s?q={query}"));
        assert!(is_safe_search_template("HTTP://localhost:3000/?q=%s"));
        assert!(is_safe_search_template("  https://example.com/?q={query}  "));
        assert!(!is_safe_search_template("javascript:alert(1)"));
        assert!(!is_safe_search_template("file:///tmp/x"));
        assert!(!is_safe_search_template("data:text/html,hi"));
        assert!(!is_safe_search_template("https://"));
        assert!(!is_safe_search_template("https:///search?q={query}"));
        assert!(!is_safe_search_template("https://example.com/s?q=bad space"));
        assert!(!is_safe_search_template("https://example.com/\x01bad"));
        assert!(!is_safe_search_template("https://example.com"));
        assert!(!is_safe_search_template("https://example.com:8080"));
        assert!(!is_safe_search_template("https://github.com@evil.example/s?q={query}"));
        assert!(!is_safe_search_template(&format!(
            "https://example.com/s?q={}",
            "a".repeat(MAX_SEARCH_TEMPLATE_LEN)
        )));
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
