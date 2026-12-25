use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use crate::fs_sec::set_unix_mode_nofollow;
use crate::history::{MAX_BOOKMARK_TITLE_LEN, session_url};

const MAX_PLACES_COPY_BYTES: u64 = 256 * 1024 * 1024;
const MAX_IMPORT_ROWS: usize = 10_000;
const MAX_URL_LEN: usize = 4096;
const MAX_TITLE_LEN: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedEntry {
    pub url: String,
    pub title: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FirefoxImport {
    pub bookmarks: Vec<ImportedEntry>,
    pub history: Vec<ImportedEntry>,
}

/// Locates Firefox's `places.sqlite` from an optional explicit path (either a
/// profile directory or `places.sqlite` file) or by reading `profiles.ini`.
pub fn resolve_firefox_places_path(explicit: Option<&str>) -> Result<PathBuf, String> {
    if let Some(raw) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        let expanded = expand_tilde(raw);
        let candidate = if fs::symlink_metadata(&expanded).is_ok_and(|m| m.is_dir()) {
            expanded.join("places.sqlite")
        } else {
            expanded
        };
        if candidate.file_name().and_then(|n| n.to_str()) != Some("places.sqlite") {
            return Err("Expected a Firefox profile directory or places.sqlite path".into());
        }
        verify_regular_source(&candidate)?;
        return Ok(candidate);
    }

    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set; pass a Firefox profile path to :import firefox".to_string())?;
    for root in [
        home.join(".mozilla/firefox"),
        home.join(".config/mozilla/firefox"),
    ] {
        let ini_path = root.join("profiles.ini");
        if !fs::symlink_metadata(&ini_path).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let ini = fs::read_to_string(&ini_path)
            .map_err(|err| format!("Failed to read {}: {err}", ini_path.display()))?;
        let rel = select_default_profile_path(&ini)
            .ok_or_else(|| "Could not determine default Firefox profile; pass a path explicitly".to_string())?;
        let profile_dir = if rel.is_absolute {
            PathBuf::from(rel.path)
        } else {
            root.join(rel.path)
        };
        let places = profile_dir.join("places.sqlite");
        verify_regular_source(&places)?;
        return Ok(places);
    }
    Err("No Firefox profile found; pass a profile directory or places.sqlite path".into())
}

struct ProfilePath {
    path: String,
    is_absolute: bool,
}

fn select_default_profile_path(ini: &str) -> Option<ProfilePath> {
    let mut install_default: Option<String> = None;
    let mut default_flag_profile: Option<ProfilePath> = None;
    let mut all_profiles: Vec<ProfilePath> = Vec::new();

    let mut section = String::new();
    let mut cur_path: Option<String> = None;
    let mut cur_rel = true;
    let mut cur_default = false;

    let flush = |section: &str,
                 cur_path: &mut Option<String>,
                 cur_rel: &mut bool,
                 cur_default: &mut bool,
                 default_flag: &mut Option<ProfilePath>,
                 all: &mut Vec<ProfilePath>| {
        if section.starts_with("Profile")
            && let Some(path) = cur_path.take()
        {
            let entry = ProfilePath {
                path: path.clone(),
                is_absolute: !*cur_rel,
            };
            if *cur_default && default_flag.is_none() {
                *default_flag = Some(ProfilePath {
                    path,
                    is_absolute: !*cur_rel,
                });
            }
            all.push(entry);
        }
        *cur_path = None;
        *cur_rel = true;
        *cur_default = false;
    };

    for raw_line in ini.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            flush(
                &section,
                &mut cur_path,
                &mut cur_rel,
                &mut cur_default,
                &mut default_flag_profile,
                &mut all_profiles,
            );
            section = name.trim().to_string();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if section.starts_with("Install") && key == "Default" && install_default.is_none() && !val.is_empty() {
            install_default = Some(val.to_string());
        } else if section.starts_with("Profile") {
            match key {
                "Path" if !val.is_empty() => cur_path = Some(val.to_string()),
                "IsRelative" => cur_rel = val != "0",
                "Default" => cur_default = val == "1",
                _ => {}
            }
        }
    }
    flush(
        &section,
        &mut cur_path,
        &mut cur_rel,
        &mut cur_default,
        &mut default_flag_profile,
        &mut all_profiles,
    );

    if let Some(path) = install_default {
        return Some(ProfilePath {
            path,
            is_absolute: false,
        });
    }
    if default_flag_profile.is_some() {
        return default_flag_profile;
    }
    if all_profiles.len() == 1 {
        all_profiles.pop()
    } else {
        None
    }
}

fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    if raw == "~"
        && let Some(home) = env::var_os("HOME")
    {
        return PathBuf::from(home);
    }
    PathBuf::from(raw)
}

