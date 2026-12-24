use std::cell::{Cell, RefCell};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use browser_core::{set_unix_mode_nofollow, unique_download_path};
use webkit6::NetworkSession;

type StatusListener = Rc<dyn Fn(bool, &str)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadState {
    Active(u8),
    Finished,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadItem {
    pub filename: String,
    pub dest: PathBuf,
    pub state: DownloadState,
}

enum DownloadStatus {
    Active(f64),
    Finished,
    Failed(String),
}

struct DownloadEntry {
    id: u64,
    filename: String,
    dest: PathBuf,
    status: DownloadStatus,
    last_pct: u8,
    private: bool,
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

    pub fn hook_session(self: &Rc<Self>, session: &NetworkSession, private: bool) {
        let tracker = Rc::clone(self);
        session.connect_download_started(move |_, download| {
            let id = tracker.next_id.get();
            tracker.next_id.set(id + 1);
            tracker.entries.borrow_mut().push(DownloadEntry {
                id,
                filename: "download".to_string(),
                dest: tracker.downloads_dir.clone(),
                status: DownloadStatus::Active(0.0),
                last_pct: 0,
                private,
            });

            {
                let tracker = Rc::clone(&tracker);
                download.connect_decide_destination(move |dl, suggested| {
                    let _ = fs::create_dir_all(&tracker.downloads_dir);
                    let _ = set_unix_mode_nofollow(&tracker.downloads_dir, 0o700);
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
                            entry.status = DownloadStatus::Failed(msg.clone());
                            (entry.filename.clone(), entry.dest.clone())
                        })
                    };
                    if let Some((filename, dest)) = info {
                        strip_execute_bits(&dest);
                        tracker.notify(private, &format!("Download failed ({filename}): {msg}"));
                    }
                });
            }
        });
    }

    pub fn downloads_dir(&self) -> PathBuf {
        self.downloads_dir.clone()
    }

    pub fn snapshot(&self, include_private: bool) -> Vec<DownloadItem> {
        let entries = self.entries.borrow();
        entries
            .iter()
            .rev()
            .filter(|entry| include_private || !entry.private)
            .map(|entry| {
                let state = match &entry.status {
                    DownloadStatus::Active(progress) => {
                        DownloadState::Active((progress * 100.0).round() as u8)
                    }
                    DownloadStatus::Finished => DownloadState::Finished,
                    DownloadStatus::Failed(err) => DownloadState::Failed(err.clone()),
                };
                DownloadItem {
                    filename: entry.filename.clone(),
                    dest: entry.dest.clone(),
                    state,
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

fn is_potentially_dangerous_filename(filename: &str) -> bool {
    let lower = filename.to_ascii_lowercase();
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
}
