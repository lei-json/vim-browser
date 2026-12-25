use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Result, params};

use crate::command::{MAX_ZOOM, MIN_ZOOM};
use crate::config::ContainerId;
use crate::filters::parse_origin;
use crate::fs_sec::{ensure_private_dir, set_unix_mode_nofollow, sidecar_path};

pub const MAX_BOOKMARK_TITLE_LEN: usize = 512;

fn db_sidecar(path: &Path, suffix: &str) -> PathBuf {
    sidecar_path(path, suffix, "history.sqlite3")
}

#[cfg(unix)]
fn reject_symlink(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(rusqlite::Error::InvalidPath(
            path.to_path_buf(),
        )),
        _ => Ok(()),
    }
}

#[cfg(unix)]
fn preopen_private_db(path: &Path) -> Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    reject_symlink(path)?;
    for suffix in ["-wal", "-shm"] {
        reject_symlink(&db_sidecar(path, suffix))?;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| rusqlite::Error::InvalidPath(path.to_path_buf()))?;
    let meta = file
        .metadata()
        .map_err(|_| rusqlite::Error::InvalidPath(path.to_path_buf()))?;
    if !meta.is_file() {
        return Err(rusqlite::Error::InvalidPath(path.to_path_buf()));
    }
    let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub visited_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookmarkEntry {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub created_at: i64,
}

impl BookmarkEntry {
    fn from_row(row: &rusqlite::Row<'_>) -> Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            url: row.get(1)?,
            title: row.get(2)?,
            created_at: row.get(3)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTab {
    pub url: String,
    pub title: String,
    pub container: ContainerId,
    pub active: bool,
    pub pinned: bool,
    pub back: Vec<String>,
    pub forward: Vec<String>,
    pub scroll_y: i32,
}

pub fn session_url(url: &str) -> bool {
    url.len() <= 4096 && !url.chars().any(char::is_control)
        && url.split_once("://").is_some_and(|(scheme, rest)| {
            matches!(scheme, "http" | "https")
                && !rest.split(['/', '?', '#']).next().unwrap_or_default().contains('@')
                && parse_origin(url).is_some()
        })
}

pub fn is_valid_session_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && !matches!(
            name.to_ascii_lowercase().as_str(),
            "clear" | "save" | "load" | "list" | "delete"
        )
}

fn clean_nav_urls(entries: impl IntoIterator<Item = String>) -> Vec<String> {
    entries
        .into_iter()
        .filter(|u| session_url(u))
        .take(50)
        .collect()
}

fn encode_navigation(back: &[String], forward: &[String], scroll_y: i32) -> Option<String> {
    let back = clean_nav_urls(back.iter().cloned());
    let forward = clean_nav_urls(forward.iter().cloned());
    serde_json::to_string(&(back, forward, scroll_y.max(0))).ok()
}

fn decode_navigation(raw: Option<String>) -> (Vec<String>, Vec<String>, i32) {
    let (back, forward, scroll_y) = raw
        .and_then(|s| serde_json::from_str::<(Vec<String>, Vec<String>, i32)>(&s).ok())
        .unwrap_or_default();
    (clean_nav_urls(back), clean_nav_urls(forward), scroll_y.max(0))
}

fn write_session_rows(
    tx: &rusqlite::Transaction<'_>,
    insert_sql: &str,
    scope: rusqlite::types::Value,
    tabs: &[SessionTab],
) -> Result<()> {
    let mut stmt = tx.prepare(insert_sql)?;
    for (idx, tab) in tabs.iter().enumerate() {
        let trimmed = tab.url.trim();
        let url = if trimmed.eq_ignore_ascii_case("about:blank") {
            "about:blank"
        } else if session_url(trimmed) {
            trimmed
        } else {
            continue;
        };
        stmt.execute(params![
            scope,
            idx as i64,
            url,
            tab.title,
            tab.container.as_str(),
            i64::from(tab.active),
            tab.pinned,
            encode_navigation(&tab.back, &tab.forward, tab.scroll_y),
        ])?;
    }
    Ok(())
}

fn build_session_tab(
    url: String,
    title: String,
    raw_container: String,
    active: bool,
    pinned: bool,
    (back, forward, scroll_y): (Vec<String>, Vec<String>, i32),
) -> Option<SessionTab> {
    let container = ContainerId::new(&raw_container).ok()?;
    Some(SessionTab {
        url,
        title,
        container,
        active,
        pinned,
        back,
        forward,
        scroll_y,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkPosition {
    pub url: String,
    pub container: ContainerId,
    pub scroll_y: i32,
}

pub struct HistoryStore {
    conn: Connection,
    persistent: bool,
}

impl HistoryStore {
    pub fn is_persistent(&self) -> bool {
        self.persistent
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = ensure_private_dir(parent);
        }
        #[cfg(unix)]
        preopen_private_db(path)?;
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA busy_timeout = 5000; PRAGMA secure_delete = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;",
        )?;
        let store = Self {
            conn,
            persistent: true,
        };
        store.init_schema()?;
        let _ = set_unix_mode_nofollow(path, 0o600);
        for suffix in ["-wal", "-shm"] {
            let sidecar = db_sidecar(path, suffix);
            if sidecar.symlink_metadata().is_ok() {
                let _ = set_unix_mode_nofollow(&sidecar, 0o600);
            }
        }
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch("PRAGMA secure_delete = ON; PRAGMA journal_mode = WAL;")?;
        let store = Self {
            conn,
            persistent: false,
        };
        store.init_schema()?;
        Ok(store)
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                url TEXT NOT NULL,
                title TEXT NOT NULL DEFAULT '',
                visited_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_history_visited_at ON history(visited_at DESC);
            CREATE TABLE IF NOT EXISTS command_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                cmd TEXT NOT NULL UNIQUE,
                run_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS bookmarks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                url TEXT NOT NULL UNIQUE,
                title TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS marks (
                name TEXT PRIMARY KEY NOT NULL CHECK(name GLOB '[A-Z]'),
                url TEXT NOT NULL,
                container TEXT NOT NULL,
                scroll_y INTEGER NOT NULL CHECK(scroll_y >= 0)
            );
            CREATE TABLE IF NOT EXISTS named_sessions (
                name TEXT NOT NULL,
                position INTEGER NOT NULL,
                url TEXT NOT NULL,
                title TEXT NOT NULL DEFAULT '',
                container TEXT NOT NULL,
                is_active INTEGER NOT NULL DEFAULT 0,
                pinned INTEGER NOT NULL DEFAULT 0,
                navigation TEXT,
                PRIMARY KEY (name, position)
            );
            CREATE TABLE IF NOT EXISTS shield_disabled_hosts (
                host TEXT PRIMARY KEY
            );
            CREATE TABLE IF NOT EXISTS site_permissions (
                host TEXT NOT NULL,
                kind TEXT NOT NULL,
                PRIMARY KEY (host, kind)
            );
            CREATE TABLE IF NOT EXISTS site_zoom (
                host TEXT PRIMARY KEY,
                zoom REAL NOT NULL
            );",
        )?;
        self.ensure_session_tabs_schema()
    }

    fn ensure_session_tabs_schema(&self) -> Result<()> {
        let mut stmt = self.conn.prepare("PRAGMA table_info(session_tabs)")?;
        let columns: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<_>>()?;
        drop(stmt);

        if columns.is_empty() {
            self.conn.execute_batch(
                "CREATE TABLE session_tabs (
                    window_id INTEGER NOT NULL,
                    position INTEGER NOT NULL,
                    url TEXT NOT NULL,
                    title TEXT NOT NULL DEFAULT '',
                    container TEXT NOT NULL,
                    is_active INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY (window_id, position)
                );",
            )?;
        } else if !columns.iter().any(|col| col == "window_id") {
            let tx = self.conn.unchecked_transaction()?;
            tx.execute_batch(
                "DROP TABLE IF EXISTS session_tabs_new;
                CREATE TABLE session_tabs_new (
                    window_id INTEGER NOT NULL,
                    position INTEGER NOT NULL,
                    url TEXT NOT NULL,
                    title TEXT NOT NULL DEFAULT '',
                    container TEXT NOT NULL,
                    is_active INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY (window_id, position)
                );
                INSERT INTO session_tabs_new (window_id, position, url, title, container, is_active)
                SELECT 1, position, url, title, container, is_active
                FROM session_tabs;
                DROP TABLE session_tabs;
                ALTER TABLE session_tabs_new RENAME TO session_tabs;",
            )?;
            tx.commit()?;
        }
        if !columns.iter().any(|col| col == "pinned") {
            self.conn.execute_batch("ALTER TABLE session_tabs ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;")?;
        }
        if !columns.iter().any(|col| col == "navigation") {
            self.conn.execute_batch("ALTER TABLE session_tabs ADD COLUMN navigation TEXT;")?;
        }
        Ok(())
    }

