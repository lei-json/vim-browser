mod blocking;
mod downloads;
mod hints;
mod keys;
mod link_find;
mod passwords;
mod picker;
mod reader;
mod sidebar;
mod theme;
mod which_key;
mod window;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use browser_core::{BrowserRuntime, HistoryStore, XdgPaths};
use gtk4::Application;
use gtk4::prelude::*;

const APP_ID: &str = "io.github.lei_json.vim_browser";

fn main() {
    if std::env::var_os("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS").is_some() {
        eprintln!(
            "[security warning] WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS is set — WebKit sandbox is DISABLED!"
        );
    }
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
    let session_coord = window::SessionCoordinator::new();
    let session_restored = Rc::new(Cell::new(false));
    let web_context_configured = Rc::new(Cell::new(false));
    let app = Application::builder().application_id(APP_ID).build();

    let runtime_ref = Rc::clone(&runtime);
    let history_ref = Rc::clone(&history);
    let downloads_ref = Rc::clone(&downloads);
    let filters_ref = Rc::clone(&filters);
    let coord_ref = Rc::clone(&session_coord);
    let restored_ref = Rc::clone(&session_restored);
    let configured_ref = Rc::clone(&web_context_configured);
    app.connect_activate(move |app| {
        theme::install();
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
        if !configured_ref.replace(true) {
            let paths = runtime_ref.paths();
            blocking::sync_shield_disabled_file(&history_ref, &paths.shield_disabled_file);
            blocking::configure_web_context(
                &paths,
                opts.block_enabled,
                opts.strip_cross_origin_referer,
            );
        }
        let saved_sessions = if !restored_ref.replace(true) && opts.restore_session {
            history_ref
                .load_sessions()
                .ok()
                .filter(|sessions| !sessions.is_empty())
        } else {
            None
        };
        if let Some(sessions) = saved_sessions {
            let max_id = sessions.iter().map(|(id, _)| *id).max().unwrap_or(0);
            coord_ref.seed_next_window_id(max_id);
            for (window_id, tabs) in sessions {
                window::open_window(
                    app,
                    Rc::clone(&runtime_ref),
                    Rc::clone(&history_ref),
                    Rc::clone(&filter_mgr),
                    Rc::clone(&downloads_ref),
                    Rc::clone(&coord_ref),
                    window_id,
                    opts.default_container.clone(),
                    false,
                    None,
                    Some(tabs),
                );
            }
        } else {
            let window_id = coord_ref.alloc_window_id();
            window::open_window(
                app,
                Rc::clone(&runtime_ref),
                Rc::clone(&history_ref),
                filter_mgr,
                Rc::clone(&downloads_ref),
                Rc::clone(&coord_ref),
                window_id,
                opts.default_container,
                false,
                None,
                None,
            );
        }
    });

    app.run();
}