fn verify_regular_source(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|_| format!("Cannot access {}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("Refusing non-regular file or symlink: {}", path.display()));
    }
    if meta.len() > MAX_PLACES_COPY_BYTES {
        return Err(format!(
            "places.sqlite exceeds {} MiB safety limit",
            MAX_PLACES_COPY_BYTES / (1024 * 1024)
        ));
    }
    Ok(())
}

fn copy_regular_capped(src: &Path, dst: &Path) -> Result<(), String> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let input = opts
        .open(src)
        .map_err(|err| format!("Failed to open {}: {err}", src.display()))?;
    let meta = input
        .metadata()
        .map_err(|err| format!("Failed to stat {}: {err}", src.display()))?;
    if !meta.is_file() {
        return Err(format!("Refusing non-regular source: {}", src.display()));
    }
    let mut out_opts = fs::OpenOptions::new();
    out_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        out_opts.mode(0o600);
        let mut output = out_opts
            .open(dst)
            .map_err(|err| format!("Failed to create snapshot copy: {err}"))?;
        let copied = io::copy(&mut input.take(MAX_PLACES_COPY_BYTES + 1), &mut output)
            .map_err(|err| format!("Failed to copy {}: {err}", src.display()))?;
        if copied > MAX_PLACES_COPY_BYTES {
            return Err("places.sqlite snapshot exceeded size limit".into());
        }
        let _ = output.set_permissions(fs::Permissions::from_mode(0o600));
        let _ = output.flush();
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let mut output = out_opts
            .open(dst)
            .map_err(|err| format!("Failed to create snapshot copy: {err}"))?;
        let copied = io::copy(&mut input.take(MAX_PLACES_COPY_BYTES + 1), &mut output)
            .map_err(|err| format!("Failed to copy {}: {err}", src.display()))?;
        if copied > MAX_PLACES_COPY_BYTES {
            return Err("places.sqlite snapshot exceeded size limit".into());
        }
        let _ = output.flush();
        Ok(())
    }
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "places.sqlite".into());
    name.push(suffix);
    path.with_file_name(name)
}

