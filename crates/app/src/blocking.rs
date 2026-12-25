use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Instant, UNIX_EPOCH};

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use browser_core::{
    HistoryStore, STARTER_FILTERS_JSON, XdgPaths, current_euid, ensure_private_dir,
    is_trusted_unix_dir_mode, is_trusted_unix_mode, parse_ipv4_liberal, parse_origin,
};
use gtk4::{gio, glib};
use webkit6::{UserContentFilter, UserContentFilterStore, UserContentManager, WebContext};

type FilterReadyListener = Rc<dyn Fn()>;
type ManifestMap = HashMap<String, (u64, String)>;

const MANIFEST_FILENAME: &str = "manifest.tsv";
const ADBLOCK_EXT_LIB: &str = "libbrowser_adblock.so";
const ADBLOCK_CACHE_DATA_FILENAME: &str = "engine.dat";
const ADBLOCK_CACHE_STAMP_FILENAME: &str = "engine.stamp";
const THREAT_CACHE_DATA_FILENAME: &str = "threat-engine.dat";
const THREAT_CACHE_STAMP_FILENAME: &str = "threat-engine.stamp";
const RESOURCES_FILENAME: &str = "resources.json";
const RESOURCES_URL: &str = "https://raw.githubusercontent.com/brave/adblock-resources/f86113be156df2728634820d8b53fbda6d7da84f/dist/resources.json";
const PINNED_RESOURCES_SHA256: &str =
    "c7e90e504479d8769778798ac7dec4fd6c386956271ed7ce14355daff7ffab6a";
const THREAT_FILTER_FILENAMES: &[&str] = &[
    "phishing-filter.txt",
    "urlhaus-domains.txt",
    "ublock-badware.txt",
];
const ADBLOCK_CONFIG_FILENAME: &str = "adblock_config.json";
const THREAT_WS_CHUNK_SIZE: usize = 40_000;
const SKIP_HOSTS: &[&str] = &[
    "localhost",
    "localhost.localdomain",
    "local",
    "localdomain",
    "broadcasthost",
    "ip6-localhost",
    "ip6-loopback",
];
const FILTER_MAX_BYTES: u64 = 20_971_520;
static TMP_FILE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

struct FilterSourceSpec {
    filename: &'static str,
    url: &'static str,
    hosts_list: bool,
}

const FILTER_SOURCES: &[FilterSourceSpec] = &[
    FilterSourceSpec {
        filename: "easylist-raw.txt",
        url: "https://easylist.to/easylist/easylist.txt",
        hosts_list: false,
    },
    FilterSourceSpec {
        filename: "easyprivacy-raw.txt",
        url: "https://easylist.to/easylist/easyprivacy.txt",
        hosts_list: false,
    },
    FilterSourceSpec {
        filename: "peterlowe-raw.txt",
        url: "https://pgl.yoyo.org/adservers/serverlist.php?hostformat=adblockplus&showintro=0&mimetype=plaintext",
        hosts_list: false,
    },
    FilterSourceSpec {
        filename: "ublock-filters.txt",
        url: "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters.txt",
        hosts_list: false,
    },
    FilterSourceSpec {
        filename: "ublock-privacy.txt",
        url: "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/privacy.txt",
        hosts_list: false,
    },
    FilterSourceSpec {
        filename: "ublock-badware.txt",
        url: "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/badware.txt",
        hosts_list: false,
    },
    FilterSourceSpec {
        filename: "ublock-quick-fixes.txt",
        url: "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/quick-fixes.txt",
        hosts_list: false,
    },
    FilterSourceSpec {
        filename: "ublock-unbreak.txt",
        url: "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/unbreak.txt",
        hosts_list: false,
    },
    FilterSourceSpec {
        filename: "phishing-filter.txt",
        url: "https://malware-filter.gitlab.io/malware-filter/phishing-filter-ag.txt",
        hosts_list: false,
    },
    FilterSourceSpec {
        filename: "urlhaus-domains.txt",
        url: "https://malware-filter.gitlab.io/malware-filter/urlhaus-filter-domains-online.txt",
        hosts_list: true,
    },
];

pub struct FilterUpdateReport {
    pub updated: usize,
    pub total: usize,
    pub errors: Vec<String>,
}

fn read_regular_file_capped(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > max_bytes {
        return None;
    }
    let mut buf = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > max_bytes {
        return None;
    }
    Some(buf)
}

fn fetch_https_bytes(url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    use std::process::Stdio;
    let max_bytes_str = max_bytes.to_string();
    let mut child = std::process::Command::new("curl")
        .args([
            "-q",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "10",
            "-fsL",
            "--max-time",
            "30",
            "--max-filesize",
            &max_bytes_str,
            "--",
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("failed to run curl ({err})"))?;
    let mut buf = Vec::new();
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("curl stdout unavailable".to_string());
    };
    let read_res = stdout.take(max_bytes + 1).read_to_end(&mut buf);
    let status = child
        .wait()
        .map_err(|err| format!("failed waiting for curl ({err})"))?;
    if buf.len() as u64 > max_bytes {
        return Err("response exceeded maximum size".to_string());
    }
    if !status.success() {
        return Err(format!("curl exited with {status}"));
    }
    read_res.map_err(|err| format!("failed reading curl output ({err})"))?;
    Ok(buf)
}

enum ResourceUpdate {
    Updated,
    UpToDate,
    Failed(String),
}

pub fn filters_due(cache: &Path) -> bool {
    let age = fs::symlink_metadata(cache.join("last-filter-update"))
        .ok()
        .filter(|m| m.is_file())
        .and_then(|m| m.modified().ok())
        .and_then(|time| time.elapsed().ok());
    age.is_none_or(|elapsed| elapsed.as_secs() >= 24 * 3600)
}

/// Downloads official HTTPS-only ABP/uBlock/malware filter lists using `curl`,
/// validates each response before atomically replacing existing files (`0600`),
/// and rebuilds the serialized adblock engine cache.
pub fn update_filter_lists(filters_dir: &Path, cache_dir: &Path) -> FilterUpdateReport {
    let _ = ensure_private_dir(filters_dir);
    let _ = ensure_private_dir(cache_dir);

    let mut updated = 0usize;
    let mut errors = Vec::new();
    for source in FILTER_SOURCES {
        let filename = source.filename;
        match fetch_https_bytes(source.url, FILTER_MAX_BYTES) {
            Ok(raw) => {
                let bytes = if source.hosts_list {
                    let Some(converted) = convert_hosts_list_to_abp(&raw) else {
                        errors.push(format!("{filename}: invalid domain blocklist"));
                        continue;
                    };
                    converted
                } else if looks_like_filter_list(&raw) {
                    raw
                } else {
                    errors.push(format!("{filename}: invalid filter content"));
                    continue;
                };
                let dest = filters_dir.join(filename);
                if let Err(err) = write_bytes_atomic(&dest, &bytes) {
                    errors.push(format!("{filename}: write failed ({err})"));
                    continue;
                }
                updated += 1;
            }
            Err(err) => {
                errors.push(format!("{filename}: {err}"));
            }
        }
    }

    match update_resources_bundle(filters_dir) {
        ResourceUpdate::Updated => updated += 1,
        ResourceUpdate::UpToDate => {}
        ResourceUpdate::Failed(err) => errors.push(err),
    }

    if updated > 0 {
        refresh_adblock_engine_cache(filters_dir, cache_dir, false);
    }
    if errors.is_empty() {
        let _ = write_bytes_atomic(&cache_dir.join("last-filter-update"), b"");
    }
    FilterUpdateReport {
        updated,
        total: FILTER_SOURCES.len() + 1,
        errors,
    }
}

