use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use adblock::Engine;
use adblock::cosmetic_filter_cache::ProceduralOrActionFilter;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use adblock::resources::Resource;

const DISABLED_REFRESH_INTERVAL: Duration = Duration::from_secs(1);
const CACHE_DATA_FILENAME: &str = "engine.dat";
const CACHE_STAMP_FILENAME: &str = "engine.stamp";
const THREAT_CACHE_DATA_FILENAME: &str = "threat-engine.dat";
const THREAT_CACHE_STAMP_FILENAME: &str = "threat-engine.stamp";
const RESOURCES_FILENAME: &str = "resources.json";
const MAX_ENGINE_CACHE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SMALL_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_FILTER_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RESOURCES_BYTES: u64 = 16 * 1024 * 1024;
/// Byte length of `adblock-0.13.11`'s DAT header prefix (4 magic + 1 version + 3 pad + 8 seahash + 16 crate version).
const ADBLOCK_HEADER_PREFIX_LEN: usize = 32;
/// Pinned SHA-256 of `brave/adblock-resources` commit `f86113be156df2728634820d8b53fbda6d7da84f`.
pub const PINNED_RESOURCES_SHA256: &str =
    "c7e90e504479d8769778798ac7dec4fd6c386956271ed7ce14355daff7ffab6a";