    pub fn record_visit(&self, url: &str, title: &str) -> Result<()> {
        const MAX_URL_LEN: usize = 4096;
        const MAX_TITLE_LEN: usize = 512;
        const MAX_HISTORY_ROWS: i64 = 10_000;
        let trimmed = url.trim();
        if trimmed.is_empty() || trimmed == "about:blank" || trimmed.len() > MAX_URL_LEN {
            return Ok(());
        }
        let capped_title: String = title.chars().take(MAX_TITLE_LEN).collect();
        self.conn.execute(
            "INSERT INTO history (url, title, visited_at) VALUES (?1, ?2, ?3)",
            params![trimmed, capped_title, unix_now()],
        )?;
        self.conn.execute(
            "DELETE FROM history WHERE id NOT IN (SELECT id FROM history ORDER BY id DESC LIMIT ?1)",
            params![MAX_HISTORY_ROWS],
        )?;
        Ok(())
    }

    pub fn set_mark(&self, name: char, position: &MarkPosition) -> Result<()> {
        if !name.is_ascii_uppercase() || !session_url(&position.url) || position.scroll_y < 0 {
            return Err(rusqlite::Error::InvalidParameterName("invalid global mark".into()));
        }
        self.conn.execute(
            "INSERT INTO marks (name, url, container, scroll_y) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(name) DO UPDATE SET url=excluded.url,
             container=excluded.container, scroll_y=excluded.scroll_y",
            params![name.to_string(), position.url, position.container.as_str(), position.scroll_y],
        )?;
        Ok(())
    }

