mod blocking;
mod downloads;
mod hints;
mod keys;
mod picker;
mod window;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use browser_core::{BrowserRuntime, HistoryStore, XdgPaths};
use gtk4::Application;
use gtk4::prelude::*;

const APP_ID: &str = "dev.local.browser";

fn main() {
    let paths = XdgPaths::from_env();
    let downloads_dir = paths.downloads_dir.clone();
    let history = HistoryStore::open(&paths.history_db)
        .or_else(|err| {
            eprintln!("history db open failed ({err}), falling back to in-memory store");
            HistoryStore::open_in_memory()
        })
        .expect("failed to initialize sqlite history store");

    let runtime = BrowserRuntime::new(paths).expect("failed to initialize LuaJIT runtime");
    if let Err(err) = runtime.reload() {
        eprintln!("init.lua failed to load, keeping defaults: {err}");
    }

    let runtime = Rc::new(runtime);
    let history = Rc::new(history);
    let downloads = downloads::DownloadTracker::new(downloads_dir);
    let filters: Rc<RefCell<Option<Rc<blocking::FilterManager>>>> = Rc::new(RefCell::new(None));
    let session_restored = Rc::new(Cell::new(false));
    let app = Application::builder().application_id(APP_ID).build();

    let runtime_ref = Rc::clone(&runtime);
    let history_ref = Rc::clone(&history);
    let downloads_ref = Rc::clone(&downloads);
    let filters_ref = Rc::clone(&filters);
    let restored_ref = Rc::clone(&session_restored);
    app.connect_activate(move |app| {
        let filter_mgr = {
            let mut slot = filters_ref.borrow_mut();
            if let Some(existing) = slot.as_ref() {
                Rc::clone(existing)
            } else {
                let created = blocking::FilterManager::new(&runtime_ref.paths());
                *slot = Some(Rc::clone(&created));
                created
            }
        };
        let opts = runtime_ref.options();
        let initial_tabs = if !restored_ref.replace(true) && opts.restore_session {
            history_ref
                .load_session()
                .ok()
                .filter(|tabs| !tabs.is_empty())
        } else {
            None
        };
        window::open_window(
            app,
            Rc::clone(&runtime_ref),
            Rc::clone(&history_ref),
            filter_mgr,
            Rc::clone(&downloads_ref),
            opts.default_container,
            false,
            None,
            initial_tabs,
        );
    });

    app.run();
}