fn update_resources_bundle(filters_dir: &Path) -> ResourceUpdate {
    let dest = filters_dir.join(RESOURCES_FILENAME);
    if let Some(existing) = read_regular_file_capped(&dest, FILTER_MAX_BYTES)
        && looks_like_resources_json(&existing)
    {
        return ResourceUpdate::UpToDate;
    }
    match fetch_https_bytes(RESOURCES_URL, FILTER_MAX_BYTES) {
        Ok(bytes) => {
            if !looks_like_resources_json(&bytes) {
                return ResourceUpdate::Failed(format!(
                    "{RESOURCES_FILENAME}: invalid resource bundle"
                ));
            }
            if let Err(err) = write_bytes_atomic(&dest, &bytes) {
                return ResourceUpdate::Failed(format!("{RESOURCES_FILENAME}: write failed ({err})"));
            }
            ResourceUpdate::Updated
        }
        Err(err) => ResourceUpdate::Failed(format!("{RESOURCES_FILENAME}: {err}")),
    }
}

fn looks_like_resources_json(bytes: &[u8]) -> bool {
    if sha256_hex(bytes) != PINNED_RESOURCES_SHA256 {
        return false;
    }
    serde_json::from_slice::<Vec<adblock::resources::Resource>>(bytes)
        .is_ok_and(|resources| resources.len() >= 10)
}

fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity((data.len() + 9 + 63) & !63);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{word:08x}"));
    }
    out
}

fn convert_hosts_list_to_abp(bytes: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut out = String::from("! Converted from domain blocklist\n");
    let mut count = 0usize;
    for raw in text.lines() {
        let line = raw.trim().trim_end_matches('.').to_ascii_lowercase();
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        if !is_safe_threat_host(&line) {
            continue;
        }
        out.push_str("||");
        out.push_str(&line);
        out.push_str("^$all\n");
        count += 1;
    }
    if count >= 50 {
        Some(out.into_bytes())
    } else {
        None
    }
}

fn is_safe_threat_host(raw: &str) -> bool {
    if raw.is_empty()
        || raw.len() > 253
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b':')
    {
        return false;
    }
    if SKIP_HOSTS.contains(&raw) || raw.ends_with(".localhost") || raw.ends_with(".local") {
        return false;
    }
    if let Some(ip) = parse_ipv4_liberal(raw) {
        return !ip.is_loopback()
            && !ip.is_private()
            && !ip.is_unspecified()
            && !ip.is_link_local()
            && !ip.is_broadcast();
    }
    if let Ok(ip) = raw.parse::<std::net::Ipv6Addr>() {
        if let Some(v4) = ip.to_ipv4_mapped() {
            return !v4.is_loopback()
                && !v4.is_private()
                && !v4.is_unspecified()
                && !v4.is_link_local();
        }
        let seg0 = ip.segments()[0];
        let is_ula = (seg0 & 0xfe00) == 0xfc00;
        let is_link_local = (seg0 & 0xffc0) == 0xfe80;
        return !ip.is_loopback() && !ip.is_unspecified() && !is_ula && !is_link_local;
    }
    // Reject single-label hosts/TLDs (e.g. `com`, `org`) so threat rules cannot brick browsing.
    let labels: Vec<&str> = raw.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let Some(tld) = labels.last() else {
        return false;
    };
    if tld.len() < 2 || !tld.bytes().any(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    labels.iter().all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn looks_like_filter_list(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let head = text.get(..text.len().min(1024)).unwrap_or(text).to_ascii_lowercase();
    if head.contains("<!doctype html") || head.contains("<html") {
        return false;
    }
    let mut lines = 0usize;
    let mut rule_lines = 0usize;
    for line in text.lines() {
        lines += 1;
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('!') || trimmed.starts_with('[') {
            continue;
        }
        if trimmed.starts_with("||")
            || trimmed.contains("##")
            || trimmed.contains("#?#")
            || (trimmed.starts_with('/') && trimmed.len() > 2 && trimmed[1..].contains('/'))
        {
            rule_lines += 1;
        }
        if lines >= 100 && rule_lines >= 10 {
            return true;
        }
    }
    lines >= 100 && rule_lines >= 10
}

fn push_threat_host(out: &mut Vec<String>, host: &str) {
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        out.push(ip.to_string());
        let segs = ip.to_ipv6_mapped().segments();
        out.push(format!("[::ffff:{:x}:{:x}]", segs[6], segs[7]));
    } else if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
        if let Some(v4) = ip.to_ipv4_mapped() {
            out.push(v4.to_string());
            let segs = v4.to_ipv6_mapped().segments();
            out.push(format!("[::ffff:{:x}:{:x}]", segs[6], segs[7]));
        } else {
            out.push(format!("[{ip}]"));
        }
    } else {
        out.push(host.to_string());
    }
}

fn build_threat_ws_specs(filters_dir: &Path) -> Vec<FilterSpec> {
    let files: Vec<PathBuf> = THREAT_FILTER_FILENAMES
        .iter()
        .map(|name| filters_dir.join(name))
        .filter(|path| path.is_file())
        .collect();
    if files.is_empty() {
        return Vec::new();
    }
    // Hash into a single token because manifest.tsv uses `\t` and `\n` delimiters.
    let stamp = fnv1a_64_hex(stamp_for_files(&files).as_bytes());
    let mut blocks: Vec<(String, Vec<String>, bool)> = Vec::new();
    let mut block_badfilters: HashSet<(String, Vec<String>)> = HashSet::new();
    let mut exceptions: Vec<(String, Vec<String>)> = Vec::new();
    let mut exc_badfilters: HashSet<(String, Vec<String>)> = HashSet::new();
    for path in &files {
        let Some(raw_bytes) = read_regular_file_capped(path, FILTER_MAX_BYTES) else {
            continue;
        };
        let Ok(content) = std::str::from_utf8(&raw_bytes) else {
            continue;
        };
        for raw in content.lines() {
            let line = raw.trim();
            let (is_exception, body) = if let Some(rest) = line.strip_prefix("@@||") {
                (true, rest)
            } else if let Some(rest) = line.strip_prefix("||") {
                (false, rest)
            } else {
                continue;
            };
            let Some((host_raw, opts)) = body.split_once('^') else {
                continue;
            };
            let opts_lower = opts.to_ascii_lowercase();
            let mut is_badfilter = false;
            let mut is_important = false;
            let mut norm_opts: Vec<String> = Vec::new();
            // Skip scoped allow/third-party-only rules; keep empty, $all, $doc, $document, $websocket, $important, $badfilter.
            if !opts_lower.is_empty() {
                let Some(opt_str) = opts_lower.strip_prefix('$') else {
                    continue;
                };
                let mut ok = true;
                for o in opt_str.split(',').map(str::trim) {
                    match o {
                        "badfilter" => is_badfilter = true,
                        "important" => {
                            is_important = true;
                            norm_opts.push("important".to_string());
                        }
                        "all" | "doc" | "document" | "websocket" => {
                            let canonical = if o == "doc" { "document" } else { o };
                            norm_opts.push(canonical.to_string());
                        }
                        _ => ok = false,
                    }
                }
                if !ok {
                    continue;
                }
            }
            norm_opts.sort();
            norm_opts.dedup();
            let host = host_raw.trim().trim_end_matches('.').to_ascii_lowercase();
            if !is_safe_threat_host(&host) {
                continue;
            }
            let mut forms = Vec::with_capacity(2);
            push_threat_host(&mut forms, &host);
            for form in forms {
                if is_exception {
                    if is_badfilter {
                        exc_badfilters.insert((form, norm_opts.clone()));
                    } else {
                        exceptions.push((form, norm_opts.clone()));
                    }
                } else if is_badfilter {
                    block_badfilters.insert((form, norm_opts.clone()));
                } else {
                    blocks.push((form, norm_opts.clone(), is_important));
                }
            }
        }
    }
    let excluded_hosts: HashSet<String> = exceptions
        .into_iter()
        .filter(|entry| !exc_badfilters.contains(entry))
        .map(|(h, _)| h)
        .collect();
    let mut domains = std::collections::BTreeSet::new();
    for (host, opts, is_important) in blocks {
        if block_badfilters.contains(&(host.clone(), opts)) {
            continue;
        }
        if !is_important && excluded_hosts.contains(&host) {
            continue;
        }
        domains.insert(host);
    }
    if domains.is_empty() {
        return Vec::new();
    }
    let all_domains: Vec<String> = domains.into_iter().collect();
    let mut specs = Vec::new();
    for (idx, chunk) in all_domains.chunks(THREAT_WS_CHUNK_SIZE).enumerate() {
        let rules: Vec<serde_json::Value> = chunk
            .iter()
            .map(|domain| {
                let escaped = domain
                    .replace('.', "\\.")
                    .replace('[', "\\[")
                    .replace(']', "\\]");
                let pattern = if domain.starts_with('[') {
                    format!("^wss?://{escaped}[:/]")
                } else {
                    format!("^wss?://([^/]+\\.)?{escaped}\\.?[:/]")
                };
                serde_json::json!({
                    "trigger": { "url-filter": pattern },
                    "action": { "type": "block" }
                })
            })
            .collect();
        let Ok(json) = serde_json::to_vec(&rules) else {
            continue;
        };
        let len = json.len() as u64;
        specs.push(FilterSpec {
            id: format!("threat-ws-{}", idx + 1),
            len,
            stamp: format!("{stamp}#ws-{}", idx + 1),
            source: FilterSource::Owned(json),
            is_threat: true,
        });
    }
    specs
}

