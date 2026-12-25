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
const STARTER_INIT_LUA: &str = include_str!("../../../examples/init.lua");

fn seed_default_config(init_lua: &std::path::Path) -> std::io::Result<bool> {
    if let Some(parent) = init_lua.parent() {
        let missing = parent.symlink_metadata().is_err();
        std::fs::create_dir_all(parent)?;
        if missing {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.open(init_lua) {
        Ok(mut file) => {
            use std::io::Write;
            file.write_all(STARTER_INIT_LUA.as_bytes())?;
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(err),
    }
}

const NO_SANDBOX_ENV: &str = "WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS";
const NO_SANDBOX_FLAG: &str = "--i-know-no-sandbox-is-dangerous";

#[derive(Debug, PartialEq, Eq)]
enum SandboxDecision {
    Enabled,
    AllowWithWarning,
    Refuse,
}

fn check_sandbox_env(env_val: Option<&std::ffi::OsStr>, has_override_flag: bool) -> SandboxDecision {
    let Some(raw) = env_val else {
        return SandboxDecision::Enabled;
    };
    if let Some(val) = raw.to_str() {
        let trimmed = val.trim();
        if trimmed.is_empty() || trimmed == "0" || trimmed.eq_ignore_ascii_case("false") {
            return SandboxDecision::Enabled;
        }
    }
    if has_override_flag {
        SandboxDecision::AllowWithWarning
    } else {
        SandboxDecision::Refuse
    }
}

fn configure_spellcheck(context: &webkit6::WebContext, enabled: bool) -> &'static str {
    if !enabled {
        context.set_spell_checking_enabled(false);
        return "Spellcheck off (all windows)";
    }
    let locales = gtk4::glib::language_names();
    let mut languages: Vec<_> = locales
        .iter()
        .map(|locale| locale.split(['.', '@']).next().unwrap_or_default())
        .filter(|locale| !matches!(*locale, "" | "C" | "POSIX"))
        .collect();
    languages.dedup();
    if languages.is_empty() {
        languages.push("en_US");
    }
    context.set_spell_checking_languages(&languages);
    let available = !context.spell_checking_languages().is_empty();
    context.set_spell_checking_enabled(available);
    if available {
        "Spellcheck on (all windows)"
    } else {
        "Spellcheck unavailable. Install an Enchant dictionary for your locale"
    }
}

fn main() {
    let env_val = std::env::var_os(NO_SANDBOX_ENV);
    let has_override_flag = std::env::args_os().any(|arg| arg == NO_SANDBOX_FLAG);
    match check_sandbox_env(env_val.as_deref(), has_override_flag) {
        SandboxDecision::Enabled => {}
        SandboxDecision::AllowWithWarning => {
            eprintln!(
                "[security warning] {NO_SANDBOX_ENV} is set and {NO_SANDBOX_FLAG} was passed — WebKit sandbox is DISABLED!"
            );
        }
        SandboxDecision::Refuse => {
            eprintln!(
                "[security error] refusing to start with {NO_SANDBOX_ENV} enabled. Pass {NO_SANDBOX_FLAG} if you explicitly accept running without the WebKit sandbox."
            );
            std::process::exit(1);
        }
    }
    let paths = XdgPaths::from_env();
    if let Err(err) = seed_default_config(&paths.init_lua) {
        eprintln!("failed to create starter {}: {err}", paths.init_lua.display());
    }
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
    session_coord.schedule_filter_updates();
    session_coord.schedule_hibernation(runtime.options().hibernate_after_secs);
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
        theme::install(&runtime_ref.highlights());
        let filter_mgr = {
            let mut slot = filters_ref.borrow_mut();
            if let Some(existing) = slot.as_ref() {
                Rc::clone(existing)
            } else {
                let created = match blocking::FilterManager::new(
                    &runtime_ref.paths(),
                    &runtime_ref.options().cookie_block_hosts,
                ) {
                    Ok(manager) => manager,
                    Err(err) => {
                        eprintln!("Cannot install cookie policy: {err}");
                        app.quit();
                        return;
                    }
                };
                *slot = Some(Rc::clone(&created));
                created
            }
        };
        let opts = runtime_ref.options();
        if !configured_ref.replace(true) {
            if let Some(context) = webkit6::WebContext::default() {
                configure_spellcheck(&context, opts.spellcheck);
            }
            let paths = runtime_ref.paths();
            blocking::sync_shield_disabled_file(&history_ref, &paths.shield_disabled_file);
            let ext_active = blocking::configure_web_context(
                &paths,
                opts.block_enabled,
                opts.strip_cross_origin_referer,
            );
            filter_mgr.set_extension_active(ext_active);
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

    if has_override_flag {
        let filtered: Vec<String> = std::env::args_os()
            .filter(|arg| arg != NO_SANDBOX_FLAG)
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        app.run_with_args(&filtered);
    } else {
        app.run();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use browser_core::{Mode, Options};

    #[test]
    #[ignore = "requires a GTK display and an Enchant dictionary for the current locale"]
    fn spellcheck_activates_a_dictionary() {
        gtk4::init().unwrap();
        let context = webkit6::WebContext::default().unwrap();
        configure_spellcheck(&context, true);
        assert!(context.is_spell_checking_enabled());
        assert!(!context.spell_checking_languages().is_empty());
        configure_spellcheck(&context, false);
        assert!(!context.is_spell_checking_enabled());
    }

    #[test]
    fn refuses_no_sandbox_env_without_explicit_flag() {
        use std::ffi::OsStr;
        assert_eq!(check_sandbox_env(None, false), SandboxDecision::Enabled);
        assert_eq!(check_sandbox_env(Some(OsStr::new("")), false), SandboxDecision::Enabled);
        assert_eq!(check_sandbox_env(Some(OsStr::new("0")), false), SandboxDecision::Enabled);
        assert_eq!(
            check_sandbox_env(Some(OsStr::new("false")), false),
            SandboxDecision::Enabled
        );
        assert_eq!(
            check_sandbox_env(Some(OsStr::new("FALSE")), false),
            SandboxDecision::Enabled
        );
        assert_eq!(check_sandbox_env(Some(OsStr::new("1")), false), SandboxDecision::Refuse);
        assert_eq!(check_sandbox_env(Some(OsStr::new("true")), false), SandboxDecision::Refuse);
        assert_eq!(
            check_sandbox_env(Some(OsStr::new("1")), true),
            SandboxDecision::AllowWithWarning
        );
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let invalid = OsStr::from_bytes(b"\xff\xfe");
            assert_eq!(check_sandbox_env(Some(invalid), false), SandboxDecision::Refuse);
            assert_eq!(
                check_sandbox_env(Some(invalid), true),
                SandboxDecision::AllowWithWarning
            );
        }
    }

    #[test]
    fn seeds_starter_config_once_and_preserves_existing_file_or_symlink() {
        let base = std::env::temp_dir().join(format!(
            "vim-browser-seed-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let init_lua = base.join("config/init.lua");

        assert!(seed_default_config(&init_lua).unwrap());
        let written = std::fs::read_to_string(&init_lua).unwrap();
        assert_eq!(written, STARTER_INIT_LUA);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file_mode = std::fs::metadata(&init_lua).unwrap().permissions().mode() & 0o777;
            let dir_mode = std::fs::metadata(init_lua.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(file_mode, 0o600);
            assert_eq!(dir_mode, 0o700);
        }

        // Never overwrite an existing user config.
        std::fs::write(&init_lua, "-- custom\n").unwrap();
        assert!(!seed_default_config(&init_lua).unwrap());
        assert_eq!(std::fs::read_to_string(&init_lua).unwrap(), "-- custom\n");

        // Never clobber a broken symlink (e.g., dotfiles repo link).
        #[cfg(unix)]
        {
            let broken = base.join("broken/init.lua");
            std::fs::create_dir_all(broken.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(base.join("nonexistent-target.lua"), &broken).unwrap();
            assert!(!seed_default_config(&broken).unwrap());
            assert!(broken.symlink_metadata().unwrap().file_type().is_symlink());
        }

        // Starter config loads cleanly and leaves built-in defaults unchanged.
        let paths = XdgPaths::from_base_dirs(
            base.join("config-rt"),
            base.join("data-rt"),
            base.join("cache-rt"),
        );
        let rt = BrowserRuntime::new(paths).unwrap();
        rt.load_lua(STARTER_INIT_LUA, "init.lua").unwrap();
        assert_eq!(rt.options(), Options::default());
        assert_eq!(rt.mode(), Mode::Normal);

        let _ = std::fs::remove_dir_all(&base);
    }
}
