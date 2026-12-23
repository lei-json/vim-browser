use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, Result, params};

use crate::config::ContainerId;

fn set_unix_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTab {
    pub url: String,
    pub title: String,
    pub container: ContainerId,
    pub active: bool,
}

pub struct HistoryStore {
    conn: Connection,
}

impl HistoryStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
            set_unix_mode(parent, 0o700);
        }
        let conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
        set_unix_mode(path, 0o600);
        for suffix in ["-wal", "-shm"] {
            let sidecar = path.with_file_name(format!(
                "{}{suffix}",
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("history.sqlite3")
            ));
            if sidecar.exists() {
                set_unix_mode(&sidecar, 0o600);
            }
        }
        let store = Self { conn };
        store.init_schema()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch("PRAGMA journal_mode = WAL;")?;
        let store = Self { conn };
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
            CREATE TABLE IF NOT EXISTS bookmarks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                url TEXT NOT NULL UNIQUE,
                title TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS shield_disabled_hosts (
                host TEXT PRIMARY KEY
            );
            CREATE TABLE IF NOT EXISTS site_permissions (
                host TEXT NOT NULL,
                kind TEXT NOT NULL,
                PRIMARY KEY (host, kind)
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

    pub fn add_bookmark(&self, url: &str, title: &str) -> Result<()> {
        const MAX_URL_LEN: usize = 4096;
        const MAX_TITLE_LEN: usize = 512;
        let trimmed = url.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_URL_LEN {
            return Ok(());
        }
        let capped_title: String = title.chars().take(MAX_TITLE_LEN).collect();
        self.conn.execute(
            "INSERT INTO bookmarks (url, title, created_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(url) DO UPDATE SET title = excluded.title",
            params![trimmed, capped_title, unix_now()],
        )?;
        Ok(())
    }

    pub fn recent_history(&self, limit: usize) -> Result<Vec<HistoryEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, url, title, visited_at
             FROM history
             ORDER BY visited_at DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            Ok(HistoryEntry {
                id: row.get(0)?,
                url: row.get(1)?,
                title: row.get(2)?,
                visited_at: row.get(3)?,
            })
        })?;
        rows.collect()
    }

    pub fn list_bookmarks(&self) -> Result<Vec<BookmarkEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, url, title, created_at
             FROM bookmarks
             ORDER BY created_at DESC, id DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(BookmarkEntry {
                id: row.get(0)?,
                url: row.get(1)?,
                title: row.get(2)?,
                created_at: row.get(3)?,
            })
        })?;
        rows.collect()
    }

    pub fn clear_history(&self) -> Result<()> {
        self.conn.execute("DELETE FROM history", [])?;
        Ok(())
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
        let rows = stmt.query_map(params![limit as i64], |row| {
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

    pub fn save_window_session(&self, window_id: i64, tabs: &[SessionTab]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM session_tabs WHERE window_id = ?1", params![window_id])?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO session_tabs (window_id, position, url, title, container, is_active)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (idx, tab) in tabs.iter().enumerate() {
                stmt.execute(params![
                    window_id,
                    idx as i64,
                    tab.url,
                    tab.title,
                    tab.container.as_str(),
                    i64::from(tab.active),
                ])?;
            }
        }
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
            "SELECT window_id, url, title, container, is_active
             FROM session_tabs
             ORDER BY window_id ASC, position ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let window_id: i64 = row.get(0)?;
            let url: String = row.get(1)?;
            let title: String = row.get(2)?;
            let container: String = row.get(3)?;
            let active: i64 = row.get(4)?;
            Ok((window_id, url, title, container, active != 0))
        })?;
        let mut out: Vec<(i64, Vec<SessionTab>)> = Vec::new();
        for row in rows {
            let (window_id, url, title, raw_container, active) = row?;
            if let Ok(container) = ContainerId::new(&raw_container) {
                let tab = SessionTab {
                    url,
                    title,
                    container,
                    active,
                };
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

    pub fn clear_session(&self) -> Result<()> {
        self.conn.execute("DELETE FROM session_tabs", [])?;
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
    fn stores_history_and_upserts_bookmarks() {
        let store = HistoryStore::open_in_memory().unwrap();
        store.record_visit("https://a.example", "A").unwrap();
        store.record_visit("https://b.example", "B").unwrap();
        let history = store.recent_history(10).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].url, "https://b.example");
        assert_eq!(history[1].url, "https://a.example");

        store.add_bookmark("https://a.example", "Old").unwrap();
        store.add_bookmark("https://a.example", "New").unwrap();
        let bookmarks = store.list_bookmarks().unwrap();
        assert_eq!(bookmarks.len(), 1);
        assert_eq!(bookmarks[0].title, "New");

        store.clear_history().unwrap();
        assert!(store.recent_history(10).unwrap().is_empty());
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
            },
            SessionTab {
                url: "https://b.example".into(),
                title: "B".into(),
                container: ContainerId::new("work").unwrap(),
                active: true,
            },
        ];
        let tabs_win2 = vec![SessionTab {
            url: "https://c.example".into(),
            title: "C".into(),
            container: ContainerId::default(),
            active: true,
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
                    },
                    SessionTab {
                        url: "https://two.example".into(),
                        title: "Two".into(),
                        container: ContainerId::new("work").unwrap(),
                        active: true,
                    },
                ],
            )]
        );
        assert_eq!(store.recent_history(10).unwrap()[0].url, "https://hist.example");
        assert_eq!(store.list_bookmarks().unwrap()[0].url, "https://bm.example");
        assert!(store.is_shield_disabled("off.example").unwrap());
        assert!(store.is_permission_allowed("perm.example", "media").unwrap());

        // Saving a second window proves the migrated composite primary key works.
        let win2 = vec![SessionTab {
            url: "https://second.example".into(),
            title: "Second".into(),
            container: ContainerId::default(),
            active: true,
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
    fn caps_history_and_bookmark_title_and_url_lengths() {
        let store = HistoryStore::open_in_memory().unwrap();
        let huge_title = "a".repeat(10_000);
        store.record_visit("https://example.com/a", &huge_title).unwrap();
        let hist = store.recent_history(1).unwrap();
        assert_eq!(hist[0].title.len(), 512);

        let multibyte_title = "é".repeat(600);
        store.record_visit("https://example.com/mb", &multibyte_title).unwrap();
        let hist_mb = store.recent_history(1).unwrap();
        assert_eq!(hist_mb[0].title.chars().count(), 512);

        let huge_url = format!("https://example.com/{}", "x".repeat(5000));
        store.record_visit(&huge_url, "too long").unwrap();
        assert_eq!(store.recent_history(10).unwrap().len(), 2);

        store.add_bookmark("https://example.com/b", &huge_title).unwrap();
        let bms = store.list_bookmarks().unwrap();
        assert_eq!(bms[0].title.len(), 512);

        store.add_bookmark(&huge_url, "too long").unwrap();
        assert_eq!(store.list_bookmarks().unwrap().len(), 1);
    }
}