/// Copies `places.sqlite` (plus optional `-wal`/`-shm` sidecars) into a private
/// temporary directory, reads only bookmarks and history read-only, and removes
/// the temporary snapshot before returning. Never touches credentials or modifies
/// Firefox's live database.
pub fn read_firefox_places(places_path: &Path) -> Result<FirefoxImport, String> {
    verify_regular_source(places_path)?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir = env::temp_dir().join(format!(
        "vim-browser-ff-import-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir(&tmp_dir)
        .map_err(|err| format!("Failed to create temporary import dir: {err}"))?;
    let _ = set_unix_mode_nofollow(&tmp_dir, 0o700);
    let _guard = TempDirGuard(tmp_dir.clone());

    let snapshot = tmp_dir.join("places.sqlite");
    copy_regular_capped(places_path, &snapshot)?;
    for suffix in ["-wal", "-shm"] {
        let src_sidecar = sidecar_path(places_path, suffix);
        if let Ok(meta) = fs::symlink_metadata(&src_sidecar) {
            if !meta.is_file() {
                return Err(format!(
                    "Refusing symlinked or non-regular sidecar: {}",
                    src_sidecar.display()
                ));
            }
            copy_regular_capped(&src_sidecar, &sidecar_path(&snapshot, suffix))?;
        }
    }

    // Open only the disposable temp snapshot so SQLite can read an uncheckpointed -wal
    // even when -shm is absent, without ever touching Firefox's live database.
    let conn = Connection::open(&snapshot)
        .map_err(|err| format!("Failed to open Firefox places snapshot: {err}"))?;
    read_places_conn(&conn)
}

fn read_places_conn(conn: &Connection) -> Result<FirefoxImport, String> {
    let mut bookmarks = Vec::new();
    let mut seen_bm = HashSet::new();
    let mut bm_stmt = conn
        .prepare(
            "SELECT p.url, COALESCE(NULLIF(b.title, ''), p.title, ''), COALESCE(b.dateAdded, 0) / 1000000
             FROM moz_bookmarks b
             JOIN moz_places p ON b.fk = p.id
             WHERE b.type = 1
             ORDER BY COALESCE(b.dateAdded, 0) DESC",
        )
        .map_err(|err| format!("Invalid Firefox bookmarks schema: {err}"))?;
    let bm_rows = bm_stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(|err| format!("Failed to query Firefox bookmarks: {err}"))?;
    for row in bm_rows {
        let (url, title, ts) = row.map_err(|err| format!("Failed to read bookmark row: {err}"))?;
        let trimmed = url.trim();
        if trimmed.len() > MAX_URL_LEN || !session_url(trimmed) || !seen_bm.insert(trimmed.to_string()) {
            continue;
        }
        bookmarks.push(ImportedEntry {
            url: trimmed.to_string(),
            title: title.chars().take(MAX_BOOKMARK_TITLE_LEN).collect(),
            timestamp: ts.max(0),
        });
    }

    let mut history = Vec::new();
    let mut seen_hist = HashSet::new();
    let mut hist_stmt = conn
        .prepare(
            "SELECT p.url, COALESCE(p.title, ''), COALESCE(p.last_visit_date, 0) / 1000000
             FROM moz_places p
             WHERE p.visit_count > 0
             ORDER BY COALESCE(p.last_visit_date, 0) DESC
             LIMIT ?1",
        )
        .map_err(|err| format!("Invalid Firefox history schema: {err}"))?;
    let hist_rows = hist_stmt
        .query_map([MAX_IMPORT_ROWS as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(|err| format!("Failed to query Firefox history: {err}"))?;
    for row in hist_rows {
        let (url, title, ts) = row.map_err(|err| format!("Failed to read history row: {err}"))?;
        let trimmed = url.trim();
        if trimmed.len() > MAX_URL_LEN || !session_url(trimmed) || !seen_hist.insert(trimmed.to_string()) {
            continue;
        }
        history.push(ImportedEntry {
            url: trimmed.to_string(),
            title: title.chars().take(MAX_TITLE_LEN).collect(),
            timestamp: ts.max(0),
        });
    }

    Ok(FirefoxImport { bookmarks, history })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_profiles_ini_install_default_flag_and_single_profile() {
        let with_install = "\
[Install4F96D1932A9F858E]
Default=abc123.default-release
Locked=1

[Profile0]
Name=default
IsRelative=1
Path=old.default
Default=1
";
        let picked = select_default_profile_path(with_install).unwrap();
        assert_eq!(picked.path, "abc123.default-release");
        assert!(!picked.is_absolute);

        let with_flag = "\
[Profile0]
Name=custom
IsRelative=0
Path=/srv/ff-profile
Default=1
";
        let picked = select_default_profile_path(with_flag).unwrap();
        assert_eq!(picked.path, "/srv/ff-profile");
        assert!(picked.is_absolute);

        let ambiguous = "\
[Profile0]
Path=one
[Profile1]
Path=two
";
        assert!(select_default_profile_path(ambiguous).is_none());
    }

    #[test]
    fn reads_snapshot_copy_filters_unsafe_urls_and_rejects_symlinks() {
        let base = env::temp_dir().join(format!("browser-core-ff-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let places = base.join("places.sqlite");

        let conn = Connection::open(&places).unwrap();
        conn.execute_batch(
            "CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INTEGER, last_visit_date INTEGER);
             CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, type INTEGER, fk INTEGER, title TEXT, dateAdded INTEGER);
             INSERT INTO moz_places VALUES (1, 'https://rust-lang.org/', 'Rust', 4, 1700000000000000);
             INSERT INTO moz_places VALUES (2, 'https://example.com/page', 'Example Page', 2, 1700000100000000);
             INSERT INTO moz_places VALUES (3, 'javascript:alert(1)', 'Bad', 5, 1700000200000000);
             INSERT INTO moz_places VALUES (4, 'place:sort=8', 'Recent', 0, 0);
             INSERT INTO moz_bookmarks VALUES (1, 1, 1, 'Rust Lang', 1700000000000000);
             INSERT INTO moz_bookmarks VALUES (2, 1, 2, '', 1700000100000000);
             INSERT INTO moz_bookmarks VALUES (3, 1, 3, 'Evil', 1700000200000000);
             INSERT INTO moz_bookmarks VALUES (4, 2, NULL, 'Folder', 1700000000000000);",
        )
        .unwrap();
        drop(conn);

        let data = read_firefox_places(&places).unwrap();
        assert_eq!(data.bookmarks.len(), 2);
        assert_eq!(data.bookmarks[0].url, "https://example.com/page");
        assert_eq!(data.bookmarks[0].title, "Example Page");
        assert_eq!(data.bookmarks[1].url, "https://rust-lang.org/");
        assert_eq!(data.bookmarks[1].title, "Rust Lang");
        assert_eq!(data.history.len(), 2);
        assert_eq!(data.history[0].url, "https://example.com/page");
        assert_eq!(data.history[1].url, "https://rust-lang.org/");

        let symlink = base.join("places-link.sqlite");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&places, &symlink).unwrap();
            assert!(verify_regular_source(&symlink).is_err());
        }
        let _ = fs::remove_dir_all(&base);
    }
}