enum FilterSource {
    Static(&'static [u8]),
    File(PathBuf),
    Owned(Vec<u8>),
}

struct FilterSpec {
    id: String,
    len: u64,
    stamp: String,
    source: FilterSource,
    is_threat: bool,
}

/// Compiles and caches Safari/WebKit content blocker rule lists.
///
/// The built-in starter list is always managed under `"starter"`. Any
/// `*.json` file in `paths.filters_dir` is managed under `"user-<stem>"`.
/// Compiled filter metadata is tracked atomically in `<filter_store_dir>/manifest.tsv`
/// so warm launches call `store.load(...)` without reading or recompiling unchanged JSON.
/// Callers must not hold a `RefCell` borrow of `BrowserState` when calling
/// `apply_to_ucm`, because WebKit may dispatch signals synchronously.
fn prune_stale_ids<F>(
    store: &UserContentFilterStore,
    manifest_path: &Path,
    manifest: &mut ManifestMap,
    mut is_stale: F,
) where
    F: FnMut(&str) -> bool,
{
    let stale: Vec<String> = manifest
        .keys()
        .filter(|id| is_stale(id))
        .cloned()
        .collect();
    if stale.is_empty() {
        return;
    }
    for id in &stale {
        manifest.remove(id);
        store.remove(id, None::<&gio::Cancellable>, |_| {});
    }
    let _ = save_manifest_atomic(manifest_path, manifest);
}

struct PendingThreatBatch {
    seq: u64,
    remaining: usize,
    expected: usize,
    failed: bool,
    active_ids: HashSet<String>,
    staged: Vec<UserContentFilter>,
    manifest_entries: Vec<(String, u64, String)>,
}

pub struct FilterManager {
    cookie_filter: Option<UserContentFilter>,
    store: UserContentFilterStore,
    manifest_path: PathBuf,
    manifest: RefCell<ManifestMap>,
    profile: bool,
    generation: Cell<u64>,
    extension_active: Cell<bool>,
    threat_batch_seq: Cell<u64>,
    compiled: RefCell<Vec<UserContentFilter>>,
    threat_compiled: RefCell<Vec<UserContentFilter>>,
    threat_batch: RefCell<Option<PendingThreatBatch>>,
    listeners: RefCell<Vec<(u64, FilterReadyListener)>>,
    next_listener_id: Cell<u64>,
}

impl FilterManager {
    pub fn new(paths: &XdgPaths, hosts: &[String]) -> Result<Rc<Self>, glib::Error> {
        let _ = ensure_private_dir(&paths.filter_store_dir);
        let store_path = paths.filter_store_dir.to_string_lossy().into_owned();
        let store = UserContentFilterStore::new(&store_path);
        let cookie_filter = if hosts.is_empty() {
            None
        } else {
            let mut rules = Vec::with_capacity(hosts.len());
            for host in hosts {
                if parse_origin(&format!("https://{host}/")).is_none() {
                    return Err(glib::Error::new(
                        gio::IOErrorEnum::InvalidData,
                        &format!("Invalid cookie_block_hosts entry: {host}"),
                    ));
                }
                rules.push(serde_json::json!({
                    "trigger": {"url-filter": format!(r"^https?://{}\.?[:/]", host.replace('.', r"\."))},
                    "action": {"type": "block-cookies"},
                }));
            }
            let bytes = serde_json::to_vec(&rules).map_err(|err| {
                glib::Error::new(
                    gio::IOErrorEnum::InvalidData,
                    &format!("Failed to serialize cookie rules: {err}"),
                )
            })?;
            let source = glib::Bytes::from_owned(bytes);
            Some(glib::MainContext::default().block_on(store.save_future("cookie-policy", &source))?)
        };
        let manifest_path = paths.filter_store_dir.join(MANIFEST_FILENAME);
        let profile = env::var("BROWSER_PROFILE").is_ok_and(|v| v == "1");

        let mut manifest = load_manifest(&manifest_path);
        let mut specs = discover_filters(paths);
        specs.extend(build_threat_ws_specs(&paths.filters_dir));
        let active_ids: HashSet<String> = specs.iter().map(|s| s.id.clone()).collect();
        prune_stale_ids(&store, &manifest_path, &mut manifest, |id| {
            !active_ids.contains(id)
        });

        let manager = Rc::new(Self {
            cookie_filter,
            store,
            manifest_path,
            manifest: RefCell::new(manifest),
            profile,
            generation: Cell::new(0),
            extension_active: Cell::new(true),
            threat_batch_seq: Cell::new(0),
            compiled: RefCell::new(Vec::new()),
            threat_compiled: RefCell::new(Vec::new()),
            threat_batch: RefCell::new(None),
            listeners: RefCell::new(Vec::new()),
            next_listener_id: Cell::new(1),
        });

        let init_threat_seq = manager.threat_batch_seq.get();
        for spec in specs {
            let cache_hit = manager
                .manifest
                .borrow()
                .get(&spec.id)
                .is_some_and(|(len, stamp)| *len == spec.len && stamp == &spec.stamp);
            let threat_seq = spec.is_threat.then_some(init_threat_seq);
            if cache_hit {
                manager.load_cached_filter(spec, threat_seq);
            } else {
                manager.compile_filter_from_source(spec, None, threat_seq);
            }
        }

        Ok(manager)
    }

