use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use adblock::resources::Resource;

const DISABLED_REFRESH_INTERVAL: Duration = Duration::from_secs(1);
const CACHE_DATA_FILENAME: &str = "engine.dat";
const CACHE_STAMP_FILENAME: &str = "engine.stamp";
const THREAT_CACHE_DATA_FILENAME: &str = "threat-engine.dat";
const THREAT_CACHE_STAMP_FILENAME: &str = "threat-engine.stamp";
const RESOURCES_FILENAME: &str = "resources.json";
const THREAT_FILTER_FILENAMES: &[&str] = &["phishing-filter.txt", "urlhaus-domains.txt"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdblockConfig {
    pub enabled: bool,
    pub filters_dir: PathBuf,
    pub shield_disabled_file: PathBuf,
    pub cache_dir: Option<PathBuf>,
    pub strip_cross_origin_referer: bool,
}

pub fn parse_user_data(raw: &str) -> Option<AdblockConfig> {
    let mut parts = raw.split('\t');
    let enabled_raw = parts.next()?;
    let filters_dir = parts.next()?;
    let shield_disabled_file = parts.next()?;
    let cache_dir = parts.next();
    let strip_referer_raw = parts.next();
    if parts.next().is_some() {
        return None;
    }
    let enabled = match enabled_raw {
        "1" => true,
        "0" => false,
        _ => return None,
    };
    if filters_dir.is_empty() || shield_disabled_file.is_empty() {
        return None;
    }
    let cache_dir = match cache_dir {
        Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
        Some(_) => return None,
        None => None,
    };
    let strip_cross_origin_referer = match strip_referer_raw {
        None | Some("1") => true,
        Some("0") => false,
        Some(_) => return None,
    };
    Some(AdblockConfig {
        enabled,
        filters_dir: PathBuf::from(filters_dir),
        shield_disabled_file: PathBuf::from(shield_disabled_file),
        cache_dir,
        strip_cross_origin_referer,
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
    disabled_mtime: Option<SystemTime>,
    disabled_hosts: HashSet<String>,
    last_disabled_check: Option<Instant>,
    rule_file_count: usize,
    resource_count: usize,
    loaded_from_cache: bool,
}

impl AdblockEngine {
    pub fn load(config: AdblockConfig) -> Self {
        let (mut engine, rule_file_count, loaded_from_cache) = if config.enabled {
            load_engine_from_cache_or_dir(&config.filters_dir, config.cache_dir.as_deref())
        } else {
            (Engine::default(), 0, false)
        };
        let resource_count = if config.enabled {
            load_and_attach_resources(&mut engine, &config.filters_dir)
        } else {
            0
        };
        let threat_engine =
            load_threat_engine_from_cache_or_dir(&config.filters_dir, config.cache_dir.as_deref());
        let cache_stamp_mtime = config
            .cache_dir
            .as_deref()
            .and_then(|dir| fs::metadata(dir.join(CACHE_STAMP_FILENAME)).ok())
            .and_then(|meta| meta.modified().ok());
        let threat_stamp_mtime = config
            .cache_dir
            .as_deref()
            .and_then(|dir| fs::metadata(dir.join(THREAT_CACHE_STAMP_FILENAME)).ok())
            .and_then(|meta| meta.modified().ok());
        let mut instance = Self {
            enabled: config.enabled,
            strip_cross_origin_referer: config.strip_cross_origin_referer,
            engine,
            threat_engine,
            filters_dir: config.filters_dir,
            cache_dir: config.cache_dir,
            cache_stamp_mtime,
            threat_stamp_mtime,
            shield_disabled_file: config.shield_disabled_file,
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

    /// Reloads the serialized adblock/threat engines if `:shield update` wrote a
    /// newer `engine.stamp` or `threat-engine.stamp` since this web process loaded.
    pub fn refresh_engine_if_updated(&mut self) {
        let Some(cache_dir) = self.cache_dir.clone() else {
            return;
        };
        if self.enabled {
            let mtime = fs::metadata(cache_dir.join(CACHE_STAMP_FILENAME))
                .ok()
                .and_then(|meta| meta.modified().ok());
            if mtime.is_some() && mtime != self.cache_stamp_mtime {
                let (mut engine, rule_file_count, loaded_from_cache) =
                    load_engine_from_cache_or_dir(&self.filters_dir, Some(&cache_dir));
                self.resource_count = load_and_attach_resources(&mut engine, &self.filters_dir);
                self.engine = engine;
                self.rule_file_count = rule_file_count;
                self.loaded_from_cache = loaded_from_cache;
                self.cache_stamp_mtime = mtime;
            }
        }
        let threat_mtime = fs::metadata(cache_dir.join(THREAT_CACHE_STAMP_FILENAME))
            .ok()
            .and_then(|meta| meta.modified().ok());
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
        let Ok(content) = fs::read_to_string(&self.shield_disabled_file) else {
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
        self.refresh_disabled_hosts();
    }

    pub fn is_host_disabled(&mut self, page_url: &str) -> bool {
        self.refresh_disabled_hosts();
        host_from_url(page_url).is_some_and(|host| self.disabled_hosts.contains(&host))
    }

    pub fn should_block(&mut self, request_url: &str, source_url: &str, resource_type: &str) -> bool {
        self.should_block_with_method(request_url, source_url, resource_type, "get")
    }

    pub fn should_block_with_method(
        &mut self,
        request_url: &str,
        source_url: &str,
        resource_type: &str,
        method: &str,
    ) -> bool {
        // Top-level navigations/reloads refresh immediately so :shield toggles
        // and :shield update apply on the very first subresource without stat-ing
        // on every request, and check the dedicated malware/phishing threat engine.
        if source_url.is_empty() || request_url == source_url {
            self.refresh_disabled_hosts();
            self.refresh_engine_if_updated();
            if is_http_or_https(request_url)
                && !host_from_url(request_url)
                    .is_some_and(|host| self.disabled_hosts.contains(&host))
                && let Ok(req) = Request::new(request_url, request_url, "document", method)
            {
                return self.threat_engine.check_network_request(&req).should_block();
            }
            return false;
        }
        self.refresh_disabled_hosts_if_stale();
        if host_from_url(source_url).is_some_and(|host| self.disabled_hosts.contains(&host)) {
            return false;
        }
        let Ok(req) = Request::new(request_url, source_url, resource_type, method) else {
            return false;
        };
        if self.threat_engine.check_network_request(&req).should_block() {
            return true;
        }
        if !self.enabled {
            return false;
        }
        self.engine.check_network_request(&req).should_block()
    }

    pub fn cosmetic_payload(&mut self, page_url: &str) -> Option<(Vec<String>, String)> {
        if !self.enabled
            || !is_http_or_https(page_url)
            || self.is_host_disabled(page_url)
        {
            return None;
        }
        let resources = self.engine.url_cosmetic_resources(page_url);
        let mut hide_selectors: Vec<String> = resources.hide_selectors.into_iter().collect();
        hide_selectors.sort();
        if hide_selectors.is_empty() && resources.injected_script.is_empty() {
            return None;
        }
        Some((hide_selectors, resources.injected_script))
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
        && let Some(engine) = try_load_cached_engine(dir, &stamp)
    {
        return (engine, files.len(), true);
    }

    let (engine, loaded) = load_engine_from_files(&files);
    (engine, loaded, false)
}

fn load_and_attach_resources(engine: &mut Engine, filters_dir: &Path) -> usize {
    let path = filters_dir.join(RESOURCES_FILENAME);
    let Ok(bytes) = fs::read(&path) else {
        return 0;
    };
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

fn try_load_cached_engine(cache_dir: &Path, expected_stamp: &str) -> Option<Engine> {
    try_load_cached_named_engine(
        cache_dir,
        CACHE_DATA_FILENAME,
        CACHE_STAMP_FILENAME,
        expected_stamp,
    )
}

fn try_load_cached_named_engine(
    cache_dir: &Path,
    data_name: &str,
    stamp_name: &str,
    expected_stamp: &str,
) -> Option<Engine> {
    let stamp_path = cache_dir.join(stamp_name);
    let data_path = cache_dir.join(data_name);
    let saved_stamp = fs::read_to_string(stamp_path).ok()?;
    if saved_stamp != expected_stamp {
        return None;
    }
    let bytes = fs::read(data_path).ok()?;
    let mut engine = Engine::default();
    engine.deserialize(&bytes).ok()?;
    Some(engine)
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
        match fs::read_to_string(path) {
            Ok(content) => {
                filter_set.add_filter_list(content, ParseOptions::default());
                loaded += 1;
            }
            Err(err) => {
                eprintln!("[adblock-ext] failed to read {}: {err}", path.display());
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
    let (Some(src), Some(dst)) = (host_from_url(source_url), host_from_url(request_url)) else {
        return false;
    };
    src != dst
}

pub fn is_http_or_https(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed
        .get(..7)
        .is_some_and(|s| s.eq_ignore_ascii_case("http://"))
        || trimmed
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
}

pub fn infer_resource_type_with_headers(
    url: &str,
    sec_fetch_dest: Option<&str>,
    accept: Option<&str>,
) -> &'static str {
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
            "empty" => {
                // `fetch()` / XHR sends `Sec-Fetch-Dest: empty`.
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
                }
                return "xmlhttprequest";
            }
            _ => {}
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
        if a.contains("application/json") {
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

pub fn build_cosmetic_js(hide_selectors: &[String], injected_script: &str) -> String {
    let mut out = String::from("(function(){");
    if !hide_selectors.is_empty() {
        let css = format!("{}{{display:none!important;}}", hide_selectors.join(","));
        let escaped_css = json_escape(&css);
        out.push_str("var __css=");
        out.push_str(&escaped_css);
        out.push_str(
            ";function __applyCss(){\
               var r=document.head||document.documentElement;\
               if(!r){return false;}\
               var s=document.getElementById(\"__browser_adblock_css\");\
               if(!s){s=document.createElement(\"style\");s.id=\"__browser_adblock_css\";r.appendChild(s);}\
               s.textContent=__css;\
               return true;\
             }\
             if(!__applyCss()){\
               document.addEventListener(\"DOMContentLoaded\",__applyCss,{once:true});\
             }",
        );
    }
    if !injected_script.trim().is_empty() {
        out.push_str("try{\n");
        out.push_str(injected_script);
        out.push_str("\n}catch(_){}");
    }
    out.push_str("})();");
    out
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
        let enabled = parse_user_data("1\t/etc/filters\t/var/shield_disabled.txt").unwrap();
        assert!(enabled.enabled);
        assert!(enabled.strip_cross_origin_referer);
        assert_eq!(enabled.filters_dir, PathBuf::from("/etc/filters"));
        assert_eq!(
            enabled.shield_disabled_file,
            PathBuf::from("/var/shield_disabled.txt")
        );
        assert_eq!(enabled.cache_dir, None);

        let with_cache =
            parse_user_data("1\t/etc/filters\t/var/shield_disabled.txt\t/var/cache/adblock")
                .unwrap();
        assert_eq!(
            with_cache.cache_dir,
            Some(PathBuf::from("/var/cache/adblock"))
        );
        assert!(with_cache.strip_cross_origin_referer);

        let no_ref =
            parse_user_data("1\t/etc/filters\t/var/shield_disabled.txt\t/var/cache/adblock\t0")
                .unwrap();
        assert!(!no_ref.strip_cross_origin_referer);

        let disabled = parse_user_data("0\t/a\t/b").unwrap();
        assert!(!disabled.enabled);

        assert!(parse_user_data("").is_none());
        assert!(parse_user_data("1\t/a").is_none());
        assert!(parse_user_data("1\t/a\t/b\t").is_none());
        assert!(parse_user_data("1\t/a\t/b\t/c\t2").is_none());
        assert!(parse_user_data("1\t/a\t/b\t/c\t1\textra").is_none());
        assert!(parse_user_data("2\t/a\t/b").is_none());
        assert!(parse_user_data("1\t\t/b").is_none());
        assert!(parse_user_data("1\t/a\t").is_none());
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
        };
        let mut engine = AdblockEngine::load(cfg);
        assert_eq!(engine.rule_file_count(), 0);
        assert!(!engine.loaded_from_cache());
        assert!(!engine.should_block("https://ads.example/a.js", "https://news.example/", "script"));
        assert!(engine.cosmetic_payload("https://news.example/").is_none());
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
        });
        assert!(!corrupt_fallback.loaded_from_cache());
        assert!(corrupt_fallback.should_block(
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
        });

        let (selectors, _) = engine.cosmetic_payload("https://news.example/article").unwrap();
        assert_eq!(selectors, vec![".ad-slot".to_string()]);
        assert!(engine.cosmetic_payload("https://other.example/").is_none());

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
            infer_resource_type_with_headers("https://example.com/bundle", Some("script"), None),
            "script"
        );
        assert_eq!(
            infer_resource_type_with_headers("https://example.com/api/ad", Some("empty"), None),
            "xmlhttprequest"
        );
        assert_eq!(
            infer_resource_type_with_headers("https://ads.example/frame", Some("iframe"), None),
            "subdocument"
        );
        assert_eq!(
            infer_resource_type_with_headers(
                "https://cdn.example/pixel",
                None,
                Some("image/webp,image/*")
            ),
            "image"
        );
        assert_eq!(
            infer_resource_type_with_headers(
                "https://example.com/feed",
                None,
                Some("application/json")
            ),
            "xmlhttprequest"
        );

        let js = build_cosmetic_js(&[".ad\"slot\nline".to_string()], "window.__ok = 1; // comment");
        assert!(js.contains("__browser_adblock_css"));
        assert!(js.contains(".ad\\\"slot\\nline{display:none!important;}"));
        assert!(js.contains("DOMContentLoaded"));
        assert!(js.contains("try{\nwindow.__ok = 1; // comment\n}catch(_){}"));
        assert!(is_cross_origin("https://news.example/a", "https://tracker.example/b"));
        assert!(!is_cross_origin("https://news.example/a", "https://News.Example/b"));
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

        // Explicit per-host :shield off bypasses false positives.
        fs::write(&shield_file, "evil-phish.example\n").unwrap();
        let f = fs::File::options().write(true).open(&shield_file).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(1_800_000_010)).unwrap();
        drop(f);
        assert!(!engine.should_block(
            "https://evil-phish.example/login",
            "https://evil-phish.example/login",
            "document"
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
