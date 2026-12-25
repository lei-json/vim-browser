use std::collections::BTreeMap;
use std::env;
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::url::default_search_bangs;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContainerId(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainerError {
    Empty,
    TooLong,
    InvalidChars(String),
    PathTraversal(String),
}

impl fmt::Display for ContainerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ContainerError::Empty => f.write_str("container id cannot be empty"),
            ContainerError::TooLong => f.write_str("container id cannot exceed 64 characters"),
            ContainerError::InvalidChars(raw) => {
                write!(f, "container id '{raw}' contains invalid characters")
            }
            ContainerError::PathTraversal(raw) => {
                write!(f, "container id '{raw}' cannot be a path segment")
            }
        }
    }
}

impl Error for ContainerError {}

impl ContainerId {
    pub fn new(raw: &str) -> Result<Self, ContainerError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(ContainerError::Empty);
        }
        if trimmed.len() > 64 {
            return Err(ContainerError::TooLong);
        }
        if trimmed == "." || trimmed == ".." || trimmed.starts_with('.') || trimmed.contains("..") {
            return Err(ContainerError::PathTraversal(trimmed.to_string()));
        }
        if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
            return Err(ContainerError::PathTraversal(trimmed.to_string()));
        }
        if !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(ContainerError::InvalidChars(trimmed.to_string()));
        }
        Ok(Self(trimmed.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for ContainerId {
    fn default() -> Self {
        Self("default".to_string())
    }
}

impl fmt::Display for ContainerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CookiePolicy {
    #[default]
    Itp,
    BlockThirdParty,
    BlockAll,
}

impl CookiePolicy {
    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase().replace('-', "_");
        match normalized.as_str() {
            "itp" => Some(Self::Itp),
            "block_third_party" => Some(Self::BlockThirdParty),
            "block_all" => Some(Self::BlockAll),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Itp => "itp",
            Self::BlockThirdParty => "block_third_party",
            Self::BlockAll => "block_all",
        }
    }
}

impl fmt::Display for CookiePolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub home_url: String,
    pub default_container: ContainerId,
    pub leader: String,
    pub firefox_defaults: bool,
    pub quit_shortcut: bool,
    pub auto_update_filters: bool,
    pub spellcheck: bool,
    pub autoplay: bool,
    pub js_enabled: bool,
    pub block_enabled: bool,
    pub strip_tracking: bool,
    pub https_only: bool,
    pub cookie_block_hosts: Vec<String>,
    pub cookie_policy: CookiePolicy,
    pub webrtc_enabled: bool,
    pub media_stream_enabled: bool,
    pub webgl_enabled: bool,
    pub encrypted_media_enabled: bool,
    pub strip_cross_origin_referer: bool,
    pub clear_data_on_exit: bool,
    pub restore_session: bool,
    pub hibernate_after_secs: u32,
    pub search_url_template: String,
    pub search_bangs: BTreeMap<String, String>,
    pub password_provider: String,
    pub password_db: Option<String>,
    pub password_command: Option<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            home_url: "about:blank".to_string(),
            default_container: ContainerId::default(),
            leader: " ".to_string(),
            firefox_defaults: true,
            quit_shortcut: true,
            auto_update_filters: false,
            spellcheck: false,
            autoplay: false,
            js_enabled: true,
            block_enabled: true,
            strip_tracking: true,
            https_only: true,
            cookie_block_hosts: Vec::new(),
            cookie_policy: CookiePolicy::default(),
            webrtc_enabled: false,
            media_stream_enabled: false,
            webgl_enabled: true,
            encrypted_media_enabled: true,
            strip_cross_origin_referer: true,
            clear_data_on_exit: false,
            restore_session: true,
            hibernate_after_secs: 0,
            search_url_template: "https://duckduckgo.com/?q={query}".to_string(),
            search_bangs: default_search_bangs(),
            password_provider: "auto".to_string(),
            password_db: None,
            password_command: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerDirs {
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XdgPaths {
    pub config_dir: PathBuf,
    pub init_lua: PathBuf,
    pub filters_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub filter_store_dir: PathBuf,
    pub adblock_cache_dir: PathBuf,
    pub plugins_dir: PathBuf,
    pub extensions_dir: PathBuf,
    pub history_db: PathBuf,
    pub shield_disabled_file: PathBuf,
    pub downloads_dir: PathBuf,
}

impl XdgPaths {
    pub fn from_env() -> Self {
        let home = env::var_os("HOME").map(PathBuf::from);
        let config_base = env_dir("XDG_CONFIG_HOME")
            .or_else(|| home.as_ref().map(|h| h.join(".config")))
            .unwrap_or_else(|| PathBuf::from(".config"));
        let data_base = env_dir("XDG_DATA_HOME")
            .or_else(|| home.as_ref().map(|h| h.join(".local/share")))
            .unwrap_or_else(|| PathBuf::from(".local/share"));
        let cache_base = env_dir("XDG_CACHE_HOME")
            .or_else(|| home.as_ref().map(|h| h.join(".cache")))
            .unwrap_or_else(|| PathBuf::from(".cache"));
        let downloads_dir = env_dir("XDG_DOWNLOAD_DIR")
            .or_else(|| home.as_ref().map(|h| h.join("Downloads")));

        let mut paths = Self::from_base_dirs(
            config_base.join("vim-browser"),
            data_base.join("vim-browser"),
            cache_base.join("vim-browser"),
        );
        if let Some(dir) = downloads_dir {
            paths.downloads_dir = dir;
        }
        paths
    }

    pub fn from_base_dirs(config_dir: PathBuf, data_dir: PathBuf, cache_dir: PathBuf) -> Self {
        let init_lua = config_dir.join("init.lua");
        let filters_dir = config_dir.join("filters");
        let plugins_dir = data_dir.join("plugins");
        let extensions_dir = data_dir.join("extensions");
        let history_db = data_dir.join("history.sqlite3");
        let shield_disabled_file = data_dir.join("shield").join("shield_disabled.txt");
        let filter_store_dir = cache_dir.join("filters");
        let adblock_cache_dir = cache_dir.join("adblock");
        let downloads_dir = data_dir.join("downloads");
        Self {
            config_dir,
            init_lua,
            filters_dir,
            data_dir,
            cache_dir,
            filter_store_dir,
            adblock_cache_dir,
            plugins_dir,
            extensions_dir,
            history_db,
            shield_disabled_file,
            downloads_dir,
        }
    }

    pub fn container_dirs(&self, container: &ContainerId) -> ContainerDirs {
        ContainerDirs {
            data_dir: self.data_dir.join("containers").join(container.as_str()),
            cache_dir: self.cache_dir.join("containers").join(container.as_str()),
        }
    }

    /// Returns `<config_dir>/lua` plus `<plugins_dir>/<plugin>/lua` directories that exist.
    pub fn lua_search_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        let user_lua = self.config_dir.join("lua");
        dirs.push(user_lua);

        let mut plugin_dirs = Vec::new();
        if let Ok(entries) = fs::read_dir(&self.plugins_dir) {
            for entry in entries.flatten() {
                let candidate = entry.path().join("lua");
                if candidate.is_dir() {
                    plugin_dirs.push(candidate);
                }
            }
        }
        plugin_dirs.sort();
        dirs.extend(plugin_dirs);
        dirs
    }
}

fn env_dir(name: &str) -> Option<PathBuf> {
    let val = env::var_os(name)?;
    if val.is_empty() {
        return None;
    }
    let path = PathBuf::from(val);
    if Path::new(&path).is_absolute() {
        Some(path)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_container_ids() {
        assert_eq!(ContainerId::new("work").unwrap().as_str(), "work");
        assert_eq!(ContainerId::new("dev-01_a.b").unwrap().as_str(), "dev-01_a.b");
        assert!(ContainerId::new("").is_err());
        assert!(ContainerId::new("   ").is_err());
        assert!(ContainerId::new("..").is_err());
        assert!(ContainerId::new(".").is_err());
        assert!(ContainerId::new(".hidden").is_err());
        assert!(ContainerId::new("a..b").is_err());
        assert!(ContainerId::new("a/b").is_err());
        assert!(ContainerId::new("a\\b").is_err());
        assert!(ContainerId::new("bad name").is_err());
    }

    #[test]
    fn computes_container_and_plugin_paths() {
        let base = env::temp_dir().join(format!("browser-core-paths-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let paths = XdgPaths::from_base_dirs(
            base.join("config"),
            base.join("data"),
            base.join("cache"),
        );
        fs::create_dir_all(paths.plugins_dir.join("beta/lua")).unwrap();
        fs::create_dir_all(paths.plugins_dir.join("alpha/lua")).unwrap();
        fs::create_dir_all(paths.plugins_dir.join("no-lua")).unwrap();

        let work = ContainerId::new("work").unwrap();
        let dirs = paths.container_dirs(&work);
        assert_eq!(dirs.data_dir, base.join("data/containers/work"));
        assert_eq!(dirs.cache_dir, base.join("cache/containers/work"));
        assert_eq!(paths.filters_dir, base.join("config/filters"));
        assert_eq!(paths.filter_store_dir, base.join("cache/filters"));
        assert_eq!(paths.extensions_dir, base.join("data/extensions"));
        assert_eq!(
            paths.shield_disabled_file,
            base.join("data/shield/shield_disabled.txt")
        );
        assert_eq!(paths.downloads_dir, base.join("data/downloads"));

        let lua_dirs = paths.lua_search_dirs();
        assert_eq!(
            lua_dirs,
            vec![
                base.join("config/lua"),
                base.join("data/plugins/alpha/lua"),
                base.join("data/plugins/beta/lua"),
            ]
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_cookie_policy_and_roundtrips() {
        assert_eq!(CookiePolicy::default(), CookiePolicy::Itp);
        for (raw, expected) in [
            ("itp", CookiePolicy::Itp),
            ("ITP", CookiePolicy::Itp),
            ("block_third_party", CookiePolicy::BlockThirdParty),
            ("block-third-party", CookiePolicy::BlockThirdParty),
            ("block_all", CookiePolicy::BlockAll),
            ("block-all", CookiePolicy::BlockAll),
        ] {
            assert_eq!(CookiePolicy::parse(raw), Some(expected), "raw={raw}");
        }
        assert_eq!(CookiePolicy::Itp.as_str(), "itp");
        assert_eq!(CookiePolicy::BlockThirdParty.as_str(), "block_third_party");
        assert_eq!(CookiePolicy::BlockAll.as_str(), "block_all");
        assert_eq!(CookiePolicy::parse("allow_all"), None);
    }
}