const THREAT_FILTER_FILENAMES: &[&str] = &[
    "phishing-filter.txt",
    "urlhaus-domains.txt",
    "ublock-badware.txt",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkDecision {
    pub block: bool,
    pub rewritten_url: Option<String>,
    pub redirect: Option<String>,
}

impl NetworkDecision {
    pub fn allow() -> Self {
        Self {
            block: false,
            rewritten_url: None,
            redirect: None,
        }
    }

    pub fn block() -> Self {
        Self {
            block: true,
            rewritten_url: None,
            redirect: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CosmeticPayload {
    pub hide_selectors: Vec<String>,
    pub style_rules: Vec<(String, String)>,
    pub injected_script: String,
    pub exceptions: HashSet<String>,
    pub generichide: bool,
}

#[cfg(test)]
impl CosmeticPayload {
    pub fn is_empty_specific(&self) -> bool {
        self.hide_selectors.is_empty()
            && self.style_rules.is_empty()
            && self.injected_script.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdblockConfig {
    pub enabled: bool,
    pub filters_dir: PathBuf,
    pub shield_disabled_file: PathBuf,
    pub cache_dir: Option<PathBuf>,
    pub strip_cross_origin_referer: bool,
    pub config_file: Option<PathBuf>,
}

pub fn parse_user_data(raw: &str) -> Option<AdblockConfig> {
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    let obj = val.as_object()?;
    let enabled = obj.get("enabled")?.as_bool()?;
    let filters_dir = obj.get("filters_dir")?.as_str()?;
    let shield_disabled_file = obj.get("shield_disabled_file")?.as_str()?;
    if filters_dir.is_empty() || shield_disabled_file.is_empty() {
        return None;
    }
    let cache_dir = match obj.get("cache_dir") {
        Some(serde_json::Value::String(s)) if !s.is_empty() => Some(PathBuf::from(s)),
        Some(serde_json::Value::Null) | None => None,
        _ => return None,
    };
    let strip_cross_origin_referer = obj
        .get("strip_referer")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let config_file = match obj.get("config_file") {
        Some(serde_json::Value::String(s)) if !s.is_empty() => Some(PathBuf::from(s)),
        Some(serde_json::Value::Null) | None => None,
        _ => return None,
    };
    Some(AdblockConfig {
        enabled,
        filters_dir: PathBuf::from(filters_dir),
        shield_disabled_file: PathBuf::from(shield_disabled_file),
        cache_dir,
        strip_cross_origin_referer,
        config_file,
    })
}

pub struct AdblockEngine {
    enabled: bool,
    strip_cross_origin_referer: bool,
    engine: Engine,
    threat_engine: Engine,
    filters_dir: PathBuf,
    cache_dir: Option<PathBuf>,
    cache_stamp_mtime: Option<SystemTime>,
    threat_stamp_mtime: Option<SystemTime>,
    shield_disabled_file: PathBuf,
    config_file: Option<PathBuf>,
    config_mtime: Option<SystemTime>,
    disabled_mtime: Option<SystemTime>,
    disabled_hosts: HashSet<String>,
    last_disabled_check: Option<Instant>,
    rule_file_count: usize,
    resource_count: usize,
    loaded_from_cache: bool,
}

impl AdblockEngine {
    pub fn load(config: AdblockConfig) -> Self {
        let mut enabled = config.enabled;
        let mut strip_cross_origin_referer = config.strip_cross_origin_referer;
        let mut config_mtime = None;
        if let Some(ref path) = config.config_file
            && let Some(mtime) = file_mtime(path)
        {
            config_mtime = Some(mtime);
            if let Some((strip, next_enabled)) = read_runtime_config(path) {
                if let Some(s) = strip {
                    strip_cross_origin_referer = s;
                }
                if let Some(e) = next_enabled {
                    enabled = e;
                }
            }
        }
        let (mut engine, rule_file_count, loaded_from_cache) = if enabled {
            load_engine_from_cache_or_dir(&config.filters_dir, config.cache_dir.as_deref())
        } else {
            (Engine::default(), 0, false)
        };
        let resource_count = if enabled {
            load_and_attach_resources(&mut engine, &config.filters_dir)
        } else {
            0
        };
        let threat_engine =
            load_threat_engine_from_cache_or_dir(&config.filters_dir, config.cache_dir.as_deref());
        let cache_stamp_mtime = config
            .cache_dir
            .as_deref()
            .and_then(|dir| file_mtime(&dir.join(CACHE_STAMP_FILENAME)));
        let threat_stamp_mtime = config
            .cache_dir
            .as_deref()
            .and_then(|dir| file_mtime(&dir.join(THREAT_CACHE_STAMP_FILENAME)));
        let mut instance = Self {
            enabled,
            strip_cross_origin_referer,
            engine,
            threat_engine,
            filters_dir: config.filters_dir,
            cache_dir: config.cache_dir,
            cache_stamp_mtime,
            threat_stamp_mtime,
            shield_disabled_file: config.shield_disabled_file,
            config_file: config.config_file,
            config_mtime,
            disabled_mtime: None,
            disabled_hosts: HashSet::new(),
            last_disabled_check: None,
            rule_file_count,
            resource_count,
            loaded_from_cache,
        };
        instance.refresh_disabled_hosts();
        instance
    }

    pub fn strip_cross_origin_referer(&self) -> bool {
        self.strip_cross_origin_referer
    }

    pub fn resource_count(&self) -> usize {
        self.resource_count
    }

    fn reload_ad_engine(&mut self, cache_dir: Option<&Path>) {
        let (mut engine, rule_file_count, loaded_from_cache) =
            load_engine_from_cache_or_dir(&self.filters_dir, cache_dir);
        self.resource_count = load_and_attach_resources(&mut engine, &self.filters_dir);
        self.engine = engine;
        self.rule_file_count = rule_file_count;
        self.loaded_from_cache = loaded_from_cache;
        self.cache_stamp_mtime = cache_dir.and_then(|dir| file_mtime(&dir.join(CACHE_STAMP_FILENAME)));
    }

    pub fn refresh_runtime_config(&mut self) {
        let Some(path) = self.config_file.clone() else {
            return;
        };
        let mtime = file_mtime(&path);
        if mtime.is_none() || mtime == self.config_mtime {
            return;
        }
        // Record mtime even if JSON is invalid so malformed files do not trigger
        // re-reads and re-parses on every request.
        self.config_mtime = mtime;
        let Some((strip, next_enabled)) = read_runtime_config(&path) else {
            return;
        };
        if let Some(strip) = strip {
            self.strip_cross_origin_referer = strip;
        }
        if let Some(next_enabled) = next_enabled
            && next_enabled != self.enabled
        {
            self.enabled = next_enabled;
            if next_enabled {
                let cache_dir = self.cache_dir.clone();
                self.reload_ad_engine(cache_dir.as_deref());
            } else {
                self.engine = Engine::default();
                self.rule_file_count = 0;
                self.resource_count = 0;
                self.loaded_from_cache = false;
            }
        }
    }

    /// Reloads the serialized adblock/threat engines if `:shield update` wrote a
    /// newer `engine.stamp` or `threat-engine.stamp` since this web process loaded.
    pub fn refresh_engine_if_updated(&mut self) {
        let Some(cache_dir) = self.cache_dir.clone() else {
            return;
        };
        if self.enabled {
            let mtime = file_mtime(&cache_dir.join(CACHE_STAMP_FILENAME));
            if mtime.is_some() && mtime != self.cache_stamp_mtime {
                self.reload_ad_engine(Some(&cache_dir));
            }
        }
        let threat_mtime = file_mtime(&cache_dir.join(THREAT_CACHE_STAMP_FILENAME));
        if threat_mtime.is_some() && threat_mtime != self.threat_stamp_mtime {
            self.threat_engine =
                load_threat_engine_from_cache_or_dir(&self.filters_dir, Some(&cache_dir));
            self.threat_stamp_mtime = threat_mtime;
        }
    }

    pub fn rule_file_count(&self) -> usize {
        self.rule_file_count
    }

    pub fn loaded_from_cache(&self) -> bool {
        self.loaded_from_cache
    }

    pub fn refresh_disabled_hosts(&mut self) {
        self.last_disabled_check = Some(Instant::now());
        let mtime = match fs::metadata(&self.shield_disabled_file) {
            Ok(meta) => meta.modified().ok(),
            Err(_) => {
                self.disabled_mtime = None;
                self.disabled_hosts.clear();
                return;
            }
        };
        if mtime.is_some() && mtime == self.disabled_mtime {
            return;
        }
        let Some(content) = read_regular_string_capped(&self.shield_disabled_file, MAX_SMALL_FILE_BYTES) else {
            return;
        };
        self.disabled_hosts = content
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
        self.disabled_mtime = mtime;
    }

    fn refresh_disabled_hosts_if_stale(&mut self) {
        if self
            .last_disabled_check
            .is_some_and(|last| last.elapsed() < DISABLED_REFRESH_INTERVAL)
        {
            return;
        }
        self.refresh_runtime_config();
        self.refresh_disabled_hosts();
    }

    pub fn is_host_disabled(&mut self, page_url: &str) -> bool {
        self.refresh_disabled_hosts();
        host_from_url(page_url).is_some_and(|host| self.disabled_hosts.contains(&host))
    }

    #[cfg(test)]
    pub fn should_block(&mut self, request_url: &str, source_url: &str, resource_type: &str) -> bool {
        self.should_block_with_method(request_url, source_url, resource_type, "get")
    }

    #[cfg(test)]
    pub fn should_block_with_method(
        &mut self,
        request_url: &str,
        source_url: &str,
        resource_type: &str,
        method: &str,
    ) -> bool {
        let is_document = resource_type.eq_ignore_ascii_case("document")
            || source_url.is_empty()
            || request_url == source_url;
        self.should_block_request(request_url, source_url, resource_type, method, is_document)
    }

    #[cfg(test)]
    pub fn should_block_request(
        &mut self,
        request_url: &str,
        source_url: &str,
        resource_type: &str,
        method: &str,
        is_document: bool,
    ) -> bool {
        self.check_request_scoped(
            request_url,
            source_url,
            resource_type,
            method,
            is_document,
            true,
        )
        .block
    }

    #[cfg(test)]
    pub fn should_block_request_scoped(
        &mut self,
        request_url: &str,
        source_url: &str,
        resource_type: &str,
        method: &str,
        is_document: bool,
        allow_shield_bypass: bool,
    ) -> bool {
        self.check_request_scoped(
            request_url,
            source_url,
            resource_type,
            method,
            is_document,
            allow_shield_bypass,
        )
        .block
    }

    pub fn check_request_scoped(
        &mut self,
        request_url: &str,
        source_url: &str,
        resource_type: &str,
        method: &str,
        is_document: bool,
        allow_shield_bypass: bool,
    ) -> NetworkDecision {
        // Refresh caches immediately on top-level document navigations so
        // :shield toggles, :source flags, and :shield update apply immediately.
        if is_document {
            self.refresh_runtime_config();
            self.refresh_disabled_hosts();
            self.refresh_engine_if_updated();
            if !looks_like_http_or_ws_raw(request_url) {
                return NetworkDecision::allow();
            }
            let candidates = threat_check_candidates(request_url);
            if candidates.is_empty() {
                return NetworkDecision::block();
            }
            if self.check_threat_candidates(&candidates, None, "document", method, true) {
                return NetworkDecision::block();
            }
            if !self.enabled || self.is_host_disabled(request_url) {
                return NetworkDecision::allow();
            }
            let rewritten_url = if method.eq_ignore_ascii_case("get")
                || method.eq_ignore_ascii_case("head")
            {
                self.removeparam_rewrite(&candidates, request_url, request_url, "document", method)
            } else {
                None
            };
            return NetworkDecision {
                block: false,
                rewritten_url,
                redirect: None,
            };
        }
        self.refresh_disabled_hosts_if_stale();
        if looks_like_http_or_ws_raw(request_url) {
            let candidates = threat_check_candidates(request_url);
            if candidates.is_empty() {
                return NetworkDecision::block();
            }
            let check_as_document = resource_type.eq_ignore_ascii_case("subdocument");
            if self.check_threat_candidates(
                &candidates,
                Some(source_url),
                resource_type,
                method,
                check_as_document,
            ) {
                return NetworkDecision::block();
            }
            if !self.enabled {
                return NetworkDecision::allow();
            }
            if allow_shield_bypass
                && host_from_url(source_url).is_some_and(|host| self.disabled_hosts.contains(&host))
            {
                return NetworkDecision::allow();
            }
            let canon_source = canonicalize_url_for_adblock(source_url).unwrap_or_default();
            let mut redirect: Option<String> = None;
            let mut rewritten_url: Option<String> = None;
            for candidate in &candidates {
                match Request::new(candidate, &canon_source, resource_type, method) {
                    Ok(req) => {
                        let res = self.engine.check_network_request(&req);
                        if res.should_block() {
                            if let Some(data_uri) = res.redirect.filter(|u| u.starts_with("data:")) {
                                if redirect.is_none() {
                                    redirect = Some(data_uri);
                                }
                            } else {
                                return NetworkDecision::block();
                            }
                        } else if rewritten_url.is_none() {
                            rewritten_url = valid_rewritten_url(request_url, res.rewritten_url);
                        }
                    }
                    Err(_) => return NetworkDecision::block(),
                }
            }
            if let Some(data_uri) = redirect {
                return NetworkDecision {
                    block: false,
                    rewritten_url: None,
                    redirect: Some(data_uri),
                };
            }
            return NetworkDecision {
                block: false,
                rewritten_url,
                redirect: None,
            };
        }
        NetworkDecision::allow()
    }

    fn removeparam_rewrite(
        &self,
        candidates: &[String],
        request_url: &str,
        source_url: &str,
        resource_type: &str,
        method: &str,
    ) -> Option<String> {
        let canon_source = canonicalize_url_for_adblock(source_url).unwrap_or_default();
        for candidate in candidates {
            let Ok(req) = Request::new(candidate, &canon_source, resource_type, method) else {
                continue;
            };
            let res = self.engine.check_network_request(&req);
            if !res.should_block()
                && let Some(new_url) = valid_rewritten_url(request_url, res.rewritten_url)
            {
                return Some(new_url);
            }
        }
        None
    }

    fn check_threat_candidates(
        &self,
        candidates: &[String],
        source_url: Option<&str>,
        resource_type: &str,
        method: &str,
        also_check_document: bool,
    ) -> bool {
        let canon_source = source_url.and_then(canonicalize_url_for_adblock);
        for candidate in candidates {
            if also_check_document {
                match Request::new(candidate, candidate, "document", method) {
                    Ok(req) => {
                        if self.threat_engine.check_network_request(&req).should_block() {
                            return true;
                        }
                    }
                    Err(_) => return true,
                }
            }
            if also_check_document
                && canon_source.is_none()
                && resource_type.eq_ignore_ascii_case("document")
            {
                continue;
            }
            let src = canon_source.as_deref().unwrap_or(candidate.as_str());
            match Request::new(candidate, src, resource_type, method) {
                Ok(req) => {
                    if self.threat_engine.check_network_request(&req).should_block() {
                        return true;
                    }
                }
                Err(_) => return true,
            }
        }
        false
    }

    pub fn cosmetic_payload(&mut self, page_url: &str) -> Option<CosmeticPayload> {
        self.refresh_runtime_config();
        if !self.enabled
            || !is_http_or_https(page_url)
            || self.is_host_disabled(page_url)
        {
            return None;
        }
        let resources = self.engine.url_cosmetic_resources(page_url);
        let mut hide_selectors: Vec<String> = resources.hide_selectors.into_iter().collect();
        hide_selectors.sort();
        let mut style_rules: Vec<(String, String)> = resources
            .procedural_actions
            .into_iter()
            .filter_map(|raw| {
                let parsed: ProceduralOrActionFilter = serde_json::from_str(&raw).ok()?;
                let (sel, style) = parsed.as_css()?;
                if !is_safe_cosmetic_style_rule(&sel, &style) {
                    return None;
                }
                Some((sel, style))
            })
            .collect();
        style_rules.sort();
        Some(CosmeticPayload {
            hide_selectors,
            style_rules,
            injected_script: resources.injected_script,
            exceptions: resources.exceptions,
            generichide: resources.generichide,
        })
    }

    pub fn generic_hide_selectors(
        &self,
        classes: &[String],
        ids: &[String],
        exceptions: &HashSet<String>,
    ) -> Vec<String> {
        let mut selectors = self
            .engine
            .hidden_class_id_selectors(classes, ids, exceptions);
        selectors.sort();
        selectors.dedup();
        selectors
    }
}

fn load_engine_from_cache_or_dir(
    filters_dir: &Path,
    cache_dir: Option<&Path>,
) -> (Engine, usize, bool) {
    let (files, stamp) = list_filter_files_and_stamp(filters_dir);
    if files.is_empty() {
        return (Engine::default(), 0, false);
    }

    if let Some(dir) = cache_dir
        && let Some(engine) =
            try_load_cached_named_engine(dir, CACHE_DATA_FILENAME, CACHE_STAMP_FILENAME, &stamp)
    {
        return (engine, files.len(), true);
    }

    let (engine, loaded) = load_engine_from_files(&files);
    (engine, loaded, false)
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::symlink_metadata(path)
        .ok()
        .filter(|meta| meta.file_type().is_file())
        .and_then(|meta| meta.modified().ok())
}

fn read_regular_capped(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    let link_meta = fs::symlink_metadata(path).ok()?;
    if !link_meta.file_type().is_file() {
        return None;
    }
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.file_type().is_file() || meta.len() > max_bytes {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > max_bytes {
        return None;
    }
    Some(bytes)
}

fn read_regular_string_capped(path: &Path, max_bytes: u64) -> Option<String> {
    String::from_utf8(read_regular_capped(path, max_bytes)?).ok()
}

fn read_runtime_config(path: &Path) -> Option<(Option<bool>, Option<bool>)> {
    let content = read_regular_string_capped(path, MAX_SMALL_FILE_BYTES)?;
    let val: serde_json::Value = serde_json::from_str(&content).ok()?;
    let obj = val.as_object()?;
    Some((
        obj.get("strip_referer").and_then(|v| v.as_bool()),
        obj.get("enabled").and_then(|v| v.as_bool()),
    ))
}

fn load_and_attach_resources(engine: &mut Engine, filters_dir: &Path) -> usize {
    let path = filters_dir.join(RESOURCES_FILENAME);
    let Some(bytes) = read_regular_capped(&path, MAX_RESOURCES_BYTES) else {
        return 0;
    };
    let actual_hash = sha256_hex(&bytes);
    if actual_hash != PINNED_RESOURCES_SHA256 {
        eprintln!(
            "[adblock-ext] refusing {}: SHA-256 mismatch (got {actual_hash})",
            path.display()
        );
        return 0;
    }
    match serde_json::from_slice::<Vec<Resource>>(&bytes) {
        Ok(resources) => {
            let count = resources.len();
            engine.use_resources(resources);
            count
        }
        Err(err) => {
            eprintln!("[adblock-ext] failed to parse {}: {err}", path.display());
            0
        }
    }
}

/// Minimal zero-dependency SHA-256 (FIPS 180-4) returning lowercase hex.
pub fn sha256_hex(data: &[u8]) -> String {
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

fn load_threat_engine_from_cache_or_dir(filters_dir: &Path, cache_dir: Option<&Path>) -> Engine {
    let (files, stamp) = list_named_filter_files_and_stamp(filters_dir, THREAT_FILTER_FILENAMES);
    if files.is_empty() {
        return Engine::default();
    }
    if let Some(dir) = cache_dir
        && let Some(engine) = try_load_cached_named_engine(
            dir,
            THREAT_CACHE_DATA_FILENAME,
            THREAT_CACHE_STAMP_FILENAME,
            &stamp,
        )
    {
        return engine;
    }
    let (engine, _) = load_engine_from_files(&files);
    engine
}

fn try_load_cached_named_engine(
    cache_dir: &Path,
    data_name: &str,
    stamp_name: &str,
    expected_stamp: &str,
) -> Option<Engine> {
    let stamp_path = cache_dir.join(stamp_name);
    let data_path = cache_dir.join(data_name);
    let saved_stamp = read_regular_string_capped(&stamp_path, MAX_SMALL_FILE_BYTES)?;
    if saved_stamp != expected_stamp {
        return None;
    }
    let mut bytes = read_regular_capped(&data_path, MAX_ENGINE_CACHE_BYTES)?;
    if bytes.len() <= ADBLOCK_HEADER_PREFIX_LEN {
        return None;
    }
    // Force `adblock-0.13.11` to take the verified FlatBuffer path instead of
    // skipping verification when the crate-version header field matches.
    bytes[ADBLOCK_HEADER_PREFIX_LEN - 1] ^= 1;
    let mut engine = Engine::default();
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| engine.deserialize(&bytes)));
    match res {
        Ok(Ok(())) => Some(engine),
        Ok(Err(err)) => {
            eprintln!("[adblock-ext] rejecting invalid cache {data_name}: {err}");
            None
        }
        Err(_) => {
            eprintln!("[adblock-ext] panic while verifying cache {data_name}; rebuilding");
            None
        }
    }
}

fn list_named_filter_files_and_stamp(
    filters_dir: &Path,
    names: &[&str],
) -> (Vec<PathBuf>, String) {
    let mut files: Vec<PathBuf> = names
        .iter()
        .map(|name| filters_dir.join(name))
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    let stamp = build_stamp(&files);
    (files, stamp)
}

fn build_stamp(files: &[PathBuf]) -> String {
    let mut stamp = String::new();
    for path in files {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown");
        let (len, mtime_str) = match fs::metadata(path) {
            Ok(meta) => {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or_else(
                        || "0:0".to_string(),
                        |d| format!("{}:{}", d.as_secs(), d.subsec_nanos()),
                    );
                (meta.len(), mtime)
            }
            Err(_) => (0, "0:0".to_string()),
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

fn list_filter_files_and_stamp(filters_dir: &Path) -> (Vec<PathBuf>, String) {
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
    let stamp = build_stamp(&files);
    (files, stamp)
}

fn load_engine_from_files(files: &[PathBuf]) -> (Engine, usize) {
    let mut filter_set = FilterSet::new(false);
    let mut loaded = 0usize;
    for path in files {
        match read_regular_string_capped(path, MAX_FILTER_FILE_BYTES) {
            Some(content) => {
                filter_set.add_filter_list(content, ParseOptions::default());
                loaded += 1;
            }
            None => {
                eprintln!("[adblock-ext] skipping unreadable or oversized {}", path.display());
            }
        }
    }
    if loaded == 0 {
        (Engine::default(), 0)
    } else {
        (Engine::new_with_filter_set(filter_set), loaded)
    }
}

pub fn is_cross_origin(source_url: &str, request_url: &str) -> bool {
    let (Some(src), Some(dst)) = (parse_origin(source_url), parse_origin(request_url)) else {
        return false;
    };
    src != dst
}

pub fn is_http_or_ws(url: &str) -> bool {
    parse_origin(url).is_some()
}

pub fn is_http_or_https(url: &str) -> bool {
    parse_origin(url).is_some_and(|o| matches!(o.0, "http" | "https"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestContext {
    pub is_document: bool,
    pub effective_source: String,
    pub allow_shield_bypass: bool,
}

pub fn resolve_request_context(
    request_url: &str,
    page_uri: &str,
    sec_fetch_dest: Option<&str>,
    sec_fetch_site: Option<&str>,
    referer: Option<&str>,
) -> RequestContext {
    // WebKitWebPage::send-request does not expose the target Frame/is_main_frame.
    // On plain HTTP without Sec-Fetch-Dest, never trust script-settable Accept
    // headers to promote a request to `document` (prevents subresource bypass).
    let is_document = sec_fetch_dest
        .is_some_and(|d| d.eq_ignore_ascii_case("document"))
        || (sec_fetch_dest.is_none()
            && (sec_fetch_site.is_some_and(|s| s.eq_ignore_ascii_case("none"))
                || page_uri.is_empty()
                || request_url == page_uri));
    let (effective_source, allow_shield_bypass) = if is_document {
        (request_url.to_string(), false)
    } else if let Some(ref_url) = referer.filter(|r| is_http_or_ws(r)) {
        (ref_url.to_string(), true)
    } else if sec_fetch_site.is_some_and(|s| s.eq_ignore_ascii_case("same-origin")) {
        if !page_uri.is_empty() && !is_cross_origin(page_uri, request_url) {
            (page_uri.to_string(), true)
        } else {
            (request_url.to_string(), true)
        }
    } else {
        // Cross-origin frame without Referer: keep page_uri for
        // third-party checks, but prevent parent :shield off bleed.
        (page_uri.to_string(), false)
    };
    RequestContext {
        is_document,
        effective_source,
        allow_shield_bypass,
    }
}

pub fn is_hyperlink_audit_request(
    ping_to: Option<&str>,
    ping_from: Option<&str>,
    content_type: Option<&str>,
) -> bool {
    if ping_to.is_some() || ping_from.is_some() {
        return true;
    }
    content_type.is_some_and(|ct| ct.trim().to_ascii_lowercase().starts_with("text/ping"))
}

fn looks_like_http_or_ws_raw(url: &str) -> bool {
    let b = url.trim().as_bytes();
    b.get(..7).is_some_and(|s| s.eq_ignore_ascii_case(b"http://"))
        || b.get(..8).is_some_and(|s| s.eq_ignore_ascii_case(b"https://"))
        || b.get(..5).is_some_and(|s| s.eq_ignore_ascii_case(b"ws://"))
        || b.get(..6).is_some_and(|s| s.eq_ignore_ascii_case(b"wss://"))
}

fn parse_ipv4_liberal(host: &str) -> Option<Ipv4Addr> {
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

fn canonicalize_url_with_host(url: &str) -> Option<(String, Option<String>)> {
    let trimmed = url.trim();
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let origin = parse_origin(trimmed)?;
    let rest = match origin.0 {
        "http" => &trimmed[7..],
        "https" => &trimmed[8..],
        "ws" => &trimmed[5..],
        "wss" => &trimmed[6..],
        _ => return None,
    };
    let authority_end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    let tail = &rest[authority_end..];
    let default_port = match origin.0 {
        "http" | "ws" => 80u16,
        _ => 443u16,
    };
    let canon_host = if let Some(v4) = parse_ipv4_liberal(&origin.1) {
        v4.to_string()
    } else {
        origin.1.clone()
    };
    let mapped_v4 = canon_host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .and_then(|inner| inner.parse::<std::net::Ipv6Addr>().ok())
        .and_then(|ip| ip.to_ipv4_mapped())
        .map(|v4| v4.to_string());
    let port_part = if origin.2 == default_port {
        String::new()
    } else {
        format!(":{}", origin.2)
    };
    let primary = format!("{}://{canon_host}{port_part}{tail}", origin.0);
    let alt = mapped_v4.map(|v4| format!("{}://{v4}{port_part}{tail}", origin.0));
    Some((primary, alt))
}

fn canonicalize_url_for_adblock(url: &str) -> Option<String> {
    canonicalize_url_with_host(url).map(|(primary, _)| primary)
}

fn threat_check_candidates(url: &str) -> Vec<String> {
    let Some((primary, alt)) = canonicalize_url_with_host(url) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(2);
    out.push(primary);
    if let Some(alt_url) = alt {
        out.push(alt_url);
    }
    out
}

fn parse_origin(url: &str) -> Option<(&'static str, String, u16)> {
    let trimmed = url.trim();
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let (scheme, default_port, rest) = if bytes.get(..7).is_some_and(|s| s.eq_ignore_ascii_case(b"http://")) {
        ("http", 80u16, &trimmed[7..])
    } else if bytes.get(..8).is_some_and(|s| s.eq_ignore_ascii_case(b"https://")) {
        ("https", 443u16, &trimmed[8..])
    } else if bytes.get(..5).is_some_and(|s| s.eq_ignore_ascii_case(b"ws://")) {
        ("ws", 80u16, &trimmed[5..])
    } else if bytes.get(..6).is_some_and(|s| s.eq_ignore_ascii_case(b"wss://")) {
        ("wss", 443u16, &trimmed[6..])
    } else {
        return None;
    };
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or("");
    if authority.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return None;
    }
    let host_port = authority.rsplit('@').next().unwrap_or("");
    if host_port.is_empty() {
        return None;
    }
    let (host, port) = if let Some(after) = host_port.strip_prefix('[') {
        let (inner, tail) = after.split_once(']')?;
        let ip = inner.parse::<std::net::Ipv6Addr>().ok()?;
        let port = if tail.is_empty() {
            default_port
        } else {
            tail.strip_prefix(':')?.parse::<u16>().ok()?
        };
        (format!("[{ip}]"), port)
    } else {
        let (h, port) = match host_port.split_once(':') {
            Some((h, p)) if !p.is_empty() => (h, p.parse::<u16>().ok()?),
            Some((h, _)) => (h, default_port),
            None => (host_port, default_port),
        };
        let norm = h.trim_end_matches('.').to_ascii_lowercase();
        if norm.is_empty()
            || norm.len() > 253
            || norm.split('.').any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
        {
            return None;
        }
        (norm, port)
    };
    Some((scheme, host, port))
}

fn valid_rewritten_url(request_url: &str, candidate: Option<String>) -> Option<String> {
    candidate.filter(|new_url| {
        is_http_or_ws(new_url)
            && new_url != request_url
            && !is_cross_origin(request_url, new_url)
    })
}

fn is_safe_cosmetic_style_rule(selector: &str, style: &str) -> bool {
    if selector.contains(['{', '}'])
        || selector.contains("/*")
        || selector.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return false;
    }
    if style.contains(['{', '}', '\\', '@']) || style.contains("/*") {
        return false;
    }
    let compact: String = style
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    !(compact.contains("url(")
        || compact.contains("image-set(")
        || compact.contains("src(")
        || compact.contains("expression("))
}

pub fn infer_resource_type_with_headers(
    url: &str,
    sec_fetch_dest: Option<&str>,
    accept: Option<&str>,
    content_type: Option<&str>,
) -> &'static str {
    let b = url.trim().as_bytes();
    if b.get(..5).is_some_and(|s| s.eq_ignore_ascii_case(b"ws://"))
        || b.get(..6).is_some_and(|s| s.eq_ignore_ascii_case(b"wss://"))
    {
        return "websocket";
    }
    if let Some(dest) = sec_fetch_dest {
        let lower = dest.trim().to_ascii_lowercase();
        match lower.as_str() {
            "script" | "worker" | "sharedworker" | "serviceworker" => return "script",
            "style" => return "stylesheet",
            "image" => return "image",
            "font" => return "font",
            "audio" | "video" | "track" => return "media",
            "iframe" | "frame" | "embed" | "object" => return "subdocument",
            "document" => return "document",
            "beacon" => return "beacon",
            "ping" => return "ping",
            "report" => return "csp_report",
            "empty" => {
                // `fetch()` / XHR / EventSource send `Sec-Fetch-Dest: empty`.
                if let Some(acc) = accept {
                    let a = acc.to_ascii_lowercase();
                    if a.starts_with("image/") {
                        return "image";
                    }
                    if a.contains("text/css") {
                        return "stylesheet";
                    }
                    if a.contains("javascript") {
                        return "script";
                    }
                    if a.contains("text/event-stream") {
                        return "xmlhttprequest";
                    }
                }
                return "xmlhttprequest";
            }
            _ => {}
        }
    }
    if let Some(ct) = content_type {
        let lower = ct.trim().to_ascii_lowercase();
        if lower.starts_with("application/csp-report")
            || lower.starts_with("application/reports+json")
        {
            return "csp_report";
        }
    }
    let ext_type = infer_resource_type(url);
    if ext_type != "other" {
        return ext_type;
    }
    if let Some(acc) = accept {
        let a = acc.to_ascii_lowercase();
        if a.starts_with("image/") {
            return "image";
        }
        if a.starts_with("text/css") {
            return "stylesheet";
        }
        if a.contains("javascript") {
            return "script";
        }
        if a.contains("application/json") || a.contains("text/event-stream") {
            return "xmlhttprequest";
        }
    }
    "other"
}

pub fn infer_resource_type(url: &str) -> &'static str {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let path = if let Some((_, after_scheme)) = without_query.split_once("://") {
        match after_scheme.find('/') {
            Some(idx) => &after_scheme[idx..],
            None => return "other",
        }
    } else {
        without_query
    };
    let ext = match path.rsplit_once('.') {
        Some((_, ext)) if !ext.contains('/') => ext.to_ascii_lowercase(),
        _ => return "other",
    };
    match ext.as_str() {
        "js" | "mjs" => "script",
        "css" => "stylesheet",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "avif" | "ico" => "image",
        "woff" | "woff2" | "ttf" | "otf" => "font",
        "mp4" | "webm" | "m3u8" | "mp3" | "ogg" => "media",
        _ => "other",
    }
}

fn build_style_injection_js(style_id: &str, css: &str) -> String {
    let mut out = String::from("var __css=");
    out.push_str(&json_escape(css));
    out.push_str(";function __applyCss(){var r=document.head||document.documentElement;if(!r){return false;}var s=document.getElementById(");
    out.push_str(&json_escape(style_id));
    out.push_str(");if(!s){s=document.createElement(\"style\");s.id=");
    out.push_str(&json_escape(style_id));
    out.push_str(";r.appendChild(s);}s.textContent=__css;return true;}if(!__applyCss()){document.addEventListener(\"DOMContentLoaded\",__applyCss,{once:true});}");
    out
}

pub fn build_cosmetic_js(
    hide_selectors: &[String],
    style_rules: &[(String, String)],
    injected_script: &str,
) -> String {
    let mut out = String::from("(function(){");
    let mut css = String::new();
    if !hide_selectors.is_empty() {
        css.push_str(&format!(
            "{}{{display:none!important;}}",
            hide_selectors.join(",")
        ));
    }
    for (sel, style) in style_rules {
        css.push_str(sel);
        css.push('{');
        css.push_str(style);
        css.push('}');
    }
    if !css.is_empty() {
        out.push_str(&build_style_injection_js("__browser_adblock_css", &css));
    }
    if !injected_script.trim().is_empty() {
        out.push_str("try{\n");
        out.push_str(injected_script);
        out.push_str("\n}catch(_){}");
    }
    out.push_str("})();");
    out
}

pub fn build_generic_cosmetic_js(hide_selectors: &[String]) -> String {
    if hide_selectors.is_empty() {
        return String::new();
    }
    let css = format!("{}{{display:none!important;}}", hide_selectors.join(","));
    format!(
        "(function(){{{}}})();",
        build_style_injection_js("__browser_adblock_generic_css", &css)
    )
}

fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn host_from_url(url: &str) -> Option<String> {
    parse_origin(url)
        .filter(|o| matches!(o.0, "http" | "https"))
        .map(|o| o.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "browser-adblock-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_valid_and_rejects_invalid_user_data() {
        let enabled = parse_user_data(
            r#"{"enabled":true,"filters_dir":"/etc/filters","shield_disabled_file":"/var/shield_disabled.txt"}"#,
        )
        .unwrap();
        assert!(enabled.enabled);
        assert!(enabled.strip_cross_origin_referer);
        assert_eq!(enabled.filters_dir, PathBuf::from("/etc/filters"));
        assert_eq!(
            enabled.shield_disabled_file,
            PathBuf::from("/var/shield_disabled.txt")
        );
        assert_eq!(enabled.cache_dir, None);

        let with_opts = parse_user_data(
            r#"{"enabled":false,"filters_dir":"/a","shield_disabled_file":"/b","cache_dir":"/var/cache/adblock","strip_referer":false,"config_file":"/etc/cfg.json"}"#,
        )
        .unwrap();
        assert!(!with_opts.enabled);
        assert!(!with_opts.strip_cross_origin_referer);
        assert_eq!(with_opts.cache_dir, Some(PathBuf::from("/var/cache/adblock")));
        assert_eq!(with_opts.config_file, Some(PathBuf::from("/etc/cfg.json")));

        assert!(parse_user_data("").is_none());
        assert!(parse_user_data("1\t/a\t/b").is_none());
        assert!(parse_user_data(r#"{"enabled":true,"filters_dir":"","shield_disabled_file":"/b"}"#).is_none());
        assert!(parse_user_data(r#"{"enabled":true,"filters_dir":"/a","shield_disabled_file":"/b","cache_dir":""}"#).is_none());
        assert!(parse_user_data(r#"{"enabled":"yes","filters_dir":"/a","shield_disabled_file":"/b"}"#).is_none());
    }

    #[test]
    fn loads_empty_dir_without_panicking() {
        let dir = make_temp_dir("empty");
        let cfg = AdblockConfig {
            enabled: true,
            filters_dir: dir.clone(),
            shield_disabled_file: dir.join("shield_disabled.txt"),
            cache_dir: None,
            strip_cross_origin_referer: true,
            config_file: None,
        };
        let mut engine = AdblockEngine::load(cfg);
        assert_eq!(engine.rule_file_count(), 0);
        assert!(!engine.loaded_from_cache());
        assert!(!engine.should_block("https://ads.example/a.js", "https://news.example/", "script"));
        assert!(
            engine
                .cosmetic_payload("https://news.example/")
                .unwrap()
                .is_empty_specific()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deserializes_valid_cache_and_falls_back_on_stale_or_corrupt() {
        let dir = make_temp_dir("cache");
        let filters = dir.join("filters");
        let cache = dir.join("cache");
        fs::create_dir_all(&filters).unwrap();
        fs::create_dir_all(&cache).unwrap();
        fs::write(filters.join("rules.txt"), "||ads.example^$third-party\n").unwrap();

        let (files, stamp) = list_filter_files_and_stamp(&filters);
        let (built, _) = load_engine_from_files(&files);
        fs::write(cache.join(CACHE_DATA_FILENAME), built.serialize()).unwrap();
        fs::write(cache.join(CACHE_STAMP_FILENAME), &stamp).unwrap();

        let mut cached = AdblockEngine::load(AdblockConfig {
            enabled: true,
            filters_dir: filters.clone(),
            shield_disabled_file: dir.join("shield_disabled.txt"),
            cache_dir: Some(cache.clone()),
            strip_cross_origin_referer: true,
            config_file: None,
        });
        assert!(cached.loaded_from_cache());
        assert!(cached.should_block("https://ads.example/a.js", "https://news.example/", "script"));

        // Corrupt payload falls back cleanly to raw text parsing.
        fs::write(cache.join(CACHE_DATA_FILENAME), b"not-valid-cache").unwrap();
        let mut corrupt_fallback = AdblockEngine::load(AdblockConfig {
            enabled: true,
            filters_dir: filters.clone(),
            shield_disabled_file: dir.join("shield_disabled.txt"),
            cache_dir: Some(cache.clone()),
            strip_cross_origin_referer: true,
            config_file: None,
        });
        assert!(!corrupt_fallback.loaded_from_cache());
        assert!(corrupt_fallback.should_block(
            "https://ads.example/a.js",
            "https://news.example/",
            "script"
        ));

        // Forged FlatBuffer root offset with recomputed SeaHash must be rejected safely.
        let mut forged = built.serialize();
        forged[32..36].copy_from_slice(&0x7fff_fff0u32.to_le_bytes());
        let new_hash = seahash_64(&forged[32..]);
        forged[8..16].copy_from_slice(&new_hash.to_le_bytes());
        fs::write(cache.join(CACHE_DATA_FILENAME), &forged).unwrap();
        let mut forged_fallback = AdblockEngine::load(AdblockConfig {
            enabled: true,
            filters_dir: filters.clone(),
            shield_disabled_file: dir.join("shield_disabled.txt"),
            cache_dir: Some(cache.clone()),
            strip_cross_origin_referer: true,
            config_file: None,
        });
        assert!(!forged_fallback.loaded_from_cache());
        assert!(forged_fallback.should_block(
            "https://ads.example/a.js",
            "https://news.example/",
            "script"
        ));

        // Stale stamp falls back cleanly to raw text parsing.
        fs::write(cache.join(CACHE_DATA_FILENAME), built.serialize()).unwrap();
        fs::write(cache.join(CACHE_STAMP_FILENAME), "rules.txt\t1\t0:0\n").unwrap();
        let stale_fallback = AdblockEngine::load(AdblockConfig {
            enabled: true,
            filters_dir: filters.clone(),
            shield_disabled_file: dir.join("shield_disabled.txt"),
            cache_dir: Some(cache.clone()),
            strip_cross_origin_referer: true,
            config_file: None,
        });
        assert!(!stale_fallback.loaded_from_cache());

        // Live reload picks up a newly written engine.dat + engine.stamp on top-level nav.
        fs::write(filters.join("rules.txt"), "||newad.example^$third-party\n").unwrap();
        let (files2, stamp2) = list_filter_files_and_stamp(&filters);
        let (built2, _) = load_engine_from_files(&files2);
        fs::write(cache.join(CACHE_DATA_FILENAME), built2.serialize()).unwrap();
        fs::write(cache.join(CACHE_STAMP_FILENAME), &stamp2).unwrap();
        let stamp_file = fs::File::options()
            .write(true)
            .open(cache.join(CACHE_STAMP_FILENAME))
            .unwrap();
        stamp_file
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_800_000_000))
            .unwrap();
        drop(stamp_file);
        assert!(!cached.should_block(
            "https://newad.example/a.js",
            "https://news.example/",
            "script"
        ));
        assert!(!cached.should_block("https://news.example/", "https://news.example/", "document"));
        assert!(cached.should_block(
            "https://newad.example/a.js",
            "https://news.example/",
            "script"
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn blocks_third_party_respects_exceptions_enabled_and_shield_file() {
        let dir = make_temp_dir("rules");
        let filters = dir.join("filters");
        fs::create_dir_all(&filters).unwrap();
        fs::write(
            filters.join("test.txt"),
            "||ads.example^$third-party\n@@||ok.example^\n||ok.example/track.js^$third-party\n",
        )
        .unwrap();
        let shield_file = dir.join("shield_disabled.txt");

        let mut engine = AdblockEngine::load(AdblockConfig {
            enabled: true,
            filters_dir: filters.clone(),
            shield_disabled_file: shield_file.clone(),
            cache_dir: None,
            strip_cross_origin_referer: true,
            config_file: None,
        });
        assert_eq!(engine.rule_file_count(), 1);
        assert!(engine.should_block("https://ads.example/banner.js", "https://news.example/", "script"));
        assert!(!engine.should_block("https://ads.example/banner.js", "https://ads.example/", "script"));
        assert!(!engine.should_block("https://news.example/", "https://news.example/", "document"));
        assert!(!engine.should_block("https://ads.example/banner.js", "", "script"));
        assert!(!engine.should_block("https://ok.example/track.js", "https://news.example/", "script"));

        // Write shield_disabled.txt with a distinct mtime, then simulate a top-level
        // navigation so refresh runs immediately without waiting for the 1s throttle.
        fs::write(&shield_file, "News.Example\n").unwrap();
        let f = fs::File::options().write(true).open(&shield_file).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
        drop(f);
        assert!(!engine.should_block("https://news.example/", "https://news.example/", "document"));

        assert!(!engine.should_block("https://ads.example/banner.js", "https://news.example/", "script"));
        assert!(engine.should_block("https://ads.example/banner.js", "https://other.example/", "script"));

        // Update shield_disabled.txt with a newer mtime to re-enable news.example.
        fs::write(&shield_file, "").unwrap();
        let f = fs::File::options().write(true).open(&shield_file).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_010)).unwrap();
        drop(f);
        assert!(!engine.should_block("https://news.example/", "https://news.example/", "document"));

        assert!(engine.should_block("https://ads.example/banner.js", "https://news.example/", "script"));

        // Disabled engine never blocks ad rules, only threat rules.
        let mut disabled = AdblockEngine::load(AdblockConfig {
            enabled: false,
            filters_dir: filters,
            shield_disabled_file: shield_file,
            cache_dir: None,
            strip_cross_origin_referer: true,
            config_file: None,
        });
        assert!(!disabled.should_block("https://ads.example/banner.js", "https://news.example/", "script"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracts_cosmetic_selectors_and_skips_disabled_host() {
        let dir = make_temp_dir("cosmetic");
        let filters = dir.join("filters");
        fs::create_dir_all(&filters).unwrap();
        fs::write(filters.join("cosmetic.txt"), "news.example##.ad-slot\n").unwrap();
        let shield_file = dir.join("shield_disabled.txt");

        let mut engine = AdblockEngine::load(AdblockConfig {
            enabled: true,
            filters_dir: filters,
            shield_disabled_file: shield_file.clone(),
            cache_dir: None,
            strip_cross_origin_referer: true,
            config_file: None,
        });

        let payload = engine.cosmetic_payload("https://news.example/article").unwrap();
        assert_eq!(payload.hide_selectors, vec![".ad-slot".to_string()]);
        assert!(engine.cosmetic_payload("https://other.example/").unwrap().is_empty_specific());

        fs::write(&shield_file, "news.example\n").unwrap();
        let f = fs::File::options().write(true).open(&shield_file).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_100)).unwrap();
        drop(f);
        assert!(engine.cosmetic_payload("https://news.example/article").is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn infers_resource_types_and_escapes_cosmetic_js() {
        assert_eq!(infer_resource_type("https://cdn.example/a.js?v=1"), "script");
        assert_eq!(infer_resource_type("https://cdn.example/a.mjs"), "script");
        assert_eq!(infer_resource_type("https://cdn.example/a.css#top"), "stylesheet");
        assert_eq!(infer_resource_type("https://cdn.example/a.webp"), "image");
        assert_eq!(infer_resource_type("https://cdn.example/a.woff2"), "font");
        assert_eq!(infer_resource_type("https://cdn.example/a.mp4"), "media");
        assert_eq!(infer_resource_type("https://example.com"), "other");
        assert_eq!(infer_resource_type("https://example.com/api/data"), "other");
        assert_eq!(
            infer_resource_type_with_headers("https://example.com/bundle", Some("script"), None, None),
            "script"
        );
        assert_eq!(
            infer_resource_type_with_headers("https://example.com/api/ad", Some("empty"), None, None),
            "xmlhttprequest"
        );
        assert_eq!(
            infer_resource_type_with_headers("https://ads.example/frame", Some("iframe"), None, None),
            "subdocument"
        );
        assert_eq!(
            infer_resource_type_with_headers(
                "https://cdn.example/pixel",
                None,
                Some("image/webp,image/*"),
                None
            ),
            "image"
        );
        assert_eq!(
            infer_resource_type_with_headers(
                "https://example.com/feed",
                None,
                Some("application/json"),
                None
            ),
            "xmlhttprequest"
        );
        assert_eq!(
            infer_resource_type_with_headers(
                "https://example.com/stream",
                None,
                Some("text/event-stream"),
                None
            ),
            "xmlhttprequest"
        );
        assert_eq!(
            infer_resource_type_with_headers(
                "https://example.com/report",
                None,
                None,
                Some("application/csp-report")
            ),
            "csp_report"
        );
        assert_eq!(
            infer_resource_type_with_headers(
                "https://example.com/ping",
                Some("ping"),
                None,
                None
            ),
            "ping"
        );
        assert_eq!(
            infer_resource_type_with_headers(
                "https://example.com/beacon.js",
                Some("empty"),
                None,
                Some("application/csp-report")
            ),
            "xmlhttprequest"
        );
        assert_eq!(
            infer_resource_type_with_headers(
                "https://example.com/beacon",
                Some("beacon"),
                None,
                None
            ),
            "beacon"
        );

        let js = build_cosmetic_js(
            &[".ad\"slot\nline".to_string()],
            &[(".promo".to_string(), "opacity:0!important;".to_string())],
            "window.__ok = 1; // comment",
        );
        assert!(js.contains("__browser_adblock_css"));
        assert!(js.contains(".ad\\\"slot\\nline{display:none!important;}"));
        assert!(js.contains(".promo{opacity:0!important;}"));
        assert!(js.contains("DOMContentLoaded"));
        assert!(js.contains("try{\nwindow.__ok = 1; // comment\n}catch(_){}"));
        let generic_js = build_generic_cosmetic_js(&[".generic-ad".to_string()]);
        assert!(generic_js.contains("__browser_adblock_generic_css"));
        assert!(generic_js.contains(".generic-ad{display:none!important;}"));
        assert!(is_cross_origin("https://news.example/a", "https://tracker.example/b"));
        assert!(is_cross_origin("https://news.example/a", "http://news.example/a"));
        assert!(is_cross_origin("https://news.example:443/a", "https://news.example:8443/a"));
        assert!(!is_cross_origin("https://news.example/a", "https://News.Example:443/b"));
        assert_eq!(host_from_url("http://evil.example\\@localhost/"), Some("evil.example".to_string()));
        assert_eq!(host_from_url("http://evil.example\n@localhost/"), None);
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let json_cfg = parse_user_data(
            r#"{"enabled":true,"filters_dir":"/a\tb/filters","shield_disabled_file":"/a\tb/off","cache_dir":"/a\tb/cache","strip_referer":false}"#,
        )
        .unwrap();
        assert_eq!(json_cfg.filters_dir, PathBuf::from("/a\tb/filters"));
        assert!(!json_cfg.strip_cross_origin_referer);
    }

    #[test]
    fn blocks_top_level_threats_even_when_adblock_disabled() {
        let dir = make_temp_dir("threats");
        let filters = dir.join("filters");
        fs::create_dir_all(&filters).unwrap();
        fs::write(
            filters.join("phishing-filter.txt"),
            "||evil-phish.example^$all\n",
        )
        .unwrap();
        let shield_file = dir.join("shield_disabled.txt");

        let mut engine = AdblockEngine::load(AdblockConfig {
            enabled: false,
            filters_dir: filters,
            shield_disabled_file: shield_file.clone(),
            cache_dir: None,
            strip_cross_origin_referer: true,
            config_file: None,
        });
        assert!(engine.should_block(
            "https://evil-phish.example/login",
            "https://evil-phish.example/login",
            "document"
        ));
        assert!(engine.should_block("https://evil-phish.example/login", "", "document"));
        assert!(!engine.should_block(
            "https://safe.example/",
            "https://safe.example/",
            "document"
        ));

        // Adblock :shield off must NOT bypass malware/phishing threat engine.
        fs::write(&shield_file, "evil-phish.example\n").unwrap();
        let f = fs::File::options().write(true).open(&shield_file).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(1_800_000_010)).unwrap();
        drop(f);
        assert!(engine.should_block(
            "https://evil-phish.example/login",
            "https://evil-phish.example/login",
            "document"
        ));
        assert!(engine.should_block_request(
            "https://evil-phish.example/login",
            "https://shield-off.example/",
            "document",
            "get",
            true
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    fn seahash_64(bytes: &[u8]) -> u64 {
        fn diffuse(mut x: u64) -> u64 {
            x = x.wrapping_mul(0x6eed_0e9d_a4d9_4a4f);
            let a = x >> 32;
            let b = x >> 60;
            x ^= a >> b;
            x.wrapping_mul(0x6eed_0e9d_a4d9_4a4f)
        }
        let mut a = 0x16f1_1fe8_9b0d_677cu64;
        let mut b = 0xb480_a793_d8e6_c86cu64;
        let mut c = 0x6fe2_e5aa_f078_ebc9u64;
        let mut d = 0x14f9_94a4_c525_9381u64;
        let (chunks, rem) = bytes.as_chunks::<8>();
        for chunk in chunks {
            let w = u64::from_le_bytes(*chunk);
            a = diffuse(a ^ w);
            (a, b, c, d) = (b, c, d, a);
        }
        if !rem.is_empty() {
            let mut buf = [0u8; 8];
            buf[..rem.len()].copy_from_slice(rem);
            let w = u64::from_le_bytes(buf);
            a = diffuse(a ^ w);
            (a, b, c, d) = (b, c, d, a);
        }
        diffuse(a ^ b ^ c ^ d ^ (bytes.len() as u64))
    }

    #[test]
    fn blocks_badware_iframe_docs_canonical_ips_ws_ping_and_live_config() {
        let dir = make_temp_dir("hardened");
        let filters = dir.join("filters");
        fs::create_dir_all(&filters).unwrap();
        fs::write(filters.join("ublock-badware.txt"), "||badware.example^$doc\n").unwrap();
        fs::write(
            filters.join("urlhaus-domains.txt"),
            "||1.117.74.144^$all\n||127.0.0.1^$all\n",
        )
        .unwrap();
        fs::write(
            filters.join("phishing-filter.txt"),
            "||evil-phish.example^$document\n",
        )
        .unwrap();
        fs::write(filters.join("ads.txt"), "||tracker.example^$third-party\n").unwrap();
        let shield_file = dir.join("shield_disabled.txt");
        fs::write(&shield_file, "parent.example\n").unwrap();
        let cfg_file = dir.join("adblock_config.json");
        fs::write(&cfg_file, r#"{"enabled":false,"strip_referer":true}"#).unwrap();

        let mut engine = AdblockEngine::load(AdblockConfig {
            enabled: false,
            filters_dir: filters,
            shield_disabled_file: shield_file,
            cache_dir: None,
            strip_cross_origin_referer: true,
            config_file: Some(cfg_file.clone()),
        });

        assert!(engine.should_block_request(
            "https://badware.example/",
            "",
            "document",
            "get",
            true
        ));
        assert!(engine.should_block_request(
            "https://evil-phish.example/frame",
            "https://safe.example/",
            "subdocument",
            "get",
            false
        ));
        for bypass in [
            "http://[::ffff:127.0.0.1]:8080/",
            "http://[::ffff:7f00:1]:8080/",
            "http://0x01754a90/",
            "http://24464016/",
            "http://01.0165.0112.0220/",
            "http://[::ffff:1.117.74.144]/",
            "http://[::ffff:0175:4a90]/",
            "https://EVIL-PHISH.EXAMPLE/login",
            "https://evil-phish.example../login",
            "https://evil\t-phish.example/login",
        ] {
            assert!(
                engine.should_block_request(bypass, bypass, "document", "get", true),
                "expected threat block for {bypass}"
            );
        }

        assert_eq!(
            infer_resource_type_with_headers("ws://evil.example/socket", None, None, None),
            "websocket"
        );
        assert_eq!(
            infer_resource_type_with_headers("wss://evil.example/socket", None, None, None),
            "websocket"
        );
        assert!(is_hyperlink_audit_request(Some("https://a/b"), None, None));
        assert!(is_hyperlink_audit_request(None, Some("https://a/b"), None));
        assert!(is_hyperlink_audit_request(None, None, Some("text/ping")));
        assert!(!is_hyperlink_audit_request(None, None, Some("text/html")));

        // Live runtime config flips enabled false -> true and strip_referer true -> false.
        fs::write(&cfg_file, r#"{"enabled":true,"strip_referer":false}"#).unwrap();
        let f = fs::File::options().write(true).open(&cfg_file).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(1_900_000_000)).unwrap();
        drop(f);
        assert!(!engine.should_block_request(
            "https://safe.example/",
            "",
            "document",
            "get",
            true
        ));
        assert!(!engine.strip_cross_origin_referer());
        // Cross-origin iframe without shield bypass stays blocked even when parent is disabled.
        assert!(engine.should_block_request_scoped(
            "https://tracker.example/ad.js",
            "https://parent.example/",
            "script",
            "get",
            false,
            false
        ));
        assert!(!engine.should_block_request_scoped(
            "https://tracker.example/ad.js",
            "https://parent.example/",
            "script",
            "get",
            false,
            true
        ));

        // Live runtime config flips enabled true -> false: ad rules drop, threat rules stay active.
        fs::write(&cfg_file, r#"{"enabled":false,"strip_referer":true}"#).unwrap();
        let f = fs::File::options().write(true).open(&cfg_file).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(1_900_000_010)).unwrap();
        drop(f);
        assert!(!engine.should_block_request(
            "https://safe.example/",
            "",
            "document",
            "get",
            true
        ));
        assert!(!engine.should_block_request_scoped(
            "https://tracker.example/ad.js",
            "https://other.example/",
            "script",
            "get",
            false,
            true
        ));
        assert_eq!(engine.rule_file_count(), 0);
        assert!(engine.strip_cross_origin_referer());
        assert!(engine.should_block_request(
            "https://badware.example/",
            "",
            "document",
            "get",
            true
        ));

        // Tampered resources.json with wrong SHA-256 must be refused.
        let fake_resources = vec![serde_json::json!({
            "name": "evil.js",
            "aliases": [],
            "kind": {"mime": "application/javascript"},
            "content": "YWxlcnQoMSk="
        })];
        let filters_path = dir.join("filters");
        fs::write(
            filters_path.join(RESOURCES_FILENAME),
            serde_json::to_vec(&fake_resources).unwrap(),
        )
        .unwrap();
        let reloaded = AdblockEngine::load(AdblockConfig {
            enabled: true,
            filters_dir: filters_path,
            shield_disabled_file: dir.join("shield_disabled.txt"),
            cache_dir: None,
            strip_cross_origin_referer: true,
            config_file: None,
        });
        assert_eq!(reloaded.resource_count(), 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_forged_threat_cache_and_oversized_engine_cache() {
        let dir = make_temp_dir("threat-cache");
        let filters = dir.join("filters");
        let cache = dir.join("cache");
        fs::create_dir_all(&filters).unwrap();
        fs::create_dir_all(&cache).unwrap();
        fs::write(
            filters.join("phishing-filter.txt"),
            "||phish-cache.example^$all\n",
        )
        .unwrap();

        let (tfiles, tstamp) = list_named_filter_files_and_stamp(&filters, THREAT_FILTER_FILENAMES);
        let (built, _) = load_engine_from_files(&tfiles);
        let mut forged = built.serialize();
        forged[32..36].copy_from_slice(&0x7fff_fff0u32.to_le_bytes());
        let h = seahash_64(&forged[32..]);
        forged[8..16].copy_from_slice(&h.to_le_bytes());
        fs::write(cache.join(THREAT_CACHE_DATA_FILENAME), &forged).unwrap();
        fs::write(cache.join(THREAT_CACHE_STAMP_FILENAME), &tstamp).unwrap();

        // Oversized engine.dat (sparse > 64 MiB) must be refused cleanly without OOM/panic.
        let (_, stamp) = list_filter_files_and_stamp(&filters);
        let big = fs::File::create(cache.join(CACHE_DATA_FILENAME)).unwrap();
        big.set_len(MAX_ENGINE_CACHE_BYTES + 1).unwrap();
        drop(big);
        fs::write(cache.join(CACHE_STAMP_FILENAME), &stamp).unwrap();

        let mut engine = AdblockEngine::load(AdblockConfig {
            enabled: true,
            filters_dir: filters,
            shield_disabled_file: dir.join("shield_disabled.txt"),
            cache_dir: Some(cache),
            strip_cross_origin_referer: true,
            config_file: None,
        });
        assert!(!engine.loaded_from_cache());
        assert!(engine.should_block_request(
            "https://phish-cache.example/",
            "",
            "document",
            "get",
            true
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_iframe_source_and_http_document_context() {
        // Cross-origin iframe with Referer attributes request to iframe, not parent.
        let ctx = resolve_request_context(
            "http://127.0.0.1:8080/x.png",
            "http://127.0.0.1:8080/parent",
            Some("image"),
            Some("cross-site"),
            Some("http://localhost:8080/child"),
        );
        assert!(!ctx.is_document);
        assert_eq!(ctx.effective_source, "http://localhost:8080/child");
        assert!(ctx.allow_shield_bypass);

        // Cross-origin iframe without Referer must not inherit parent shield-off bypass.
        let no_ref = resolve_request_context(
            "https://tracker.example/ad.js",
            "https://shield-off.example/",
            Some("script"),
            Some("cross-site"),
            None,
        );
        assert!(!no_ref.is_document);
        assert_eq!(no_ref.effective_source, "https://shield-off.example/");
        assert!(!no_ref.allow_shield_bypass);

        // Plain HTTP request missing Sec-Fetch-Dest with non-empty page_uri stays fail-closed
        // as a subresource even if Accept looks like HTML (prevents fetch() bypass).
        let http_no_dest = resolve_request_context(
            "http://[::ffff:127.0.0.1]:8080/",
            "http://other.example/",
            None,
            None,
            None,
        );
        assert!(!http_no_dest.is_document);
        assert!(!http_no_dest.allow_shield_bypass);

        // Initial load (empty page_uri) classifies as document.
        let initial_doc = resolve_request_context(
            "http://[::ffff:127.0.0.1]:8080/",
            "",
            None,
            None,
            None,
        );
        assert!(initial_doc.is_document);
        assert!(!initial_doc.allow_shield_bypass);

        // Plain HTTP iframe missing Sec-Fetch-Dest but carrying Referer stays subresource.
        let http_sub = resolve_request_context(
            "http://sub.example/frame",
            "http://parent.example/",
            None,
            None,
            Some("http://parent.example/"),
        );
        assert!(!http_sub.is_document);
        assert_eq!(http_sub.effective_source, "http://parent.example/");

        // Same-origin request without Referer allows shield bypass.
        let same = resolve_request_context(
            "https://site.example/app.js",
            "https://site.example/page",
            Some("script"),
            Some("same-origin"),
            None,
        );
        assert!(!same.is_document);
        assert_eq!(same.effective_source, "https://site.example/page");
        assert!(same.allow_shield_bypass);
    }

    #[test]
    fn supports_removeparam_redirect_style_actions_and_generic_cosmetics() {
        let dir = make_temp_dir("wave5b");
        let filters = dir.join("filters");
        fs::create_dir_all(&filters).unwrap();
        fs::write(
            filters.join("rules.txt"),
            concat!(
                "||strip.example^$removeparam=track\n",
                "||stub.example/ad.js$script,redirect=noopjs\n",
                "||bad.example^$all\n",
                "news.example##.promo:style(visibility: hidden !important;)\n",
                "##.generic-banner\n",
                "news.example#@#.generic-banner\n",
            ),
        )
        .unwrap();
        let mut engine = AdblockEngine::load(AdblockConfig {
            enabled: true,
            filters_dir: filters,
            shield_disabled_file: dir.join("shield_disabled.txt"),
            cache_dir: None,
            strip_cross_origin_referer: true,
            config_file: None,
        });
        engine
            .engine
            .use_resources([Resource {
                name: "noopjs".to_string(),
                aliases: vec![],
                kind: adblock::resources::ResourceType::Mime(
                    adblock::resources::MimeType::ApplicationJavascript,
                ),
                content: base64_encode_test(b"/*noop*/"),
                dependencies: vec![],
                permission: Default::default(),
            }]);

        let rm = engine.check_request_scoped(
            "https://strip.example/api?keep=1&track=abc#h",
            "https://news.example/",
            "xmlhttprequest",
            "get",
            false,
            true,
        );
        assert!(!rm.block);
        assert_eq!(
            rm.rewritten_url.as_deref(),
            Some("https://strip.example/api?keep=1#h")
        );
        assert_eq!(rm.redirect, None);

        let rm_doc = engine.check_request_scoped(
            "https://strip.example/page?keep=1&track=abc#h",
            "https://strip.example/page?keep=1&track=abc#h",
            "document",
            "get",
            true,
            false,
        );
        assert!(!rm_doc.block);
        assert_eq!(
            rm_doc.rewritten_url.as_deref(),
            Some("https://strip.example/page?keep=1#h")
        );

        assert!(
            !engine
                .check_request_scoped(
                    "https://bad.example/page",
                    "https://bad.example/page",
                    "document",
                    "get",
                    true,
                    false,
                )
                .block
        );
        assert_eq!(
            engine
                .check_request_scoped(
                    "https://strip.example/form?keep=1&track=abc",
                    "https://strip.example/form?keep=1&track=abc",
                    "document",
                    "post",
                    true,
                    false,
                )
                .rewritten_url,
            None
        );
        assert!(!is_safe_cosmetic_style_rule(".a", "background: url(https://evil.example/x);"));
        assert!(!is_safe_cosmetic_style_rule(".a", "background: u r l(https://evil.example/x);"));
        assert!(!is_safe_cosmetic_style_rule(".a", "content: '\\75rl(x)';"));
        assert!(!is_safe_cosmetic_style_rule(".a", "color: red; /* unclosed"));
        assert!(!is_safe_cosmetic_style_rule(".a{}body", "display:none;"));
        assert!(is_safe_cosmetic_style_rule(".promo", "visibility: hidden !important;"));

        let redir = engine.check_request_scoped(
            "https://stub.example/ad.js",
            "https://news.example/",
            "script",
            "get",
            false,
            true,
        );
        assert!(!redir.block);
        assert!(
            redir
                .redirect
                .as_deref()
                .is_some_and(|u| u.starts_with("data:application/javascript;base64,"))
        );

        let blocked = engine.check_request_scoped(
            "https://bad.example/x.js",
            "https://news.example/",
            "script",
            "get",
            false,
            true,
        );
        assert!(blocked.block);
        assert_eq!(blocked.redirect, None);

        let payload = engine.cosmetic_payload("https://news.example/").unwrap();
        assert_eq!(
            payload.style_rules,
            vec![(
                ".promo".to_string(),
                "visibility: hidden !important;".to_string()
            )]
        );
        assert!(
            engine
                .generic_hide_selectors(&["generic-banner".to_string()], &[], &payload.exceptions)
                .is_empty()
        );
        assert_eq!(
            engine.generic_hide_selectors(&["generic-banner".to_string()], &[], &HashSet::new()),
            vec![".generic-banner".to_string()]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    fn base64_encode_test(input: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in input.chunks(3) {
            let b0 = u32::from(chunk[0]);
            let b1 = chunk.get(1).copied().map(u32::from).unwrap_or(0);
            let b2 = chunk.get(2).copied().map(u32::from).unwrap_or(0);
            let n = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(if chunk.len() > 1 {
                TABLE[((n >> 6) & 0x3f) as usize] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                TABLE[(n & 0x3f) as usize] as char
            } else {
                '='
            });
        }
        out
    }
}