    pub fn reload_threat_ws_filters(self: &Rc<Self>, filters_dir: &Path) {
        let next_seq = self.threat_batch_seq.get().wrapping_add(1);
        self.threat_batch_seq.set(next_seq);
        let specs = build_threat_ws_specs(filters_dir);
        let active_ids: HashSet<String> = specs.iter().map(|s| s.id.clone()).collect();
        if specs.is_empty() {
            self.threat_batch.borrow_mut().take();
            self.threat_compiled.borrow_mut().clear();
            self.prune_stale_threat_ids(&active_ids);
            self.bump_and_notify();
            return;
        }
        *self.threat_batch.borrow_mut() = Some(PendingThreatBatch {
            seq: next_seq,
            remaining: specs.len(),
            expected: specs.len(),
            failed: false,
            active_ids,
            staged: Vec::with_capacity(specs.len()),
            manifest_entries: Vec::with_capacity(specs.len()),
        });
        for spec in specs {
            self.compile_filter_from_source(spec, Some(next_seq), Some(next_seq));
        }
    }

    pub fn add_listener<F>(&self, callback: F) -> u64
    where
        F: Fn() + 'static,
    {
        let id = self.next_listener_id.get();
        self.next_listener_id.set(id + 1);
        self.listeners.borrow_mut().push((id, Rc::new(callback)));
        id
    }

    pub fn remove_listener(&self, id: u64) {
        self.listeners
            .borrow_mut()
            .retain(|(entry_id, _)| *entry_id != id);
    }

    pub fn apply_to_ucm(&self, ucm: &UserContentManager, enabled: bool) {
        ucm.remove_all_filters();
        if let Some(filter) = &self.cookie_filter {
            ucm.add_filter(filter);
        }
        let threat = self.threat_compiled.borrow().clone();
        for filter in &threat {
            ucm.add_filter(filter);
        }
        if !enabled {
            return;
        }
        let filters = self.compiled.borrow().clone();
        for filter in &filters {
            ucm.add_filter(filter);
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation.get()
    }

    pub fn set_extension_active(&self, active: bool) {
        self.extension_active.set(active);
    }

    pub fn extension_active(&self) -> bool {
        self.extension_active.get()
    }

    fn load_cached_filter(self: &Rc<Self>, spec: FilterSpec, threat_seq: Option<u64>) {
        let manager = Rc::clone(self);
        let id = spec.id.clone();
        let is_threat = spec.is_threat;
        let started = Instant::now();
        self.store
            .load(&id, None::<&gio::Cancellable>, move |result| match result {
                Ok(filter) => {
                    if let Some(seq) = threat_seq
                        && seq != manager.threat_batch_seq.get()
                    {
                        return;
                    }
                    if manager.profile {
                        eprintln!(
                            "[filters] {} loaded in {}ms",
                            spec.id,
                            started.elapsed().as_millis()
                        );
                    }
                    manager.publish_filter(filter, is_threat);
                }
                Err(_) => {
                    if let Some(seq) = threat_seq
                        && seq != manager.threat_batch_seq.get()
                    {
                        return;
                    }
                    manager.compile_filter_from_source(spec, None, threat_seq);
                }
            });
    }

    fn compile_filter_from_source(
        self: &Rc<Self>,
        spec: FilterSpec,
        staged_threat_seq: Option<u64>,
        threat_seq: Option<u64>,
    ) {
        let bytes = match &spec.source {
            FilterSource::Static(raw) => glib::Bytes::from_static(raw),
            FilterSource::Owned(raw) => glib::Bytes::from_owned(raw.clone()),
            FilterSource::File(path) => match fs::read(path) {
                Ok(raw) => glib::Bytes::from_owned(raw),
                Err(err) => {
                    eprintln!("failed to read content filter {}: {err}", path.display());
                    if let Some(seq) = staged_threat_seq {
                        self.finish_staged_threat(seq, None);
                    }
                    return;
                }
            },
        };

        let manager = Rc::clone(self);
        let id = spec.id;
        let len = spec.len;
        let stamp = spec.stamp;
        let is_threat = spec.is_threat;
        let id_for_cb = id.clone();
        let started = Instant::now();
        self.store
            .save(&id, &bytes, None::<&gio::Cancellable>, move |result| {
                if let Some(seq) = threat_seq
                    && seq != manager.threat_batch_seq.get()
                {
                    return;
                }
                match result {
                    Ok(filter) => {
                        if manager.profile {
                            eprintln!(
                                "[filters] {} compiled in {}ms",
                                id_for_cb,
                                started.elapsed().as_millis()
                            );
                        }
                        if let Some(seq) = staged_threat_seq {
                            manager.finish_staged_threat(seq, Some((filter, id_for_cb, len, stamp)));
                        } else {
                            let snapshot = {
                                let mut map = manager.manifest.borrow_mut();
                                map.insert(id_for_cb, (len, stamp));
                                map.clone()
                            };
                            if let Err(err) =
                                save_manifest_atomic(&manager.manifest_path, &snapshot)
                            {
                                eprintln!("failed to update filter manifest: {err}");
                            }
                            manager.publish_filter(filter, is_threat);
                        }
                    }
                    Err(err) => {
                        eprintln!("failed to compile content filter '{id_for_cb}': {err}");
                        if let Some(seq) = staged_threat_seq {
                            manager.finish_staged_threat(seq, None);
                        }
                    }
                }
            });
    }

    fn finish_staged_threat(
        &self,
        seq: u64,
        item: Option<(UserContentFilter, String, u64, String)>,
    ) {
        let ready = {
            let mut slot = self.threat_batch.borrow_mut();
            let Some(batch) = slot.as_mut().filter(|b| b.seq == seq) else {
                return;
            };
            match item {
                Some((f, id, len, stamp)) => {
                    batch.staged.push(f);
                    batch.manifest_entries.push((id, len, stamp));
                }
                None => batch.failed = true,
            }
            batch.remaining = batch.remaining.saturating_sub(1);
            if batch.remaining == 0 {
                slot.take()
            } else {
                None
            }
        };
        let Some(batch) = ready else {
            return;
        };
        if batch.failed || batch.staged.len() != batch.expected || batch.staged.is_empty() {
            eprintln!("[filters] aborted incomplete threat-WS reload ({}/{})", batch.staged.len(), batch.expected);
            return;
        }
        {
            let mut map = self.manifest.borrow_mut();
            for (id, len, stamp) in batch.manifest_entries {
                map.insert(id, (len, stamp));
            }
            if let Err(err) = save_manifest_atomic(&self.manifest_path, &map) {
                eprintln!("failed to update filter manifest: {err}");
            }
        }
        *self.threat_compiled.borrow_mut() = batch.staged;
        self.prune_stale_threat_ids(&batch.active_ids);
        self.bump_and_notify();
    }

    fn prune_stale_threat_ids(&self, active_ids: &HashSet<String>) {
        let mut map = self.manifest.borrow_mut();
        prune_stale_ids(&self.store, &self.manifest_path, &mut map, |id| {
            id.starts_with("threat-ws-") && !active_ids.contains(id)
        });
    }

    fn publish_filter(&self, filter: UserContentFilter, is_threat: bool) {
        if is_threat {
            self.threat_compiled.borrow_mut().push(filter);
        } else {
            self.compiled.borrow_mut().push(filter);
        }
        self.bump_and_notify();
    }

    fn bump_and_notify(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        let listeners: Vec<_> = self
            .listeners
            .borrow()
            .iter()
            .map(|(_, cb)| Rc::clone(cb))
            .collect();
        for cb in listeners {
            cb();
        }
    }
}

fn discover_filters(paths: &XdgPaths) -> Vec<FilterSpec> {
    let starter_bytes = STARTER_FILTERS_JSON.as_bytes();
    let mut specs = vec![FilterSpec {
        id: "starter".to_string(),
        len: starter_bytes.len() as u64,
        stamp: fnv1a_64_hex(starter_bytes),
        source: FilterSource::Static(starter_bytes),
        is_threat: false,
    }];

    if let Ok(entries) = fs::read_dir(&paths.filters_dir) {
        let mut files: Vec<_> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                    && path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| !n.eq_ignore_ascii_case(RESOURCES_FILENAME))
            })
            .collect();
        files.sort();