    pub fn marks(&self) -> Result<BTreeMap<char, MarkPosition>> {
        let mut stmt = self.conn.prepare("SELECT name, url, container, scroll_y FROM marks")?;
        let mut rows = stmt.query([])?;
        let mut marks = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let url: String = row.get(1)?;
            let container = ContainerId::new(&row.get::<_, String>(2)?);
            let scroll_y: i32 = row.get(3)?;
            if let Ok(name) = name.parse::<char>() && name.is_ascii_uppercase()
                && session_url(&url) && let Ok(container) = container && scroll_y >= 0
            {
                marks.insert(name, MarkPosition { url, container, scroll_y });
            }
        }
        Ok(marks)
    }

    pub fn delete_marks(&self, names: &str) -> Result<usize> {
        self.conn.execute("DELETE FROM marks WHERE instr(?1, name) > 0", [names])
    }

    pub fn add_bookmark(&self, url: &str, title: &str) -> Result<()> {
        const MAX_URL_LEN: usize = 4096;
        let trimmed = url.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_URL_LEN {
            return Ok(());
        }
        let capped_title: String = title.chars().take(MAX_BOOKMARK_TITLE_LEN).collect();
        self.conn.execute(
            "INSERT INTO bookmarks (url, title, created_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(url) DO UPDATE SET title = excluded.title",
            params![trimmed, capped_title, unix_now()],
        )?;
        Ok(())
    }

    pub fn list_bookmarks(&self) -> Result<Vec<BookmarkEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, url, title, created_at
             FROM bookmarks
             ORDER BY created_at DESC, id DESC",
        )?;
        stmt.query_map([], BookmarkEntry::from_row)?.collect()
    }

    pub fn rename_bookmark(&self, id: i64, title: &str) -> Result<bool> {
        let title: String = title.chars().take(MAX_BOOKMARK_TITLE_LEN).collect();
        Ok(self.conn.execute(
            "UPDATE bookmarks SET title = ?1 WHERE id = ?2",
            params![title, id],
        )? == 1)
    }

    pub fn delete_bookmark(&self, id: i64) -> Result<Option<BookmarkEntry>> {
        self.conn
            .query_row(
                "DELETE FROM bookmarks WHERE id = ?1 RETURNING id, url, title, created_at",
                [id],
                BookmarkEntry::from_row,
            )
            .optional()
    }

    pub fn restore_bookmark(&self, entry: &BookmarkEntry) -> Result<bool> {
        Ok(self.conn.execute(
            "INSERT INTO bookmarks (id, url, title, created_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT DO NOTHING",
            params![entry.id, entry.url, entry.title, entry.created_at],
        )? == 1)
    }

    pub fn delete_history_url(&self, url: &str) -> Result<usize> {
        self.conn.execute("DELETE FROM history WHERE url = ?1", [url])
    }

    pub fn deduped_history(&self, limit: usize) -> Result<Vec<HistoryEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT h.id, h.url, h.title, h.visited_at
             FROM history h
             JOIN (
                 SELECT url, MAX(id) AS max_id
                 FROM history
                 GROUP BY url
             ) latest ON h.id = latest.max_id
             ORDER BY h.visited_at DESC, h.id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
            Ok(HistoryEntry {
                id: row.get(0)?,
                url: row.get(1)?,
                title: row.get(2)?,
                visited_at: row.get(3)?,
            })
        })?;
        rows.collect()
    }

    pub fn is_shield_disabled(&self, host: &str) -> Result<bool> {
        let normalized = host.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return Ok(false);
        }
        let mut stmt = self
            .conn
            .prepare("SELECT 1 FROM shield_disabled_hosts WHERE host = ?1 LIMIT 1")?;
        stmt.exists(params![normalized])
    }

    pub fn set_shield_disabled(&self, host: &str, disabled: bool) -> Result<()> {
        let normalized = host.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return Ok(());
        }
        if disabled {
            self.conn.execute(
                "INSERT OR IGNORE INTO shield_disabled_hosts (host) VALUES (?1)",
                params![normalized],
            )?;
        } else {
            self.conn.execute(
                "DELETE FROM shield_disabled_hosts WHERE host = ?1",
                params![normalized],
            )?;
        }
        Ok(())
    }

    pub fn list_shield_disabled(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT host FROM shield_disabled_hosts ORDER BY host ASC")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect()
    }

    pub fn is_permission_allowed(&self, host: &str, kind: &str) -> Result<bool> {
        let norm_host = host.trim().to_ascii_lowercase();
        let norm_kind = kind.trim().to_ascii_lowercase();
        if norm_host.is_empty() || norm_kind.is_empty() {
            return Ok(false);
        }
        let mut stmt = self.conn.prepare(
            "SELECT 1 FROM site_permissions WHERE host = ?1 AND kind = ?2 LIMIT 1",
        )?;
        stmt.exists(params![norm_host, norm_kind])
    }

    pub fn set_permission_allowed(&self, host: &str, kind: &str, allowed: bool) -> Result<()> {
        let norm_host = host.trim().to_ascii_lowercase();
        let norm_kind = kind.trim().to_ascii_lowercase();
        if norm_host.is_empty() || norm_kind.is_empty() {
            return Ok(());
        }
        if allowed {
            self.conn.execute(
                "INSERT OR IGNORE INTO site_permissions (host, kind) VALUES (?1, ?2)",
                params![norm_host, norm_kind],
            )?;
        } else {
            self.conn.execute(
                "DELETE FROM site_permissions WHERE host = ?1 AND kind = ?2",
                params![norm_host, norm_kind],
            )?;
        }
        Ok(())
    }

    pub fn list_permissions_for_host(&self, host: &str) -> Result<Vec<String>> {
        let norm_host = host.trim().to_ascii_lowercase();
        if norm_host.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT kind FROM site_permissions WHERE host = ?1 ORDER BY kind ASC",
        )?;
        let rows = stmt.query_map(params![norm_host], |row| row.get(0))?;
        rows.collect()
    }

    pub fn site_zoom(&self, host: &str) -> Result<Option<f64>> {
        let normalized = host.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return Ok(None);
        }
        let zoom: Option<f64> = match self.conn.query_row(
            "SELECT zoom FROM site_zoom WHERE host = ?1 LIMIT 1",
            params![normalized],
            |row| row.get(0),
        ) {
            Ok(val) => Some(val),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(err) => return Err(err),
        };
        Ok(zoom.filter(|v| v.is_finite() && (MIN_ZOOM..=MAX_ZOOM).contains(v)))
    }

    pub fn set_site_zoom(&self, host: &str, zoom: f64) -> Result<()> {
        let normalized = host.trim().to_ascii_lowercase();
        if normalized.is_empty() || !zoom.is_finite() {
            return Ok(());
        }
        let clamped = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if (clamped - 1.0).abs() < 1e-6 {
            self.conn.execute(
                "DELETE FROM site_zoom WHERE host = ?1",
                params![normalized],
            )?;
        } else {
            self.conn.execute(
                "INSERT INTO site_zoom (host, zoom) VALUES (?1, ?2)
                 ON CONFLICT(host) DO UPDATE SET zoom = excluded.zoom",
                params![normalized, clamped],
            )?;
        }
        Ok(())
    }

    pub fn save_window_session(&self, window_id: i64, tabs: &[SessionTab]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM session_tabs WHERE window_id = ?1", params![window_id])?;
        write_session_rows(
            &tx,
            "INSERT INTO session_tabs (window_id, position, url, title, container, is_active, pinned, navigation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::types::Value::Integer(window_id),
            tabs,
        )?;
        tx.commit()
    }

    pub fn delete_window_session(&self, window_id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM session_tabs WHERE window_id = ?1",
            params![window_id],
        )?;
        Ok(())
    }

    pub fn load_sessions(&self) -> Result<Vec<(i64, Vec<SessionTab>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT window_id, url, title, container, is_active, pinned,
                    CASE WHEN length(navigation) <= 1048576 THEN navigation END
             FROM session_tabs
             ORDER BY window_id ASC, pinned DESC, position ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let window_id: i64 = row.get(0)?;
            let url: String = row.get(1)?;
            let title: String = row.get(2)?;
            let container: String = row.get(3)?;
            let active: i64 = row.get(4)?;
            let pinned: bool = row.get(5)?;
            let navigation = decode_navigation(row.get::<_, Option<String>>(6).ok().flatten());
            Ok((window_id, url, title, container, active != 0, pinned, navigation))
        })?;
        let mut out: Vec<(i64, Vec<SessionTab>)> = Vec::new();
        for row in rows {
            let (window_id, url, title, raw_container, active, pinned, navigation) = row?;
            if let Some(tab) = build_session_tab(url, title, raw_container, active, pinned, navigation) {
                if let Some((last_id, tabs)) = out.last_mut()
                    && *last_id == window_id
                {
                    tabs.push(tab);
                } else {
                    out.push((window_id, vec![tab]));
                }
            }
        }
        Ok(out)
    }

    pub fn save_named_session(&self, name: &str, tabs: &[SessionTab]) -> Result<()> {
        if !is_valid_session_name(name) {
            return Err(rusqlite::Error::InvalidParameterName("invalid session name".into()));
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM named_sessions WHERE name = ?1", params![name])?;
        write_session_rows(
            &tx,
            "INSERT INTO named_sessions (name, position, url, title, container, is_active, pinned, navigation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::types::Value::Text(name.to_owned()),
            tabs,
        )?;
        tx.commit()
    }

    pub fn load_named_session(&self, name: &str) -> Result<Vec<SessionTab>> {
        if !is_valid_session_name(name) {
            return Err(rusqlite::Error::InvalidParameterName("invalid session name".into()));
        }
        let mut stmt = self.conn.prepare(
            "SELECT url, title, container, is_active, pinned,
                    CASE WHEN length(navigation) <= 1048576 THEN navigation END
             FROM named_sessions
             WHERE name = ?1
             ORDER BY pinned DESC, position ASC",
        )?;
        let rows = stmt.query_map(params![name], |row| {
            let url: String = row.get(0)?;
            let title: String = row.get(1)?;
            let container: String = row.get(2)?;
            let active: i64 = row.get(3)?;
            let pinned: bool = row.get(4)?;
            let navigation = decode_navigation(row.get::<_, Option<String>>(5).ok().flatten());
            Ok((url, title, container, active != 0, pinned, navigation))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (url, title, raw_container, active, pinned, navigation) = row?;
            if let Some(tab) = build_session_tab(url, title, raw_container, active, pinned, navigation) {
                out.push(tab);
            }
        }
        Ok(out)
    }

    pub fn list_named_sessions(&self) -> Result<Vec<(String, usize)>> {
        let mut stmt = self.conn.prepare(
            "SELECT name, COUNT(*) FROM named_sessions GROUP BY name ORDER BY name ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?.max(0) as usize))
        })?;
        rows.collect()
    }

    pub fn delete_named_session(&self, name: &str) -> Result<bool> {
        if !is_valid_session_name(name) {
            return Err(rusqlite::Error::InvalidParameterName("invalid session name".into()));
        }
        Ok(self
            .conn
            .execute("DELETE FROM named_sessions WHERE name = ?1", params![name])?
            > 0)
    }

    pub fn clear_session(&self) -> Result<()> {
        self.conn.execute("DELETE FROM session_tabs", [])?;
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        Ok(())
    }

    pub fn record_command(&self, raw: &str) -> Result<()> {
        const MAX_CMD_LEN: usize = 2048;
        const MAX_COMMANDS: i64 = 500;
        let cmd = raw.trim().strip_prefix(':').unwrap_or(raw.trim()).trim();
        if cmd.is_empty()
            || cmd.len() > MAX_CMD_LEN
            || cmd.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM command_history WHERE cmd = ?1", params![cmd])?;
        tx.execute(
            "INSERT INTO command_history (cmd, run_at) VALUES (?1, ?2)",
            params![cmd, unix_now()],
        )?;
        tx.execute(
            "DELETE FROM command_history WHERE id NOT IN (SELECT id FROM command_history ORDER BY id DESC LIMIT ?1)",
            params![MAX_COMMANDS],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn recent_commands(&self, limit: usize) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT cmd FROM command_history ORDER BY id DESC LIMIT ?1")?;
        let rows = stmt.query_map(params![limit as i64], |row| row.get(0))?;
        rows.collect()
    }

    pub fn import_firefox_data(
        &self,
        data: &crate::firefox::FirefoxImport,
    ) -> Result<(usize, usize)> {
        const MAX_HISTORY_ROWS: i64 = 10_000;
        let now = unix_now();
        let tx = self.conn.unchecked_transaction()?;
        let mut added_bm = 0usize;
        for entry in &data.bookmarks {
            if !session_url(&entry.url) {
                continue;
            }
            let title: String = entry.title.chars().take(MAX_BOOKMARK_TITLE_LEN).collect();
            let ts = if entry.timestamp > 0 { entry.timestamp } else { now };
            let changed = tx.execute(
                "INSERT OR IGNORE INTO bookmarks (url, title, created_at) VALUES (?1, ?2, ?3)",
                params![entry.url, title, ts],
            )?;
            added_bm += changed;
        }
        let mut existing: std::collections::HashSet<String> = {
            let mut stmt = tx.prepare("SELECT DISTINCT url FROM history")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<Result<_>>()?
        };
        let mut added_hist = 0usize;
        for entry in data.history.iter().rev() {
            if !session_url(&entry.url) || !existing.insert(entry.url.clone()) {
                continue;
            }
            let title: String = entry.title.chars().take(512).collect();
            let ts = if entry.timestamp > 0 { entry.timestamp } else { now };
            tx.execute(
                "INSERT INTO history (url, title, visited_at) VALUES (?1, ?2, ?3)",
                params![entry.url, title, ts],
            )?;
            added_hist += 1;
        }
        if added_hist > 0 {
            tx.execute(
                "DELETE FROM history WHERE id NOT IN (SELECT id FROM history ORDER BY id DESC LIMIT ?1)",
                params![MAX_HISTORY_ROWS],
            )?;
        }
        tx.commit()?;
        Ok((added_bm, added_hist))
    }

    pub fn clear_history(&self) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM history", [])?;
        tx.execute("DELETE FROM command_history", [])?;
        tx.execute("UPDATE session_tabs SET navigation = NULL", [])?;
        tx.commit()?;
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        Ok(())
    }

    pub fn clear_site_data_records(&self) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM marks", [])?;
        tx.execute("DELETE FROM named_sessions", [])?;
        tx.execute("DELETE FROM site_permissions", [])?;
        tx.execute("DELETE FROM shield_disabled_hosts", [])?;
        tx.execute("DELETE FROM site_zoom", [])?;
        tx.commit()?;
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        Ok(())
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_marks_retain_container_and_replace_only_the_requested_letter() {
        let store = HistoryStore::open_in_memory().unwrap();
        let mut pos = MarkPosition {
            url: "https://example.org/docs".into(),
            container: ContainerId::new("work").unwrap(),
            scroll_y: 375,
        };
        assert!(store.set_mark('a', &pos).is_err());
        store.set_mark('A', &pos).unwrap();
        store.set_mark('B', &pos).unwrap();
        pos.scroll_y = 42;
        store.set_mark('A', &pos).unwrap();
        store.clear_history().unwrap();
        let marks = store.marks().unwrap();
        assert_eq!(marks[&'A'], pos);
        assert_eq!(marks[&'B'].scroll_y, 375);
        assert_eq!(store.delete_marks("aB").unwrap(), 1);
        assert_eq!(store.marks().unwrap().len(), 1);
        for url in ["file:///tmp/file", "https://user:password@example.com", "javascript:alert(1)"] {
            pos.url = url.to_owned();
            assert!(store.set_mark('A', &pos).is_err());
        }
        store.clear_site_data_records().unwrap();
        assert!(store.marks().unwrap().is_empty());
    }

    #[test]
    fn undo_preserves_bookmark_order_and_never_overwrites_a_new_save() {
        let store = HistoryStore::open_in_memory().unwrap();
        store.add_bookmark("https://example.org/a", "a").unwrap();
        store.add_bookmark("https://example.org/b", "b").unwrap();
        let id = store.list_bookmarks().unwrap()[1].id;
        assert!(store.rename_bookmark(id, &"λ".repeat(600)).unwrap());
        let before = store.list_bookmarks().unwrap();
        assert_eq!(before[1].title, "λ".repeat(512));
        let deleted = store.delete_bookmark(id).unwrap().unwrap();
        assert_eq!(store.list_bookmarks().unwrap(), before[..1]);
        assert!(!store.rename_bookmark(id, "outdated").unwrap());
        assert_eq!(store.delete_bookmark(id).unwrap(), None);
        assert!(store.restore_bookmark(&deleted).unwrap());
        assert_eq!(store.list_bookmarks().unwrap(), before);
        store.delete_bookmark(id).unwrap();
        store.add_bookmark(&deleted.url, "new").unwrap();
        assert!(!store.restore_bookmark(&deleted).unwrap());
        assert_eq!(store.list_bookmarks().unwrap()[0].title, "new");
    }

    #[test]
    fn removing_a_history_row_removes_only_visits_for_that_url() {
        let store = HistoryStore::open_in_memory().unwrap();
        let url = "https://example.org/a";
        store.add_bookmark(url, "keep").unwrap();
        for page in [url, "https://example.org/ab", url] {
            store.record_visit(page, "visit").unwrap();
        }
        assert_eq!(store.delete_history_url(url).unwrap(), 2);
        assert_eq!(store.delete_history_url(url).unwrap(), 0);
        let rows = store.deduped_history(10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].url, "https://example.org/ab");
        assert_eq!(store.list_bookmarks().unwrap()[0].url, url);
    }

    #[test]
    fn stores_history_and_upserts_bookmarks() {
        let store = HistoryStore::open_in_memory().unwrap();
        store.record_visit("https://a.example", "A").unwrap();
        store.record_visit("https://b.example", "B").unwrap();
        let history = store.deduped_history(10).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].url, "https://b.example");
        assert_eq!(history[1].url, "https://a.example");

        store.add_bookmark("https://a.example", "Old").unwrap();
        store.add_bookmark("https://a.example", "New").unwrap();
        let bookmarks = store.list_bookmarks().unwrap();
        assert_eq!(bookmarks.len(), 1);
        assert_eq!(bookmarks[0].title, "New");

        let secure_delete: i64 = store
            .conn
            .query_row("PRAGMA secure_delete", [], |r| r.get(0))
            .unwrap();
        assert_eq!(secure_delete, 1);
        store.clear_history().unwrap();
        assert!(store.deduped_history(10).unwrap().is_empty());
        assert_eq!(store.list_bookmarks().unwrap().len(), 1);
    }

    #[test]
    fn dedupes_history_persists_shield_overrides_and_saves_session() {
        let store = HistoryStore::open_in_memory().unwrap();
        store.record_visit("https://a.example", "A old").unwrap();
        store.record_visit("https://b.example", "B").unwrap();
        store.record_visit("https://a.example", "A new").unwrap();

        let deduped = store.deduped_history(10).unwrap();
        assert_eq!(deduped.len(), 2);
        assert_eq!(deduped[0].url, "https://a.example");
        assert_eq!(deduped[0].title, "A new");
        assert_eq!(deduped[1].url, "https://b.example");

        assert!(!store.is_shield_disabled("Example.COM").unwrap());
        assert!(store.list_shield_disabled().unwrap().is_empty());
        store.set_shield_disabled("Example.COM", true).unwrap();
        store.set_shield_disabled("a.example", true).unwrap();
        assert!(store.is_shield_disabled("example.com").unwrap());
        assert_eq!(
            store.list_shield_disabled().unwrap(),
            vec!["a.example".to_string(), "example.com".to_string()]
        );
        store.set_shield_disabled("example.com", false).unwrap();
        assert!(!store.is_shield_disabled("example.com").unwrap());
        assert_eq!(
            store.list_shield_disabled().unwrap(),
            vec!["a.example".to_string()]
        );

        let tabs_win1 = vec![
            SessionTab {
                url: "https://a.example".into(),
                title: "A".into(),
                container: ContainerId::default(),
                active: false,
                pinned: true,
                back: Vec::new(),
                forward: Vec::new(),
                scroll_y: 0,
            },
            SessionTab {
                url: "https://b.example".into(),
                title: "B".into(),
                container: ContainerId::new("work").unwrap(),
                active: true,
                pinned: false,
                back: Vec::new(),
                forward: Vec::new(),
                scroll_y: 0,
            },
        ];
        let tabs_win2 = vec![SessionTab {
            url: "https://c.example".into(),
            title: "C".into(),
            container: ContainerId::default(),
            active: true,
            pinned: false,
            back: Vec::new(),
            forward: Vec::new(),
            scroll_y: 0,
        }];
        store.save_window_session(1, &tabs_win1).unwrap();
        store.save_window_session(2, &tabs_win2).unwrap();
        assert_eq!(
            store.load_sessions().unwrap(),
            vec![(1, tabs_win1.clone()), (2, tabs_win2.clone())]
        );

        // Invalid container rows are skipped safely on load.
        store
            .conn
            .execute(
                "INSERT INTO session_tabs (window_id, position, url, title, container, is_active)
                 VALUES (1, 99, 'https://bad.example', 'Bad', '../escape', 0)",
                [],
            )
            .unwrap();
        assert_eq!(
            store.load_sessions().unwrap(),
            vec![(1, tabs_win1), (2, tabs_win2.clone())]
        );

        store.delete_window_session(1).unwrap();
        assert_eq!(store.load_sessions().unwrap(), vec![(2, tabs_win2)]);

        store.clear_session().unwrap();
        assert!(store.load_sessions().unwrap().is_empty());
    }

    #[test]
    fn migrates_legacy_five_column_session_tabs_without_touching_other_tables() {
        let dir = std::env::temp_dir().join(format!(
            "browser-core-history-migrate-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("history.sqlite3");

        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE history (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    url TEXT NOT NULL,
                    title TEXT NOT NULL DEFAULT '',
                    visited_at INTEGER NOT NULL
                );
                CREATE TABLE bookmarks (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    url TEXT NOT NULL UNIQUE,
                    title TEXT NOT NULL DEFAULT '',
                    created_at INTEGER NOT NULL
                );
                CREATE TABLE shield_disabled_hosts (
                    host TEXT PRIMARY KEY
                );
                CREATE TABLE site_permissions (
                    host TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    PRIMARY KEY (host, kind)
                );
                CREATE TABLE session_tabs (
                    position INTEGER PRIMARY KEY,
                    url TEXT NOT NULL,
                    title TEXT NOT NULL DEFAULT '',
                    container TEXT NOT NULL,
                    is_active INTEGER NOT NULL DEFAULT 0
                );
                INSERT INTO history (url, title, visited_at)
                VALUES ('https://hist.example', 'Hist', 10);
                INSERT INTO bookmarks (url, title, created_at)
                VALUES ('https://bm.example', 'BM', 20);
                INSERT INTO shield_disabled_hosts (host) VALUES ('off.example');
                INSERT INTO site_permissions (host, kind) VALUES ('perm.example', 'media');
                INSERT INTO session_tabs (position, url, title, container, is_active)
                VALUES (0, 'https://one.example', 'One', 'default', 0),
                       (1, 'https://two.example', 'Two', 'work', 1);",
            )
            .unwrap();
        }

        let store = HistoryStore::open(&db_path).unwrap();
        assert_eq!(
            store.load_sessions().unwrap(),
            vec![(
                1,
                vec![
                    SessionTab {
                        url: "https://one.example".into(),
                        title: "One".into(),
                        container: ContainerId::default(),
                        active: false,
                        pinned: false,
                        back: Vec::new(),
                        forward: Vec::new(),
                        scroll_y: 0,
                    },
                    SessionTab {
                        url: "https://two.example".into(),
                        title: "Two".into(),
                        container: ContainerId::new("work").unwrap(),
                        active: true,
                        pinned: false,
                        back: Vec::new(),
                        forward: Vec::new(),
                        scroll_y: 0,
                    },
                ],
            )]
        );
        assert_eq!(store.deduped_history(10).unwrap()[0].url, "https://hist.example");
        assert_eq!(store.list_bookmarks().unwrap()[0].url, "https://bm.example");
        assert!(store.is_shield_disabled("off.example").unwrap());
        assert!(store.is_permission_allowed("perm.example", "media").unwrap());

        // Saving a second window proves the migrated composite primary key works.
        let win2 = vec![SessionTab {
            url: "https://second.example".into(),
            title: "Second".into(),
            container: ContainerId::default(),
            active: true,
            pinned: false,
            back: Vec::new(),
            forward: Vec::new(),
            scroll_y: 0,
        }];
        store.save_window_session(2, &win2).unwrap();
        assert_eq!(store.load_sessions().unwrap().len(), 2);

        // Re-opening is idempotent.
        drop(store);
        let reopened = HistoryStore::open(&db_path).unwrap();
        assert_eq!(reopened.load_sessions().unwrap().len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persists_site_permissions_per_host() {
        let store = HistoryStore::open_in_memory().unwrap();
        assert!(!store.is_permission_allowed("Example.COM", "notifications").unwrap());
        assert!(store.list_permissions_for_host("example.com").unwrap().is_empty());

        store.set_permission_allowed("Example.COM", "notifications", true).unwrap();
        store.set_permission_allowed("example.com", "clipboard", true).unwrap();
        store.set_permission_allowed("other.example", "geolocation", true).unwrap();

        assert!(store.is_permission_allowed("example.com", "notifications").unwrap());
        assert!(store.is_permission_allowed("EXAMPLE.COM", "CLIPBOARD").unwrap());
        assert!(!store.is_permission_allowed("example.com", "geolocation").unwrap());
        assert_eq!(
            store.list_permissions_for_host("Example.com").unwrap(),
            vec!["clipboard".to_string(), "notifications".to_string()]
        );

        store.set_permission_allowed("example.com", "notifications", false).unwrap();
        assert!(!store.is_permission_allowed("example.com", "notifications").unwrap());
        assert_eq!(
            store.list_permissions_for_host("example.com").unwrap(),
            vec!["clipboard".to_string()]
        );
    }

    #[test]
    fn persists_clamps_resets_and_clears_site_zoom() {
        let store = HistoryStore::open_in_memory().unwrap();
        assert_eq!(store.site_zoom("Example.COM").unwrap(), None);
        assert_eq!(store.site_zoom("   ").unwrap(), None);

        store.set_site_zoom("  Example.COM ", 1.25).unwrap();
        assert_eq!(store.site_zoom("example.com").unwrap(), Some(1.25));

        store.set_site_zoom("EXAMPLE.com", 1.5).unwrap();
        assert_eq!(store.site_zoom("example.com").unwrap(), Some(1.5));

        // Out-of-range values clamp into MIN_ZOOM..=MAX_ZOOM.
        store.set_site_zoom("small.example", 0.05).unwrap();
        assert_eq!(store.site_zoom("small.example").unwrap(), Some(MIN_ZOOM));
        store.set_site_zoom("large.example", 99.0).unwrap();
        assert_eq!(store.site_zoom("large.example").unwrap(), Some(MAX_ZOOM));

        // Empty host and non-finite inputs are ignored.
        store.set_site_zoom("   ", 2.0).unwrap();
        store.set_site_zoom("nan.example", f64::NAN).unwrap();
        store.set_site_zoom("inf.example", f64::INFINITY).unwrap();
        store.set_site_zoom("ninf.example", f64::NEG_INFINITY).unwrap();
        assert_eq!(store.site_zoom("nan.example").unwrap(), None);
        assert_eq!(store.site_zoom("inf.example").unwrap(), None);
        assert_eq!(store.site_zoom("ninf.example").unwrap(), None);

        // Non-finite and out-of-range DB rows are ignored gracefully as None.
        store
            .conn
            .execute_batch(
                "INSERT INTO site_zoom (host, zoom) VALUES ('corrupt.example', 9e999);
                 INSERT INTO site_zoom (host, zoom) VALUES ('zero.example', 0.0);
                 INSERT INTO site_zoom (host, zoom) VALUES ('huge.example', 100.0);",
            )
            .unwrap();
        assert_eq!(store.site_zoom("corrupt.example").unwrap(), None);
        assert_eq!(store.site_zoom("zero.example").unwrap(), None);
        assert_eq!(store.site_zoom("huge.example").unwrap(), None);

        // Resetting to 1.0 (or within 1e-6) deletes the row.
        store.set_site_zoom("example.com", 1.0 + 1e-7).unwrap();
        assert_eq!(store.site_zoom("example.com").unwrap(), None);
        let remaining: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM site_zoom WHERE host = 'example.com'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);

        store.clear_site_data_records().unwrap();
        assert_eq!(store.site_zoom("small.example").unwrap(), None);
        assert_eq!(store.site_zoom("large.example").unwrap(), None);
        let total: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM site_zoom", [], |row| row.get(0))
            .unwrap();
        assert_eq!(total, 0);
    }

    #[test]
    fn caps_history_and_bookmark_title_and_url_lengths() {
        let store = HistoryStore::open_in_memory().unwrap();
        let huge_title = "a".repeat(10_000);
        store.record_visit("https://example.com/a", &huge_title).unwrap();
        let hist = store.deduped_history(1).unwrap();
        assert_eq!(hist[0].title.len(), 512);

        let multibyte_title = "é".repeat(600);
        store.record_visit("https://example.com/mb", &multibyte_title).unwrap();
        let hist_mb = store.deduped_history(1).unwrap();
        assert_eq!(hist_mb[0].title.chars().count(), 512);

        let huge_url = format!("https://example.com/{}", "x".repeat(5000));
        store.record_visit(&huge_url, "too long").unwrap();
        assert_eq!(store.deduped_history(10).unwrap().len(), 2);

        store.add_bookmark("https://example.com/b", &huge_title).unwrap();
        let bms = store.list_bookmarks().unwrap();
        assert_eq!(bms[0].title.len(), 512);

        store.add_bookmark(&huge_url, "too long").unwrap();
        assert_eq!(store.list_bookmarks().unwrap().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_db_and_truncates_wal_on_clear() {
        let base = std::env::temp_dir().join(format!("browser-core-hist-sec-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let target = base.join("real.sqlite3");
        fs::write(&target, b"").unwrap();
        let link = base.join("link.sqlite3");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(HistoryStore::open(&link).is_err());

        let db = base.join("history.sqlite3");
        let wal = db_sidecar(&db, "-wal");
        std::os::unix::fs::symlink(&target, &wal).unwrap();
        assert!(HistoryStore::open(&db).is_err());
        fs::remove_file(&wal).unwrap();

        let store = HistoryStore::open(&db).unwrap();
        store
            .record_visit("https://secret-sentinel.example/path", "Secret Sentinel")
            .unwrap();
        store.clear_history().unwrap();
        let wal_bytes = fs::read(&wal).unwrap_or_default();
        assert!(
            !wal_bytes
                .windows(b"secret-sentinel".len())
                .any(|w| w == b"secret-sentinel")
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn records_dedupes_caps_and_clears_command_history() {
        let store = HistoryStore::open_in_memory().unwrap();
        store.record_command(":open https://a.example").unwrap();
        store.record_command("bookmarks").unwrap();
        store.record_command("open https://a.example").unwrap();
        store.record_command("   ").unwrap();
        store.record_command("bad\ncmd").unwrap();
        store.record_command(&"x".repeat(2049)).unwrap();
        assert_eq!(
            store.recent_commands(10).unwrap(),
            vec!["open https://a.example", "bookmarks"]
        );
        for i in 0..505 {
            store.record_command(&format!("cmd-{i}")).unwrap();
        }
        let all = store.recent_commands(600).unwrap();
        assert_eq!(all.len(), 500);
        assert_eq!(all[0], "cmd-504");
        store.clear_history().unwrap();
        assert!(store.recent_commands(10).unwrap().is_empty());
    }

    #[test]
    fn imports_firefox_data_idempotently_and_preserves_existing_bookmarks() {
        let store = HistoryStore::open_in_memory().unwrap();
        store.add_bookmark("https://rust-lang.org/", "My Rust").unwrap();
        let data = crate::firefox::FirefoxImport {
            bookmarks: vec![
                crate::firefox::ImportedEntry {
                    url: "https://rust-lang.org/".into(),
                    title: "FF Rust".into(),
                    timestamp: 100,
                },
                crate::firefox::ImportedEntry {
                    url: "https://example.com/ff".into(),
                    title: "FF Example".into(),
                    timestamp: 200,
                },
                crate::firefox::ImportedEntry {
                    url: "javascript:alert(1)".into(),
                    title: "Bad".into(),
                    timestamp: 300,
                },
            ],
            history: vec![
                crate::firefox::ImportedEntry {
                    url: "https://example.com/visit".into(),
                    title: "Visit".into(),
                    timestamp: 250,
                },
                crate::firefox::ImportedEntry {
                    url: "file:///etc/passwd".into(),
                    title: "Bad".into(),
                    timestamp: 260,
                },
            ],
        };
        assert_eq!(store.import_firefox_data(&data).unwrap(), (1, 1));
        assert_eq!(store.import_firefox_data(&data).unwrap(), (0, 0));
        let bms = store.list_bookmarks().unwrap();
        assert!(bms.iter().any(|b| b.url == "https://rust-lang.org/" && b.title == "My Rust"));
        assert!(bms.iter().any(|b| b.url == "https://example.com/ff" && b.title == "FF Example"));
        assert_eq!(store.deduped_history(10).unwrap().len(), 1);
    }

    #[test]
    fn saves_loads_lists_deletes_and_clears_named_sessions() {
        let store = HistoryStore::open_in_memory().unwrap();
        assert!(!is_valid_session_name(""));
        assert!(!is_valid_session_name("clear"));
        assert!(!is_valid_session_name("../evil"));
        assert!(is_valid_session_name("work_2026-q1"));
        let tabs = vec![
            SessionTab {
                url: "https://a.example".into(),
                title: "A".into(),
                container: ContainerId::new("work").unwrap(),
                active: false,
                pinned: true,
                back: vec!["https://prev.example".into()],
                forward: vec![],
                scroll_y: 420,
            },
            SessionTab {
                url: "https://b.example".into(),
                title: "B".into(),
                container: ContainerId::default(),
                active: true,
                pinned: false,
                back: vec![],
                forward: vec![],
                scroll_y: 0,
            },
        ];
        store.save_named_session("work", &tabs).unwrap();
        assert_eq!(store.list_named_sessions().unwrap(), vec![("work".into(), 2)]);
        let loaded = store.load_named_session("work").unwrap();
        assert_eq!(loaded, tabs);
        // :session clear leaves named sessions intact.
        store.clear_session().unwrap();
        assert_eq!(store.list_named_sessions().unwrap().len(), 1);
        assert!(store.delete_named_session("work").unwrap());
        assert!(!store.delete_named_session("work").unwrap());
        assert!(store.list_named_sessions().unwrap().is_empty());
        store.save_named_session("research", &tabs).unwrap();
        store.clear_site_data_records().unwrap();
        assert!(store.list_named_sessions().unwrap().is_empty());
        assert!(!store.is_persistent());

        // Write and decode enforce session_url filtering and clamp negative scroll_y.
        let dirty = vec![SessionTab {
            url: "https://clean.example".into(),
            title: "Clean".into(),
            container: ContainerId::default(),
            active: true,
            pinned: false,
            back: vec!["javascript:alert(1)".into(), "https://ok.example".into()],
            forward: vec!["file:///etc/passwd".into()],
            scroll_y: -50,
        }, SessionTab {
            url: "javascript:evil()".into(),
            title: "Evil".into(),
            container: ContainerId::default(),
            active: false,
            pinned: false,
            back: vec![],
            forward: vec![],
            scroll_y: 10,
        }];
        store.save_named_session("sanitized", &dirty).unwrap();
        let cleaned = store.load_named_session("sanitized").unwrap();
        assert_eq!(cleaned.len(), 1);
        assert_eq!(cleaned[0].back, vec!["https://ok.example".to_string()]);
        assert!(cleaned[0].forward.is_empty());
        assert_eq!(cleaned[0].scroll_y, 0);
        // Raw tampered negative scroll_y is also clamped on decode.
        store.conn.execute(
            "UPDATE named_sessions SET navigation = '[[],[],-99]' WHERE name = 'sanitized'",
            [],
        ).unwrap();
        assert_eq!(store.load_named_session("sanitized").unwrap()[0].scroll_y, 0);
    }
}
