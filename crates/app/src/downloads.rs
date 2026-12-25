use std::cell::{Cell, RefCell};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use browser_core::{
    ContainerId, ensure_private_dir, origin_from_url, unique_download_path,
};
use webkit6::NetworkSession;

type StatusListener = Rc<dyn Fn(bool, &str)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadState {
    Active(u8),
    Finished,
    Cancelled,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadItem {
    pub id: u64,
    pub filename: String,
    pub dest: PathBuf,
    pub state: DownloadState,
    pub can_retry: bool,
}

enum DownloadStatus {
    Active(f64),
    Finished,
    Cancelled,
    Failed(String),
}

struct DownloadEntry {
    id: u64,
    filename: String,
    dest: PathBuf,
    url: Option<String>,
    handle: Option<webkit6::Download>,
    cancelled: bool,
    status: DownloadStatus,
    last_pct: u8,
    private: bool,
    container: Option<ContainerId>,
}

impl DownloadEntry {
    fn is_retryable(&self) -> bool {
        matches!(
            self.status,
            DownloadStatus::Failed(_) | DownloadStatus::Cancelled
        ) && self.url.is_some()
    }
}

/// Tracks active and completed WebKit downloads across all network sessions.
///
/// Listeners are invoked after releasing internal `RefCell` borrows so status
/// updates cannot re-enter tracker state.
pub struct DownloadTracker {
    downloads_dir: PathBuf,
    entries: RefCell<Vec<DownloadEntry>>,
    next_id: Cell<u64>,
    listeners: RefCell<Vec<(u64, StatusListener)>>,
    next_listener_id: Cell<u64>,
}

impl DownloadTracker {
    pub fn new(downloads_dir: PathBuf) -> Rc<Self> {
        Rc::new(Self {
            downloads_dir,
            entries: RefCell::new(Vec::new()),
            next_id: Cell::new(1),
            listeners: RefCell::new(Vec::new()),
            next_listener_id: Cell::new(1),
        })
    }

    pub fn has_active_download(&self, view: &webkit6::WebView) -> bool {
        self.entries.borrow().iter().any(|entry| {
            matches!(entry.status, DownloadStatus::Active(_))
                && entry.handle.as_ref().and_then(|d| d.web_view()).as_ref() == Some(view)
        })
    }

    pub fn add_listener<F>(&self, callback: F) -> u64
    where
        F: Fn(bool, &str) + 'static,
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

    pub fn hook_session(
        self: &Rc<Self>,
        session: &NetworkSession,
        private: bool,
        container: Option<ContainerId>,
    ) {
        let tracker = Rc::clone(self);
        let container = if private { None } else { container };
        session.connect_download_started(move |_, download| {
            let id = tracker.next_id.get();
            tracker.next_id.set(id + 1);
            let url = download
                .request()
                .and_then(|req| req.uri())
                .and_then(|uri| is_safe_http_retry_url(uri.as_str()));
            tracker.entries.borrow_mut().push(DownloadEntry {
                id,
                filename: "download".to_string(),
                dest: tracker.downloads_dir.clone(),
                url,
                handle: Some(download.clone()),
                cancelled: false,
                status: DownloadStatus::Active(0.0),
                last_pct: 0,
                private,
                container: container.clone(),
            });

            {
                let tracker = Rc::clone(&tracker);
                download.connect_decide_destination(move |dl, suggested| {
                    if let Err(err) = ensure_private_dir(&tracker.downloads_dir) {
                        let msg = format!("Download aborted: unsafe downloads dir ({err})");
                        {
                            let mut entries = tracker.entries.borrow_mut();
                            if let Some(entry) = entries.iter_mut().find(|e| e.id == id) {
                                entry.cancelled = true;
                                entry.status = DownloadStatus::Failed(msg.clone());
                            }
                        }
                        dl.cancel();
                        tracker.notify(private, &msg);
                        return false;
                    }
                    let refreshed_url = dl
                        .request()
                        .and_then(|req| req.uri())
                        .and_then(|uri| is_safe_http_retry_url(uri.as_str()));
                    let dest = unique_download_path(&tracker.downloads_dir, suggested);
                    let abs_dest = if dest.is_absolute() {
                        dest
                    } else {
                        env::current_dir()
                            .map(|cwd| cwd.join(&dest))
                            .unwrap_or(dest)
                    };
                    let filename = abs_dest
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("download")
                        .to_string();
                    let dest_str = abs_dest.to_string_lossy().into_owned();

                    {
                        let mut entries = tracker.entries.borrow_mut();
                        if let Some(entry) = entries.iter_mut().find(|e| e.id == id) {
                            entry.filename = filename.clone();
                            entry.dest = abs_dest;
                            if refreshed_url.is_some() {
                                entry.url = refreshed_url;
                            }
                        }
                    }

                    dl.set_destination(&dest_str);
                    tracker.notify(private, &format!("Downloading {filename}"));
                    true
                });
            }

            {
                let tracker = Rc::clone(&tracker);
                download.connect_estimated_progress_notify(move |dl| {
                    let progress = dl.estimated_progress().clamp(0.0, 1.0);
                    let pct = (progress * 100.0).round() as u8;
                    let update = {
                        let mut entries = tracker.entries.borrow_mut();
                        entries.iter_mut().find(|e| e.id == id).and_then(|entry| {
                            if matches!(entry.status, DownloadStatus::Active(_)) {
                                entry.status = DownloadStatus::Active(progress);
                            }
                            if pct >= entry.last_pct.saturating_add(10)
                                || (pct == 100 && entry.last_pct < 100)
                            {
                                entry.last_pct = pct;
                                Some(entry.filename.clone())
                            } else {
                                None
                            }
                        })
                    };
                    if let Some(filename) = update {
                        tracker.notify(private, &format!("Downloading {filename} ({pct}%)"));
                    }
                });
            }

            {
                let tracker = Rc::clone(&tracker);
                download.connect_finished(move |_| {
                    let info = {
                        let mut entries = tracker.entries.borrow_mut();
                        entries.iter_mut().find(|e| e.id == id).map(|entry| {
                            entry.handle.take();
                            entry.status = DownloadStatus::Finished;
                            entry.last_pct = 100;
                            (entry.filename.clone(), entry.dest.clone())
                        })
                    };
                    if let Some((filename, dest)) = info {
                        strip_execute_bits(&dest);
                        if is_potentially_dangerous_filename(&filename) {
                            tracker.notify(
                                private,
                                &format!(
                                    "Downloaded {filename} (WARNING: executable/script file)"
                                ),
                            );
                        } else {
                            tracker.notify(private, &format!("Downloaded {filename}"));
                        }
                    }
                });
            }

            {
                let tracker = Rc::clone(&tracker);
                download.connect_failed(move |_, err| {
                    let msg = err.message().to_string();
                    let info = {
                        let mut entries = tracker.entries.borrow_mut();
                        entries.iter_mut().find(|e| e.id == id).map(|entry| {
                            entry.handle.take();
                            let cancelled = entry.cancelled;
                            entry.status = if cancelled {
                                DownloadStatus::Cancelled
                            } else {
                                DownloadStatus::Failed(msg.clone())
                            };
                            (cancelled, entry.filename.clone(), entry.dest.clone())
                        })
                    };
                    if let Some((cancelled, filename, dest)) = info {
                        strip_execute_bits(&dest);
                        if cancelled {
                            let partial_note =
                                if fs::symlink_metadata(&dest).is_ok_and(|m| m.is_file()) {
                                    format!(
                                        "Cancelled {filename} (partial file kept at {})",
                                        dest.display()
                                    )
                                } else {
                                    format!("Cancelled {filename}")
                                };
                            tracker.notify(private, &partial_note);
                        } else {
                            tracker.notify(
                                private,
                                &format!("Download failed ({filename}): {msg}"),
                            );
                        }
                    }
                });
            }
        });
    }

    pub fn cancel(&self, id: u64, private_only: bool) -> bool {
        let handle = {
            let mut entries = self.entries.borrow_mut();
            let Some(entry) = entries
                .iter_mut()
                .find(|e| e.id == id && e.private == private_only)
            else {
                return false;
            };
            if !matches!(entry.status, DownloadStatus::Active(_)) {
                return false;
            }
            let Some(dl) = entry.handle.take() else {
                return false;
            };
            entry.cancelled = true;
            entry.status = DownloadStatus::Cancelled;
            dl
        };
        handle.cancel();
        true
    }

    pub fn retry_info(
        &self,
        id: u64,
        private_only: bool,
    ) -> Option<(String, bool, Option<ContainerId>)> {
        let entries = self.entries.borrow();
        let entry = entries
            .iter()
            .find(|e| e.id == id && e.private == private_only)?;
        if !entry.is_retryable() {
            return None;
        }
        let url = entry.url.as_ref()?.clone();
        Some((url, entry.private, entry.container.clone()))
    }

    pub fn downloads_dir(&self) -> PathBuf {
        self.downloads_dir.clone()
    }

    pub fn snapshot(&self, private_only: bool) -> Vec<DownloadItem> {
        let entries = self.entries.borrow();
        entries
            .iter()
            .rev()
            .filter(|entry| entry.private == private_only)
            .map(|entry| {
                let state = match &entry.status {
                    DownloadStatus::Active(progress) => {
                        DownloadState::Active((progress * 100.0).round() as u8)
                    }
                    DownloadStatus::Finished => DownloadState::Finished,
                    DownloadStatus::Cancelled => DownloadState::Cancelled,
                    DownloadStatus::Failed(err) => DownloadState::Failed(err.clone()),
                };
                DownloadItem {
                    id: entry.id,
                    filename: entry.filename.clone(),
                    dest: entry.dest.clone(),
                    state,
                    can_retry: entry.is_retryable(),
                }
            })
            .collect()
    }

    fn notify(&self, private: bool, message: &str) {
        let listeners: Vec<_> = self
            .listeners
            .borrow()
            .iter()
            .map(|(_, cb)| Rc::clone(cb))
            .collect();
        for cb in listeners {
            cb(private, message);
        }
    }
}

fn strip_execute_bits(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let Ok(file) = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
        else {
            return;
        };
        let Ok(meta) = file.metadata() else {
            return;
        };
        if !meta.is_file() {
            return;
        }
        let mode = meta.permissions().mode();
        let safe = mode & !0o7111;
        if safe != mode {
            let _ = file.set_permissions(fs::Permissions::from_mode(safe));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Validates that a download retry URL is a well-formed `http://` or `https://` URL
/// without ASCII control characters.
pub fn is_safe_http_retry_url(raw: &str) -> Option<String> {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || origin_from_url(trimmed).is_none() {
        return None;
    }
    Some(trimmed.to_string())
}

pub fn is_potentially_dangerous_filename(filename: &str) -> bool {
    let lower = filename
        .trim_end_matches(|c: char| c == '.' || c.is_ascii_whitespace())
        .to_ascii_lowercase();
    if lower.contains(".so.") {
        return true;
    }
    [
        ".sh",
        ".bash",
        ".zsh",
        ".fish",
        ".lua",
        ".appimage",
        ".desktop",
        ".flatpakref",
        ".service",
        ".bin",
        ".run",
        ".elf",
        ".py",
        ".pyw",
        ".pl",
        ".rb",
        ".js",
        ".mjs",
        ".cjs",
        ".wasm",
        ".jar",
        ".exe",
        ".msi",
        ".bat",
        ".cmd",
        ".ps1",
        ".vbs",
        ".hta",
        ".lnk",
        ".scf",
        ".so",
        ".svg",
        ".svgz",
        ".html",
        ".htm",
        ".xhtml",
        ".deb",
        ".rpm",
        ".pkg.tar.zst",
        ".tar.zst",
        ".pkg",
        ".iso",
        ".img",
        ".dmg",
        ".apk",
        ".xpi",
        ".crx",
        ".docm",
        ".xlsm",
        ".pptm",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_executable_and_script_download_extensions() {
        assert!(is_potentially_dangerous_filename("installer.sh"));
        assert!(is_potentially_dangerous_filename("App.AppImage"));
        assert!(is_potentially_dangerous_filename("evil.desktop"));
        assert!(is_potentially_dangerous_filename("payload.EXE"));
        assert!(is_potentially_dangerous_filename("libevil.so.1"));
        assert!(is_potentially_dangerous_filename("poc.svg"));
        assert!(is_potentially_dangerous_filename("phish.html"));
        assert!(is_potentially_dangerous_filename("pkg.pkg.tar.zst"));
        assert!(is_potentially_dangerous_filename("disk.iso"));
        assert!(is_potentially_dangerous_filename("app.deb"));
        assert!(is_potentially_dangerous_filename("app.rpm"));
        assert!(is_potentially_dangerous_filename("archive.tar.zst"));
        assert!(is_potentially_dangerous_filename("disk.dmg"));
        assert!(is_potentially_dangerous_filename("app.apk"));
        assert!(is_potentially_dangerous_filename("ext.xpi"));
        assert!(is_potentially_dangerous_filename("ext.crx"));
        assert!(is_potentially_dangerous_filename("run.pyw"));
        assert!(is_potentially_dangerous_filename("run.vbs"));
        assert!(is_potentially_dangerous_filename("run.hta"));
        assert!(is_potentially_dangerous_filename("evil.lnk"));
        assert!(is_potentially_dangerous_filename("macro.docm"));
        assert!(is_potentially_dangerous_filename("macro.xlsm"));
        assert!(is_potentially_dangerous_filename("lib.so"));
        assert!(is_potentially_dangerous_filename("icon.svgz"));
        assert!(is_potentially_dangerous_filename("page.htm"));
        assert!(is_potentially_dangerous_filename("page.xhtml"));
        assert!(is_potentially_dangerous_filename("evil.sh."));
        assert!(is_potentially_dangerous_filename("evil.desktop. "));
        assert!(!is_potentially_dangerous_filename("notes.pdf"));
        assert!(!is_potentially_dangerous_filename("photo.png"));
    }

    #[cfg(unix)]
    #[test]
    fn strip_execute_bits_clears_exec_and_skips_symlinks() {
        use std::os::unix::fs::PermissionsExt;
        let base = env::temp_dir().join(format!("browser-app-dl-perms-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let regular = base.join("script.sh");
        fs::write(&regular, b"#!/bin/sh\necho hi\n").unwrap();
        fs::set_permissions(&regular, fs::Permissions::from_mode(0o6755)).unwrap();
        strip_execute_bits(&regular);
        assert_eq!(fs::metadata(&regular).unwrap().permissions().mode() & 0o7111, 0);

        let target = base.join("target.sh");
        fs::write(&target, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        let link = base.join("link.sh");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        strip_execute_bits(&link);
        assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o755);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn validates_http_retry_urls_and_rejects_unsafe_schemes() {
        assert_eq!(
            is_safe_http_retry_url(" https://example.com/file.tar.gz?a=1#frag "),
            Some("https://example.com/file.tar.gz?a=1#frag".to_string())
        );
        assert_eq!(
            is_safe_http_retry_url("http://localhost:8080/archive.zip"),
            Some("http://localhost:8080/archive.zip".to_string())
        );
        assert_eq!(is_safe_http_retry_url("file:///etc/passwd"), None);
        assert_eq!(is_safe_http_retry_url("data:text/plain,hello"), None);
        assert_eq!(is_safe_http_retry_url("javascript:alert(1)"), None);
        assert_eq!(is_safe_http_retry_url("ftp://example.com/file"), None);
        assert_eq!(is_safe_http_retry_url("blob:https://example.com/abc"), None);
        assert_eq!(is_safe_http_retry_url("https://example.com/a\nb"), None);
        assert_eq!(is_safe_http_retry_url("   "), None);
    }

    #[test]
    fn snapshot_and_retry_info_enforce_state_scheme_and_privacy() {
        let tracker = DownloadTracker::new(PathBuf::from("/tmp/dl"));
        let work = ContainerId::new("work").unwrap();
        {
            let mut entries = tracker.entries.borrow_mut();
            entries.push(DownloadEntry {
                id: 1,
                filename: "active.iso".into(),
                dest: PathBuf::from("/tmp/dl/active.iso"),
                url: Some("https://example.com/active.iso".into()),
                handle: None,
                cancelled: false,
                status: DownloadStatus::Active(0.5),
                last_pct: 50,
                private: false,
                container: Some(work.clone()),
            });
            entries.push(DownloadEntry {
                id: 2,
                filename: "cancelled.zip".into(),
                dest: PathBuf::from("/tmp/dl/cancelled.zip"),
                url: Some("https://example.com/cancelled.zip".into()),
                handle: None,
                cancelled: true,
                status: DownloadStatus::Cancelled,
                last_pct: 20,
                private: false,
                container: Some(work.clone()),
            });
            entries.push(DownloadEntry {
                id: 3,
                filename: "failed-local.bin".into(),
                dest: PathBuf::from("/tmp/dl/failed-local.bin"),
                url: None,
                handle: None,
                cancelled: false,
                status: DownloadStatus::Failed("io error".into()),
                last_pct: 0,
                private: false,
                container: None,
            });
            entries.push(DownloadEntry {
                id: 4,
                filename: "private-failed.pdf".into(),
                dest: PathBuf::from("/tmp/dl/private-failed.pdf"),
                url: Some("https://example.com/private.pdf".into()),
                handle: None,
                cancelled: false,
                status: DownloadStatus::Failed("network error".into()),
                last_pct: 10,
                private: true,
                container: None,
            });
            entries.push(DownloadEntry {
                id: 5,
                filename: "done.pdf".into(),
                dest: PathBuf::from("/tmp/dl/done.pdf"),
                url: Some("https://example.com/done.pdf".into()),
                handle: None,
                cancelled: false,
                status: DownloadStatus::Finished,
                last_pct: 100,
                private: false,
                container: Some(work.clone()),
            });
        }

        // Public snapshot hides private entry #4 and orders newest first.
        let public = tracker.snapshot(false);
        assert_eq!(public.iter().map(|d| d.id).collect::<Vec<_>>(), vec![5, 3, 2, 1]);
        assert!(!public[0].can_retry); // Finished
        assert!(!public[1].can_retry); // Failed without safe URL
        assert!(public[2].can_retry); // Cancelled with safe URL
        assert_eq!(public[2].state, DownloadState::Cancelled);
        assert!(!public[3].can_retry); // Active

        // Private entry #4 is invisible to retry_info(4, false) and visible with true.
        assert_eq!(tracker.retry_info(4, false), None);
        assert_eq!(
            tracker.retry_info(4, true),
            Some(("https://example.com/private.pdf".into(), true, None))
        );
        // Private views never expose or retry non-private downloads.
        assert_eq!(tracker.retry_info(2, true), None);
        assert!(tracker.snapshot(true).iter().all(|item| item.id == 4));

        // Cancelled entry returns its original container.
        assert_eq!(
            tracker.retry_info(2, false),
            Some(("https://example.com/cancelled.zip".into(), false, Some(work)))
        );
        // Active, finished, and URL-less failed entries cannot retry.
        assert_eq!(tracker.retry_info(1, false), None);
        assert_eq!(tracker.retry_info(3, false), None);
        assert_eq!(tracker.retry_info(5, false), None);

        // cancel() returns false when no live handle exists or privacy does not match.
        assert!(!tracker.cancel(1, false));
        assert!(!tracker.cancel(2, false));
        assert!(!tracker.cancel(4, true));
    }
}
