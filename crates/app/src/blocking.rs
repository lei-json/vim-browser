use std::cell::{Cell, RefCell};
use std::fs;
use std::rc::Rc;

use browser_core::{STARTER_FILTERS_JSON, XdgPaths};
use gtk4::{gio, glib};
use webkit6::{UserContentFilter, UserContentFilterStore, UserContentManager};

type FilterReadyListener = Rc<dyn Fn()>;

/// Compiles and caches Safari/WebKit content blocker rule lists.
///
/// The built-in starter list is always compiled under `"starter"`. Any
/// `*.json` file in `paths.filters_dir` is also compiled under `"user-<stem>"`.
/// Callers must not hold a `RefCell` borrow of `BrowserState` when calling
/// `apply_to_ucm`, because WebKit may dispatch signals synchronously.
pub struct FilterManager {
    store: UserContentFilterStore,
    compiled: RefCell<Vec<UserContentFilter>>,
    listeners: RefCell<Vec<(u64, FilterReadyListener)>>,
    next_listener_id: Cell<u64>,
}

impl FilterManager {
    pub fn new(paths: &XdgPaths) -> Rc<Self> {
        let _ = fs::create_dir_all(&paths.filter_store_dir);
        let store_path = paths.filter_store_dir.to_string_lossy().into_owned();
        let store = UserContentFilterStore::new(&store_path);

        let manager = Rc::new(Self {
            store,
            compiled: RefCell::new(Vec::new()),
            listeners: RefCell::new(Vec::new()),
            next_listener_id: Cell::new(1),
        });

        let starter_bytes = glib::Bytes::from_static(STARTER_FILTERS_JSON.as_bytes());
        manager.compile_filter("starter".to_string(), &starter_bytes);

        if let Ok(entries) = fs::read_dir(&paths.filters_dir) {
            let mut files: Vec<_> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.is_file()
                        && path
                            .extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                })
                .collect();
            files.sort();

            for path in files {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("custom");
                let id = format!("user-{}", sanitize_filter_id(stem));
                match fs::read(&path) {
                    Ok(raw) => {
                        let bytes = glib::Bytes::from_owned(raw);
                        manager.compile_filter(id, &bytes);
                    }
                    Err(err) => {
                        eprintln!("failed to read content filter {}: {err}", path.display());
                    }
                }
            }
        }

        manager
    }

    pub fn add_listener<F>(&self, callback: F) -> u64
    where
        F: Fn() + 'static,
    {
        let id = self.next_listener_id.get();
        self.next_listener_id.set(id + 1);
        self.listeners.borrow_mut().push((id, Rc::new(callback)));
        id
    }

    pub fn remove_listener(&self, id: u64) {
        self.listeners.borrow_mut().retain(|(entry_id, _)| *entry_id != id);
    }

    pub fn apply_to_ucm(&self, ucm: &UserContentManager, enabled: bool) {
        ucm.remove_all_filters();
        if !enabled {
            return;
        }
        let filters = self.compiled.borrow().clone();
        for filter in &filters {
            ucm.add_filter(filter);
        }
    }

    #[allow(dead_code)]
    pub fn filter_count(&self) -> usize {
        self.compiled.borrow().len()
    }

    fn compile_filter(self: &Rc<Self>, id: String, bytes: &glib::Bytes) {
        let manager = Rc::clone(self);
        let id_for_cb = id.clone();
        self.store
            .save(&id, bytes, None::<&gio::Cancellable>, move |result| {
                match result {
                    Ok(filter) => {
                        manager.compiled.borrow_mut().push(filter);
                        let listeners: Vec<_> = manager
                            .listeners
                            .borrow()
                            .iter()
                            .map(|(_, cb)| Rc::clone(cb))
                            .collect();
                        for cb in listeners {
                            cb();
                        }
                    }
                    Err(err) => {
                        eprintln!("failed to compile content filter '{id_for_cb}': {err}");
                    }
                }
            });
    }
}

fn sanitize_filter_id(raw: &str) -> String {
    let sanitized: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "custom".to_string()
    } else {
        sanitized
    }
}
