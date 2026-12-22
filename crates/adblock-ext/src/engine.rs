use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;

const DISABLED_REFRESH_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdblockConfig {
    pub enabled: bool,
    pub filters_dir: PathBuf,
    pub shield_disabled_file: PathBuf,
}

pub fn parse_user_data(raw: &str) -> Option<AdblockConfig> {
    let mut parts = raw.split('\t');
    let enabled_raw = parts.next()?;
    let filters_dir = parts.next()?;
    let shield_disabled_file = parts.next()?;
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
    Some(AdblockConfig {
        enabled,
        filters_dir: PathBuf::from(filters_dir),
        shield_disabled_file: PathBuf::from(shield_disabled_file),
    })
}

pub struct AdblockEngine {
    enabled: bool,
    engine: Engine,
    shield_disabled_file: PathBuf,
    disabled_mtime: Option<SystemTime>,
    disabled_hosts: HashSet<String>,
    last_disabled_check: Option<Instant>,
    rule_file_count: usize,
}

impl AdblockEngine {
    pub fn load(config: AdblockConfig) -> Self {
        let (engine, rule_file_count) = if config.enabled {
            load_engine_from_dir(&config.filters_dir)
        } else {
            (Engine::default(), 0)
        };
        let mut instance = Self {
            enabled: config.enabled,
            engine,
            shield_disabled_file: config.shield_disabled_file,
            disabled_mtime: None,
            disabled_hosts: HashSet::new(),
            last_disabled_check: None,
            rule_file_count,
        };
        instance.refresh_disabled_hosts();
        instance
    }

    pub fn rule_file_count(&self) -> usize {
        self.rule_file_count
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
        if !self.enabled || source_url.is_empty() {
            return false;
        }
        // Top-level navigations/reloads refresh immediately so :shield toggles
        // apply on the very first subresource without stat-ing on every request.
        if request_url == source_url {
            self.refresh_disabled_hosts();
            return false;
        }
        self.refresh_disabled_hosts_if_stale();
        if host_from_url(source_url).is_some_and(|host| self.disabled_hosts.contains(&host)) {
            return false;
        }
        let Ok(req) = Request::new(request_url, source_url, resource_type, "get") else {
            return false;
        };
        self.engine.check_network_request(&req).should_block()
    }

    pub fn cosmetic_payload(&mut self, page_url: &str) -> Option<(Vec<String>, String)> {
        if !self.enabled || page_url.is_empty() || self.is_host_disabled(page_url) {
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

fn load_engine_from_dir(filters_dir: &Path) -> (Engine, usize) {
    let Ok(entries) = fs::read_dir(filters_dir) else {
        return (Engine::default(), 0);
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

    let mut filter_set = FilterSet::new(false);
    let mut loaded = 0usize;
    for path in files {
        match fs::read_to_string(&path) {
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
        out.push_str(
            "var r=document.head||document.documentElement;\
             if(r){\
               var s=document.getElementById(\"__browser_adblock_css\");\
               if(!s){s=document.createElement(\"style\");s.id=\"__browser_adblock_css\";r.appendChild(s);}\
               s.textContent=",
        );
        out.push_str(&escaped_css);
        out.push_str(";}");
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
        assert_eq!(enabled.filters_dir, PathBuf::from("/etc/filters"));
        assert_eq!(
            enabled.shield_disabled_file,
            PathBuf::from("/var/shield_disabled.txt")
        );

        let disabled = parse_user_data("0\t/a\t/b").unwrap();
        assert!(!disabled.enabled);

        assert!(parse_user_data("").is_none());
        assert!(parse_user_data("1\t/a").is_none());
        assert!(parse_user_data("1\t/a\t/b\textra").is_none());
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
        };
        let mut engine = AdblockEngine::load(cfg);
        assert_eq!(engine.rule_file_count(), 0);
        assert!(!engine.should_block("https://ads.example/a.js", "https://news.example/", "script"));
        assert!(engine.cosmetic_payload("https://news.example/").is_none());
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

        // Disabled engine never blocks.
        let mut disabled = AdblockEngine::load(AdblockConfig {
            enabled: false,
            filters_dir: filters,
            shield_disabled_file: shield_file,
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

        let js = build_cosmetic_js(&[".ad\"slot\nline".to_string()], "window.__ok = 1; // comment");
        assert!(js.contains("__browser_adblock_css"));
        assert!(js.contains(".ad\\\"slot\\nline{display:none!important;}"));
        assert!(js.contains("try{\nwindow.__ok = 1; // comment\n}catch(_){}"));
    }
}