        for path in files {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("custom");
            let id = format!("user-{}", sanitize_filter_id(stem));
            match fs::metadata(&path) {
                Ok(meta) => {
                    let len = meta.len();
                    let stamp = metadata_mtime_stamp(&meta).unwrap_or_else(|| {
                        fs::read(&path)
                            .map(|raw| fnv1a_64_hex(&raw))
                            .unwrap_or_else(|_| "unknown".to_string())
                    });
                    specs.push(FilterSpec {
                        id,
                        len,
                        stamp,
                        source: FilterSource::File(path),
                        is_threat: false,
                    });
                }
                Err(err) => {
                    eprintln!("failed to stat content filter {}: {err}", path.display());
                }
            }
        }
    }

    specs
}

fn metadata_mtime_stamp(meta: &fs::Metadata) -> Option<String> {
    let modified = meta.modified().ok()?;
    let dur = modified.duration_since(UNIX_EPOCH).ok()?;
    Some(format!("{}:{}", dur.as_secs(), dur.subsec_nanos()))
}

fn fnv1a_64_hex(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn parse_manifest(raw: &str) -> ManifestMap {
    let mut map = HashMap::new();
    for line in raw.lines() {
        let mut parts = line.split('\t');
        let (Some(id), Some(len_str), Some(stamp), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if id.is_empty() || stamp.is_empty() {
            continue;
        }
        if let Ok(len) = len_str.parse::<u64>() {
            map.insert(id.to_string(), (len, stamp.to_string()));
        }
    }
    map
}

fn format_manifest(map: &ManifestMap) -> String {
    let mut entries: Vec<_> = map.iter().collect();
    entries.sort_by_key(|(id, _)| *id);
    let mut out = String::new();
    for (id, (len, stamp)) in entries {
        out.push_str(id);
        out.push('\t');
        out.push_str(&len.to_string());
        out.push('\t');
        out.push_str(stamp);
        out.push('\n');
    }
    out
}

fn load_manifest(path: &Path) -> ManifestMap {
    fs::read_to_string(path)
        .map(|raw| parse_manifest(&raw))
        .unwrap_or_default()
}

fn save_manifest_atomic(path: &Path, map: &ManifestMap) -> std::io::Result<()> {
    let content = format_manifest(map);
    write_bytes_atomic(path, content.as_bytes())
}

fn adblock_config_file_path(paths: &XdgPaths) -> Option<PathBuf> {
    paths
        .shield_disabled_file
        .parent()
        .map(|dir| dir.join(ADBLOCK_CONFIG_FILENAME))
}

pub fn sync_adblock_config_file(
    paths: &XdgPaths,
    block_enabled: bool,
    strip_cross_origin_referer: bool,
) {
    let Some(path) = adblock_config_file_path(paths) else {
        return;
    };
    let payload = serde_json::json!({
        "enabled": block_enabled,
        "strip_referer": strip_cross_origin_referer,
    })
    .to_string();
    if let Err(err) = write_bytes_atomic(&path, payload.as_bytes()) {
        eprintln!("failed to sync {}: {err}", path.display());
    }
}

fn sanitize_filter_id(raw: &str) -> String {
    let sanitized: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "custom".to_string()
    } else {
        sanitized
    }
}

pub fn sync_shield_disabled_file(history: &HistoryStore, path: &Path) {
    let hosts = match history.list_shield_disabled() {
        Ok(hosts) => hosts,
        Err(err) => {
            eprintln!("failed to list shield-disabled hosts: {err}");
            return;
        }
    };
    if let Err(err) = write_hosts_atomic(path, &hosts) {
        eprintln!("failed to sync {}: {err}", path.display());
    }
}

fn write_hosts_atomic(path: &Path, hosts: &[String]) -> std::io::Result<()> {
    let mut content = hosts.join("\n");
    if !content.is_empty() {
        content.push('\n');
    }
    write_bytes_atomic(path, content.as_bytes())
}

const SYSTEM_EXT_DIR: &str = "/usr/lib/vim-browser";
const ALLOW_USER_EXT_ENV: &str = "BROWSER_ALLOW_USER_EXTENSION";

#[cfg(unix)]
fn is_trusted_extension_dir(dir: &Path, lib_name: &str, euid: u32) -> bool {
    let Ok(dir_meta) = fs::symlink_metadata(dir) else {
        return false;
    };
    let so_path = dir.join(lib_name);
    let Ok(so_meta) = fs::symlink_metadata(&so_path) else {
        return false;
    };
    if !dir_meta.is_dir() {
        eprintln!(
            "[security warning] skipping {lib_name} in {}: directory is missing or a symlink",
            dir.display()
        );
        return false;
    }
    if !is_trusted_unix_mode(&dir_meta, euid) {
        use std::os::unix::fs::MetadataExt;
        eprintln!(
            "[security warning] skipping {lib_name} in {}: unsafe directory owner or permissions ({:o})",
            dir.display(),
            dir_meta.mode() & 0o777
        );
        return false;
    }
    for ancestor in dir.ancestors().skip(1) {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(ancestor) else {
            return false;
        };
        if !meta.is_dir() || !is_trusted_unix_dir_mode(&meta, euid) {
            eprintln!(
                "[security warning] skipping {lib_name} in {}: unsafe ancestor directory {}",
                dir.display(),
                ancestor.display()
            );
            return false;
        }
    }
    if !so_meta.is_file() {
        eprintln!(
            "[security warning] skipping {}: not a regular non-symlink file",
            so_path.display()
        );
        return false;
    }
    if !is_trusted_unix_mode(&so_meta, euid) {
        use std::os::unix::fs::MetadataExt;
        eprintln!(
            "[security warning] skipping {}: unsafe file owner or permissions ({:o})",
            so_path.display(),
            so_meta.mode() & 0o777
        );
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_so = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e == "so");
        if !is_so {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            return false;
        };
        if !meta.is_file() || !is_trusted_unix_mode(&meta, euid) {
            eprintln!(
                "[security warning] skipping extension dir {}: untrusted sibling {}",
                dir.display(),
                path.display()
            );
            return false;
        }
    }
    true
}

#[cfg(not(unix))]
fn is_trusted_extension_dir(dir: &Path, lib_name: &str, _euid: u32) -> bool {
    dir.join(lib_name).is_file()
}

fn find_adblock_extension_dir(paths: &XdgPaths) -> Option<PathBuf> {
    let exe_dir = env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let allow_user_ext = env::var(ALLOW_USER_EXT_ENV).is_ok_and(|v| v == "1");
    let euid = current_euid().unwrap_or(0);
    find_adblock_extension_dir_in(
        paths,
        exe_dir.as_deref(),
        Some(Path::new(SYSTEM_EXT_DIR)),
        allow_user_ext,
        euid,
    )
}

