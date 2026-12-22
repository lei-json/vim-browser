use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, Result, params};

use crate::config::ContainerId;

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
        }
        let conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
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
            );
            CREATE TABLE IF NOT EXISTS session_tabs (
                position INTEGER PRIMARY KEY,
                url TEXT NOT NULL,
                title TEXT NOT NULL DEFAULT '',
                container TEXT NOT NULL,
                is_active INTEGER NOT NULL DEFAULT 0
            );",
        )
    }

    pub fn record_visit(&self, url: &str, title: &str) -> Result<()> {
        if url.trim().is_empty() {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO history (url, title, visited_at) VALUES (?1, ?2, ?3)",
            params![url, title, unix_now()],
        )?;
        Ok(())
    }

    pub fn add_bookmark(&self, url: &str, title: &str) -> Result<()> {
        if url.trim().is_empty() {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO bookmarks (url, title, created_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(url) DO UPDATE SET title = excluded.title",
            params![url, title, unix_now()],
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

    pub fn save_session(&self, tabs: &[SessionTab]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM session_tabs", [])?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO session_tabs (position, url, title, container, is_active)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for (idx, tab) in tabs.iter().enumerate() {
                stmt.execute(params![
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

    pub fn load_session(&self) -> Result<Vec<SessionTab>> {
        let mut stmt = self.conn.prepare(
            "SELECT url, title, container, is_active
             FROM session_tabs
             ORDER BY position ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let url: String = row.get(0)?;
            let title: String = row.get(1)?;
            let container: String = row.get(2)?;
            let active: i64 = row.get(3)?;
            Ok((url, title, container, active != 0))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (url, title, raw_container, active) = row?;
            if let Ok(container) = ContainerId::new(&raw_container) {
                out.push(SessionTab {
                    url,
                    title,
                    container,
                    active,
                });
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
        store.set_shield_disabled("Example.COM", true).unwrap();
        assert!(store.is_shield_disabled("example.com").unwrap());
        store.set_shield_disabled("example.com", false).unwrap();
        assert!(!store.is_shield_disabled("example.com").unwrap());

        let tabs = vec![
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
        store.save_session(&tabs).unwrap();
        assert_eq!(store.load_session().unwrap(), tabs);

        // Invalid container rows are skipped safely on load.
        store
            .conn
            .execute(
                "INSERT INTO session_tabs (position, url, title, container, is_active)
                 VALUES (99, 'https://bad.example', 'Bad', '../escape', 0)",
                [],
            )
            .unwrap();
        assert_eq!(store.load_session().unwrap(), tabs);

        store.clear_session().unwrap();
        assert!(store.load_session().unwrap().is_empty());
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
}