fn find_adblock_extension_dir_in(
    paths: &XdgPaths,
    exe_dir: Option<&Path>,
    system_dir: Option<&Path>,
    allow_user_ext: bool,
    euid: u32,
) -> Option<PathBuf> {
    if let Some(dir) = exe_dir
        && is_trusted_extension_dir(dir, ADBLOCK_EXT_LIB, euid)
    {
        return Some(dir.to_path_buf());
    }
    if let Some(dir) = system_dir
        && is_trusted_extension_dir(dir, ADBLOCK_EXT_LIB, euid)
    {
        return Some(dir.to_path_buf());
    }
    if allow_user_ext && is_trusted_extension_dir(&paths.extensions_dir, ADBLOCK_EXT_LIB, euid) {
        return Some(paths.extensions_dir.clone());
    }
    None
}

pub fn configure_web_context(
    paths: &XdgPaths,
    block_enabled: bool,
    strip_cross_origin_referer: bool,
) -> bool {
    let Some(ext_dir) = find_adblock_extension_dir(paths) else {
        eprintln!(
            "[security warning] {ADBLOCK_EXT_LIB} not found or failed integrity check — Tier-2 adblock, threat engine, GPC/DNT, Referer stripping, and ping blocking are INACTIVE"
        );
        return false;
    };
    if ext_dir == paths.extensions_dir {
        eprintln!(
            "[security warning] loading {ADBLOCK_EXT_LIB} from user extensions directory ({}) because {ALLOW_USER_EXT_ENV}=1",
            ext_dir.display()
        );
    }
    let Some(ctx) = WebContext::default() else {
        return false;
    };
    let _ = ensure_private_dir(&paths.filters_dir);
    let _ = ensure_private_dir(&paths.adblock_cache_dir);
    ctx.add_path_to_sandbox(&ext_dir, true);
    ctx.add_path_to_sandbox(&paths.filters_dir, true);
    ctx.add_path_to_sandbox(&paths.adblock_cache_dir, true);
    if let Some(shield_dir) = paths.shield_disabled_file.parent() {
        let _ = ensure_private_dir(shield_dir);
        ctx.add_path_to_sandbox(shield_dir, true);
    }
    sync_adblock_config_file(paths, block_enabled, strip_cross_origin_referer);

    let filters_dir = paths.filters_dir.clone();
    let cache_dir = paths.adblock_cache_dir.clone();
    let profile = env::var("BROWSER_PROFILE").is_ok_and(|v| v == "1");
    std::thread::spawn(move || {
        refresh_adblock_engine_cache(&filters_dir, &cache_dir, profile);
    });

    let ext_dir_str = ext_dir.to_string_lossy().into_owned();
    let config_file = adblock_config_file_path(paths)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let payload = serde_json::json!({
        "enabled": block_enabled,
        "filters_dir": paths.filters_dir.to_string_lossy(),
        "shield_disabled_file": paths.shield_disabled_file.to_string_lossy(),
        "cache_dir": paths.adblock_cache_dir.to_string_lossy(),
        "strip_referer": strip_cross_origin_referer,
        "config_file": config_file,
    })
    .to_string();
    let user_data = glib::Variant::from(payload);
    ctx.connect_initialize_web_process_extensions(move |web_ctx| {
        web_ctx.set_web_process_extensions_directory(&ext_dir_str);
        web_ctx.set_web_process_extensions_initialization_user_data(&user_data);
    });
    true
}

fn refresh_adblock_engine_cache(filters_dir: &Path, cache_dir: &Path, profile: bool) {
    let (files, stamp) = list_abp_filter_files_and_stamp(filters_dir);
    if !files.is_empty() {
        build_named_engine_cache(
            &files,
            &stamp,
            cache_dir,
            ADBLOCK_CACHE_DATA_FILENAME,
            ADBLOCK_CACHE_STAMP_FILENAME,
            profile,
        );
    }
    let threat_files: Vec<PathBuf> = THREAT_FILTER_FILENAMES
        .iter()
        .map(|name| filters_dir.join(name))
        .filter(|path| path.is_file())
        .collect();
    if !threat_files.is_empty() {
        let threat_stamp = stamp_for_files(&threat_files);
        build_named_engine_cache(
            &threat_files,
            &threat_stamp,
            cache_dir,
            THREAT_CACHE_DATA_FILENAME,
            THREAT_CACHE_STAMP_FILENAME,
            profile,
        );
    }
}

fn build_named_engine_cache(
    files: &[PathBuf],
    stamp: &str,
    cache_dir: &Path,
    data_name: &str,
    stamp_name: &str,
    profile: bool,
) {
    let data_path = cache_dir.join(data_name);
    let stamp_path = cache_dir.join(stamp_name);
    if data_path.is_file() && fs::read_to_string(&stamp_path).ok().as_deref() == Some(stamp) {
        return;
    }

    let started = Instant::now();
    let mut filter_set = FilterSet::new(false);
    let mut loaded = 0usize;
    for path in files {
        match fs::read_to_string(path) {
            Ok(content) => {
                filter_set.add_filter_list(content, ParseOptions::default());
                loaded += 1;
            }
            Err(err) => {
                eprintln!("[adblock-cache] failed to read {}: {err}", path.display());
            }
        }
    }
    if loaded == 0 {
        return;
    }
    let bytes = Engine::new_with_filter_set(filter_set).serialize();
    if let Err(err) = write_bytes_atomic(&data_path, &bytes) {
        eprintln!("[adblock-cache] failed to write {}: {err}", data_path.display());
        return;
    }
    if let Err(err) = write_bytes_atomic(&stamp_path, stamp.as_bytes()) {
        eprintln!("[adblock-cache] failed to write {}: {err}", stamp_path.display());
        return;
    }
    if profile {
        eprintln!(
            "[adblock-cache] built {} ({} bytes from {} file(s)) in {}ms",
            data_path.display(),
            bytes.len(),
            loaded,
            started.elapsed().as_millis()
        );
    }
}

fn stamp_for_files(files: &[PathBuf]) -> String {
    let mut sorted = files.to_vec();
    sorted.sort();
    let mut stamp = String::new();
    for path in &sorted {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown");
        let (len, mtime_str) = match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => {
                let mtime = metadata_mtime_stamp(&meta).unwrap_or_else(|| "0:0".to_string());
                (meta.len(), mtime)
            }
            _ => (0, "0:0".to_string()),
        };
        stamp.push_str(name);
        stamp.push('\t');
        stamp.push_str(&len.to_string());
        stamp.push('\t');
        stamp.push_str(&mtime_str);
        stamp.push('\n');
    }
    stamp
}

fn list_abp_filter_files_and_stamp(filters_dir: &Path) -> (Vec<PathBuf>, String) {
    let Ok(entries) = fs::read_dir(filters_dir) else {
        return (Vec::new(), String::new());
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
        })
        .collect();
    files.sort();

    let stamp = stamp_for_files(&files);
    (files, stamp)
}

fn write_bytes_atomic(path: &Path, content: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let seq = TMP_FILE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_name = format!(
        ".{}.tmp.{}.{seq}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("cache"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp_path)?;
    let write_res = file
        .write_all(content)
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            drop(file);
            fs::rename(&tmp_path, path)
        });
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    #[cfg(unix)]
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
        && let Ok(dir) = fs::File::open(parent)
    {
        let _ = dir.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_schedule_requires_a_recent_success() {
        let cache = std::env::temp_dir().join(format!("browser-schedule-{}", std::process::id()));
        fs::create_dir(&cache).unwrap();
        assert!(filters_due(&cache));
        let path = cache.join("last-filter-update");
        write_bytes_atomic(&path, b"").unwrap();
        assert!(!filters_due(&cache));
        fs::File::open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        assert!(filters_due(&cache));
        fs::remove_file(path).unwrap();
        fs::remove_dir(cache).unwrap();
    }

    #[test]
    fn manifest_roundtrips_and_skips_malformed_lines() {
        let raw = "starter\t42\tabcdef0123456789\nbadline\nuser-ads\t1000\t12345:67890\nextra\t1\t2\t3\n";
        let parsed = parse_manifest(raw);
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed.get("starter"),
            Some(&(42, "abcdef0123456789".to_string()))
        );
        assert_eq!(
            parsed.get("user-ads"),
            Some(&(1000, "12345:67890".to_string()))
        );
        let formatted = format_manifest(&parsed);
        assert_eq!(
            formatted,
            "starter\t42\tabcdef0123456789\nuser-ads\t1000\t12345:67890\n"
        );
    }

    #[test]
    fn fnv1a_hash_is_deterministic_and_sensitive() {
        let a = fnv1a_64_hex(b"hello");
        let b = fnv1a_64_hex(b"hello");
        let c = fnv1a_64_hex(b"world");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 16);
    }

    #[test]
    fn finds_adblock_extension_and_syncs_shield_disabled_file() {
        let base = env::temp_dir().join(format!("browser-app-blocking-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let paths = XdgPaths::from_base_dirs(
            base.join("config"),
            base.join("data"),
            base.join("cache"),
        );
        let exe_dir = base.join("bin");
        let sys_dir = base.join("lib");
        fs::create_dir_all(&exe_dir).unwrap();
        fs::create_dir_all(&sys_dir).unwrap();
        let euid = current_euid().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe_dir, fs::Permissions::from_mode(0o755)).unwrap();
            fs::set_permissions(&sys_dir, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(
            find_adblock_extension_dir_in(&paths, Some(&exe_dir), Some(&sys_dir), false, euid),
            None
        );

        let exe_so = exe_dir.join(ADBLOCK_EXT_LIB);
        fs::write(&exe_so, b"stub").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe_so, fs::Permissions::from_mode(0o644)).unwrap();
        }
        assert_eq!(
            find_adblock_extension_dir_in(&paths, Some(&exe_dir), Some(&sys_dir), false, euid),
            Some(exe_dir.clone())
        );

        let sys_so = sys_dir.join(ADBLOCK_EXT_LIB);
        fs::write(&sys_so, b"stub").unwrap();
        fs::create_dir_all(&paths.extensions_dir).unwrap();
        let ext_so = paths.extensions_dir.join(ADBLOCK_EXT_LIB);
        fs::write(&ext_so, b"stub").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&sys_so, fs::Permissions::from_mode(0o644)).unwrap();
            fs::set_permissions(&paths.extensions_dir, fs::Permissions::from_mode(0o755)).unwrap();
            fs::set_permissions(&ext_so, fs::Permissions::from_mode(0o644)).unwrap();
        }
        // exe_dir takes precedence over system_dir and user-writable extensions_dir.
        assert_eq!(
            find_adblock_extension_dir_in(&paths, Some(&exe_dir), Some(&sys_dir), true, euid),
            Some(exe_dir.clone())
        );

        // system_dir takes precedence over user-writable extensions_dir.
        fs::remove_file(&exe_so).unwrap();
        assert_eq!(
            find_adblock_extension_dir_in(&paths, Some(&exe_dir), Some(&sys_dir), true, euid),
            Some(sys_dir.clone())
        );

        // Rejects extensions_dir fallback unless explicitly opted in.
        fs::remove_file(&sys_so).unwrap();
        assert_eq!(
            find_adblock_extension_dir_in(&paths, Some(&exe_dir), Some(&sys_dir), false, euid),
            None
        );
        assert_eq!(
            find_adblock_extension_dir_in(&paths, Some(&exe_dir), Some(&sys_dir), true, euid),
            Some(paths.extensions_dir.clone())
        );

        // Rejects group/world-writable file, symlink file, and symlink directory.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&ext_so, fs::Permissions::from_mode(0o664)).unwrap();
            assert_eq!(
                find_adblock_extension_dir_in(&paths, Some(&exe_dir), Some(&sys_dir), true, euid),
                None
            );
            fs::set_permissions(&ext_so, fs::Permissions::from_mode(0o644)).unwrap();
            fs::set_permissions(&paths.extensions_dir, fs::Permissions::from_mode(0o775)).unwrap();
            assert_eq!(
                find_adblock_extension_dir_in(&paths, Some(&exe_dir), Some(&sys_dir), true, euid),
                None
            );
            fs::set_permissions(&paths.extensions_dir, fs::Permissions::from_mode(0o755)).unwrap();
            // Wrong owner uid is rejected.
            assert_eq!(
                find_adblock_extension_dir_in(
                    &paths,
                    Some(&exe_dir),
                    Some(&sys_dir),
                    true,
                    euid.wrapping_add(1).max(1)
                ),
                None
            );
            // Symlink .so is rejected.
            let target_so = base.join("real.so");
            fs::rename(&ext_so, &target_so).unwrap();
            std::os::unix::fs::symlink(&target_so, &ext_so).unwrap();
            assert_eq!(
                find_adblock_extension_dir_in(&paths, Some(&exe_dir), Some(&sys_dir), true, euid),
                None
            );
            // Symlink directory is rejected.
            let link_dir = base.join("link-bin");
            std::os::unix::fs::symlink(&exe_dir, &link_dir).unwrap();
            fs::write(&exe_so, b"stub").unwrap();
            fs::set_permissions(&exe_so, fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(
                find_adblock_extension_dir_in(&paths, Some(&link_dir), None, false, euid),
                None
            );
        }

        let history = HistoryStore::open_in_memory().unwrap();
        history.set_shield_disabled("Z.Example", true).unwrap();
        history.set_shield_disabled("a.example", true).unwrap();
        sync_shield_disabled_file(&history, &paths.shield_disabled_file);
        assert_eq!(
            fs::read_to_string(&paths.shield_disabled_file).unwrap(),
            "a.example\nz.example\n"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn validates_downloaded_filter_lists_and_rejects_html() {
        let mut valid = String::from("[Adblock Plus 2.0]\n! Title: Test\n");
        for i in 0..120 {
            valid.push_str(&format!("||tracker{i}.example^\n"));
        }
        assert!(looks_like_filter_list(valid.as_bytes()));

        let html = "<!doctype html><html><body>".repeat(20);
        assert!(!looks_like_filter_list(html.as_bytes()));
        assert!(!looks_like_filter_list(b"||tiny.example^\n"));
        assert!(!looks_like_filter_list(&[0xff, 0xfe, 0xfd]));
        let comments_only = format!("{}{}", "! comment\n".repeat(10), "\n".repeat(100));
        assert!(!looks_like_filter_list(comments_only.as_bytes()));

        let mut hosts = String::from("# Title: Malware\nlocalhost\ncom\n127.0.0.1\n");
        for i in 0..60 {
            hosts.push_str(&format!("evil{i}.example\n"));
        }
        hosts.push_str("<script>bad()</script>\n");
        let abp = String::from_utf8(convert_hosts_list_to_abp(hosts.as_bytes()).unwrap()).unwrap();
        assert!(abp.contains("||evil0.example^$all\n"));
        assert!(!abp.contains("||localhost^"));
        assert!(!abp.contains("||com^"));
        assert!(!abp.contains("||127.0.0.1^"));
        assert!(!abp.contains("script"));
        assert!(convert_hosts_list_to_abp(b"# only comments\n").is_none());
        assert!(!looks_like_resources_json(b"[]"));
        assert!(!looks_like_resources_json(b"not json"));
        let fake_bundle: Vec<serde_json::Value> = (0..12)
            .map(|i| {
                serde_json::json!({
                    "name": format!("evil-{i}.js"),
                    "aliases": [],
                    "kind": {"mime": "application/javascript"},
                    "content": "YWxlcnQoMSk="
                })
            })
            .collect();
        assert!(!looks_like_resources_json(
            &serde_json::to_vec(&fake_bundle).unwrap()
        ));

        // 9 real rules + 100 comments must fail; 10 real rules + 90 comments must pass.
        let nine_rules = format!(
            "{}{}",
            (0..9).map(|i| format!("||a{i}.example^\n")).collect::<String>(),
            "! comment\n".repeat(100)
        );
        let ten_rules = format!(
            "{}{}",
            (0..10).map(|i| format!("||a{i}.example^\n")).collect::<String>(),
            "! comment\n".repeat(90)
        );
        assert!(!looks_like_filter_list(nine_rules.as_bytes()));
        assert!(looks_like_filter_list(ten_rules.as_bytes()));
    }

    #[test]
    fn builds_threat_ws_rules_filters_hosts_and_protects_manifest_symlink() {
        for bad in [
            "localhost",
            "app.localhost",
            "printer.local",
            "com",
            "127.0.0.1",
            "10.0.0.1",
            "0.0.0.0",
            "169.254.1.1",
            "127.0.0.0x1",
            "2130706433",
            "::1",
            "",
        ] {
            assert!(!is_safe_threat_host(bad), "expected unsafe threat host: {bad}");
        }
        assert!(is_safe_threat_host("evil.example"));
        assert!(is_safe_threat_host("1.117.74.144"));

        let base = env::temp_dir().join(format!("browser-app-threat-ws-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let filters = base.join("filters");
        fs::create_dir_all(&filters).unwrap();
        assert!(build_threat_ws_specs(&filters).is_empty());

        fs::write(
            filters.join("phishing-filter.txt"),
            concat!(
                "||phish.example^$all\n",
                "||ads.example^$third-party\n",
                "||path.example/evil^$all\n",
                "||allowed.example^$all\n",
                "@@||allowed.example^$all\n",
                "||exc-canceled.example^$all\n",
                "@@||exc-canceled.example^$all\n",
                "@@||exc-canceled.example^$all,badfilter\n",
                "||imp.example^$all,important\n",
                "@@||imp.example^$all\n",
                "||badfilt.example^$all\n",
                "||badfilt.example^$all,badfilter\n",
                "||badfilt-mismatch.example^$all\n",
                "||badfilt-mismatch.example^$doc,badfilter\n",
                "||2001:db8::1^$all\n",
                "||::ffff:198.51.100.3^$all\n",
            ),
        )
        .unwrap();
        fs::write(
            filters.join("urlhaus-domains.txt"),
            "||198.51.100.2^$all\n||127.0.0.2^$all\n",
        )
        .unwrap();
        fs::write(
            filters.join("ublock-badware.txt"),
            "||bad.example^$doc\n||ws-only.example^$websocket\n",
        )
        .unwrap();

        let specs = build_threat_ws_specs(&filters);
        assert_eq!(specs.len(), 1);
        assert!(specs[0].is_threat);
        assert!(!specs[0].stamp.contains('\t'));
        assert!(!specs[0].stamp.contains('\n'));
        let json_bytes = match &specs[0].source {
            FilterSource::Owned(bytes) => bytes,
            _ => panic!("expected owned threat ws json"),
        };
        let parsed: Vec<serde_json::Value> = serde_json::from_slice(json_bytes).unwrap();
        let filters_list: Vec<&str> = parsed
            .iter()
            .map(|r| r["trigger"]["url-filter"].as_str().unwrap())
            .collect();
        assert!(filters_list.iter().any(|f| f.contains("phish\\.example")), "{filters_list:?}");
        assert!(filters_list.iter().any(|f| f.contains("bad\\.example")), "{filters_list:?}");
        assert!(filters_list.iter().any(|f| f.contains("ws-only\\.example")), "{filters_list:?}");
        assert!(filters_list.iter().any(|f| f.contains("198\\.51\\.100\\.2")), "{filters_list:?}");
        assert!(filters_list.iter().any(|f| f.contains("\\[::ffff:c633:6402\\]")), "{filters_list:?}");
        assert!(filters_list.iter().any(|f| f.contains("198\\.51\\.100\\.3")), "{filters_list:?}");
        assert!(filters_list.iter().any(|f| f.contains("\\[::ffff:c633:6403\\]")), "{filters_list:?}");
        assert!(filters_list.iter().any(|f| f.contains("exc-canceled\\.example")), "{filters_list:?}");
        assert!(filters_list.iter().any(|f| f.contains("imp\\.example")), "{filters_list:?}");
        assert!(filters_list.iter().any(|f| f.contains("badfilt-mismatch\\.example")), "{filters_list:?}");
        assert!(filters_list.iter().any(|f| f.contains("\\[2001:db8::1\\]")), "{filters_list:?}");
        assert!(!filters_list.iter().any(|f| f.contains("allowed\\.example")), "{filters_list:?}");
        assert!(!filters_list.iter().any(|f| f.contains("badfilt\\.example")), "{filters_list:?}");
        assert!(!filters_list.iter().any(|f| f.contains("127\\.0\\.0\\.2")), "{filters_list:?}");
        assert!(!filters_list.iter().any(|f| f.contains("ads\\.example")), "{filters_list:?}");
        assert!(!filters_list.iter().any(|f| f.contains("path\\.example")), "{filters_list:?}");

        // threat-ws stamp must round-trip cleanly through manifest.tsv.
        let mut ws_map = ManifestMap::new();
        ws_map.insert(specs[0].id.clone(), (specs[0].len, specs[0].stamp.clone()));
        assert_eq!(parse_manifest(&format_manifest(&ws_map)), ws_map);

        // Allowlist-only files must not satisfy looks_like_filter_list.
        let allow_only = format!(
            "{}{}",
            "! comment\n".repeat(90),
            "@@||example.com^$document\n".repeat(15)
        );
        assert!(!looks_like_filter_list(allow_only.as_bytes()));

        // Manifest atomic write must replace symlink without touching target and use 0600 mode.
        let victim = base.join("victim.txt");
        fs::write(&victim, b"untouched").unwrap();
        let manifest_path = base.join("manifest.tsv");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&victim, &manifest_path).unwrap();
        let mut map = ManifestMap::new();
        map.insert("starter".to_string(), (10, "abc".to_string()));
        save_manifest_atomic(&manifest_path, &map).unwrap();
        assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = fs::symlink_metadata(&manifest_path).unwrap();
            assert!(!meta.file_type().is_symlink());
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }

        let _ = fs::remove_dir_all(&base);
    }
}
