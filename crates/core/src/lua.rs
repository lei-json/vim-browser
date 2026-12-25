use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::rc::Rc;

use mlua::chunk::ChunkMode;
use mlua::{Function, Lua, Result as LuaResult, Table, Value};

use crate::action::{Action, HostEffect, parse_action_name};
use crate::command::{ParsedCommand, ZoomArg, parse_command};
use crate::config::{ContainerId, Options, XdgPaths};
use crate::defaults::load_firefox_defaults;
use crate::fs_sec::{current_euid, is_trusted_unix_dir_mode, is_trusted_unix_mode};
use crate::fuzzy::PickerSource;
use crate::highlights::{Highlight, Highlights};
use crate::key::{KeyChord, parse_key_seq};
use crate::keymap::{CallbackId, KeyMatch, Keymap};
use crate::mode::{Mode, ModeMask};
use crate::url::{
    is_safe_search_template, is_valid_bang_key, resolve_input_with_bangs,
};

const LIVE_CALLBACKS_KEY: &str = "browser.live_callbacks";
const STAGED_CALLBACKS_KEY: &str = "browser.staged_callbacks";
const MAX_INIT_LUA_BYTES: u64 = 1_048_576;

#[cfg(unix)]
fn is_trusted_lua_dir(path: &Path) -> Result<bool, String> {
    let meta = fs::metadata(path).map_err(|e| format!("failed to stat {}: {e}", path.display()))?;
    let Some(euid) = current_euid() else {
        return Ok(false);
    };
    Ok(meta.is_dir() && is_trusted_unix_dir_mode(&meta, euid))
}

#[cfg(not(unix))]
fn is_trusted_lua_dir(path: &Path) -> Result<bool, String> {
    Ok(path.is_dir())
}

#[cfg(unix)]
fn check_parent_dir_trusted(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
        && !is_trusted_lua_dir(parent)?
    {
        return Err(format!(
            "refusing to load {}: parent directory {} is unsafe",
            path.display(),
            parent.display()
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_parent_dir_trusted(_path: &Path) -> Result<(), String> {
    Ok(())
}

fn read_trusted_lua_file(path: &Path) -> Result<String, String> {
    let link_meta =
        fs::symlink_metadata(path).map_err(|e| format!("failed to stat {}: {e}", path.display()))?;
    check_parent_dir_trusted(path)?;
    #[cfg(unix)]
    if link_meta.file_type().is_symlink() {
        use std::os::unix::fs::MetadataExt;
        let Some(euid) = current_euid() else {
            return Err(format!("refusing to load {}: cannot verify euid", path.display()));
        };
        if link_meta.uid() != 0 && link_meta.uid() != euid {
            return Err(format!(
                "refusing to load {}: symlink owner is untrusted",
                path.display()
            ));
        }
        if let Ok(resolved) = fs::canonicalize(path) {
            check_parent_dir_trusted(&resolved)?;
        }
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let file = opts
        .open(path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("failed to stat {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    #[cfg(unix)]
    {
        let Some(euid) = current_euid() else {
            return Err(format!("refusing to load {}: cannot verify euid", path.display()));
        };
        if !is_trusted_unix_mode(&meta, euid) {
            return Err(format!(
                "refusing to load {}: unsafe owner or group/world-writable permissions",
                path.display()
            ));
        }
    }
    let mut buf = Vec::new();
    file.take(MAX_INIT_LUA_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    if buf.len() as u64 > MAX_INIT_LUA_BYTES {
        return Err(format!(
            "refusing to load {}: exceeds {} bytes",
            path.display(),
            MAX_INIT_LUA_BYTES
        ));
    }
    String::from_utf8(buf).map_err(|e| format!("failed to read {}: {e}", path.display()))
}

fn sanitize_package_path(raw: &str) -> String {
    raw.split(';')
        .filter(|entry| {
            if entry.is_empty()
                || !entry.starts_with('/')
                || entry.bytes().any(|b| b < 0x20 || b == 0x7f)
            {
                return false;
            }
            let Some((prefix, _)) = entry.split_once('?') else {
                return false;
            };
            let dir_str = prefix.trim_end_matches('/');
            if dir_str.is_empty() {
                return false;
            }
            is_safe_lua_search_dir(Path::new(dir_str))
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn is_safe_lua_search_dir(dir: &Path) -> bool {
    let dir_str = dir.to_string_lossy();
    if dir_str.contains(';')
        || dir_str.contains('?')
        || dir_str.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return false;
    }
    is_trusted_lua_dir(dir).unwrap_or(false)
}

fn install_safe_lua_loader(lua: &Lua, package: &Table) -> LuaResult<()> {
    let loader = lua.create_function(|lua, mod_name: String| {
        if mod_name.is_empty()
            || mod_name.contains('\0')
            || mod_name.contains("..")
            || mod_name.contains('\\')
            || mod_name.starts_with('/')
        {
            return Ok(Value::String(lua.create_string("\n\tinvalid module name")?));
        }
        let pkg: Table = lua.globals().get("package")?;
        let search_path: String = pkg.get("path")?;
        let rel = mod_name.replace('.', "/");
        let mut misses = String::new();
        for template in search_path.split(';') {
            if template.is_empty() {
                continue;
            }
            let candidate = template.replace('?', &rel);
            let path = Path::new(&candidate);
            if !path.is_absolute() {
                continue;
            }
            match fs::symlink_metadata(path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    misses.push_str(&format!("\n\tno file '{candidate}'"));
                }
                Err(e) => {
                    misses.push_str(&format!("\n\tcannot stat '{candidate}': {e}"));
                }
                Ok(_) => match read_trusted_lua_file(path) {
                    Ok(src) => {
                        let chunk = lua
                            .load(&src)
                            .set_name(format!("@{candidate}"))
                            .set_mode(ChunkMode::Text)
                            .into_function()?;
                        return Ok(Value::Function(chunk));
                    }
                    Err(err) => {
                        return Err(mlua::Error::external(err));
                    }
                },
            }
        }
        Ok(Value::String(lua.create_string(&misses)?))
    })?;
    // LuaJIT 2.1 uses `package.loaders`; Lua 5.2+ uses `package.searchers`.
    let table_name = if matches!(package.get::<Value>("loaders")?, Value::Table(_)) {
        "loaders"
    } else {
        "searchers"
    };
    let loaders: Table = package.get(table_name)?;
    loaders.set(2, loader)?;
    let len = loaders.raw_len();
    for idx in 3..=len {
        loaders.set(idx, Value::Nil)?;
    }
    Ok(())
}

fn capture_builtin_modules(package: &Table) -> LuaResult<HashSet<String>> {
    let mut names = HashSet::new();
    for table_name in ["loaded", "preload"] {
        let tbl: Table = package.get(table_name)?;
        for pair in tbl.pairs::<Value, Value>() {
            let (key, _) = pair?;
            if let Value::String(s) = key
                && let Ok(name) = s.to_str()
            {
                names.insert(name.to_string());
            }
        }
    }
    Ok(names)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyHandleResult {
    Matched,
    Pending,
    Consumed,
    Unmatched,
}

struct AutocmdEntry {
    event: String,
    pattern: Option<String>,
    callback_id: CallbackId,
}

struct RuntimeState {
    options: Options,
    highlights: Highlights,
    keymap: Keymap,
    commands: BTreeMap<String, CallbackId>,
    autocmds: Vec<AutocmdEntry>,
    next_callback_id: u64,
    defaults_loaded: bool,
}

impl RuntimeState {
    fn new_with_defaults() -> Self {
        let options = Options::default();
        let highlights = Highlights::with_defaults();
        let mut keymap = Keymap::new();
        let defaults_loaded = options.firefox_defaults;
        if defaults_loaded {
            load_firefox_defaults(&mut keymap, options.quit_shortcut);
        }
        Self {
            options,
            highlights,
            keymap,
            commands: BTreeMap::new(),
            autocmds: Vec::new(),
            next_callback_id: 1,
            defaults_loaded,
        }
    }

    fn alloc_callback_id(&mut self) -> CallbackId {
        let id = CallbackId(self.next_callback_id);
        self.next_callback_id += 1;
        id
    }
}

struct LiveTabState {
    tab_id: Option<u64>,
    url: String,
    title: String,
    mode: Mode,
}

struct RuntimeInner {
    paths: XdgPaths,
    live: RuntimeState,
    staging: Option<RuntimeState>,
    tab: LiveTabState,
    effects: Vec<HostEffect>,
}

impl RuntimeInner {
    fn active_state(&self) -> &RuntimeState {
        self.staging.as_ref().unwrap_or(&self.live)
    }

    fn active_state_mut(&mut self) -> &mut RuntimeState {
        self.staging.as_mut().unwrap_or(&mut self.live)
    }

    fn active_callbacks_key(&self) -> &'static str {
        if self.staging.is_some() {
            STAGED_CALLBACKS_KEY
        } else {
            LIVE_CALLBACKS_KEY
        }
    }
}

pub struct BrowserRuntime {
    lua: Lua,
    inner: Rc<RefCell<RuntimeInner>>,
    base_package_path: String,
    builtin_modules: HashSet<String>,
}

impl BrowserRuntime {
    pub fn new(paths: XdgPaths) -> LuaResult<Self> {
        let lua = Lua::new();
        let package: Table = lua.globals().get("package")?;
        let raw_package_path = package.get::<String>("path")?;
        let base_package_path = sanitize_package_path(&raw_package_path);
        package.set("cpath", "")?;
        let builtin_modules = capture_builtin_modules(&package)?;
        install_safe_lua_loader(&lua, &package)?;

        let live_callbacks = lua.create_table()?;
        lua.set_named_registry_value(LIVE_CALLBACKS_KEY, live_callbacks)?;

        let inner = Rc::new(RefCell::new(RuntimeInner {
            paths,
            live: RuntimeState::new_with_defaults(),
            staging: None,
            tab: LiveTabState {
                tab_id: None,
                url: "about:blank".to_string(),
                title: String::new(),
                mode: Mode::Normal,
            },
            effects: Vec::new(),
        }));

        let runtime = Self {
            lua,
            inner,
            base_package_path,
            builtin_modules,
        };
        runtime.refresh_package_path()?;
        runtime.install_api()?;
        Ok(runtime)
    }

    pub fn paths(&self) -> XdgPaths {
        self.inner.borrow().paths.clone()
    }

    pub fn options(&self) -> Options {
        self.inner.borrow().live.options.clone()
    }

    pub fn highlights(&self) -> Highlights {
        self.inner.borrow().live.highlights.clone()
    }

    pub fn keymap(&self) -> Keymap {
        self.inner.borrow().live.keymap.clone()
    }

    pub fn sync_active_tab(&self, tab_id: Option<u64>, url: String, title: String) {
        let mut inner = self.inner.borrow_mut();
        inner.tab.tab_id = tab_id;
        inner.tab.url = url;
        inner.tab.title = title;
    }

    pub fn set_mode(&self, mode: Mode) {
        let mut inner = self.inner.borrow_mut();
        inner.tab.mode = mode;
        inner.live.keymap.reset_pending();
    }

    pub fn mode(&self) -> Mode {
        self.inner.borrow().tab.mode
    }

    /// Loads `paths.init_lua` if present, or resets to built-in defaults if missing.
    pub fn reload(&self) -> Result<Vec<HostEffect>, String> {
        let init_path = self.inner.borrow().paths.init_lua.clone();
        match fs::symlink_metadata(&init_path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                self.load_lua("", "defaults")?;
            }
            Err(err) => {
                return Err(format!("failed to stat {}: {err}", init_path.display()));
            }
            Ok(_) => {
                let src = read_trusted_lua_file(&init_path)?;
                let chunk_name = init_path.to_string_lossy().into_owned();
                self.load_lua(&src, &chunk_name)?;
            }
        }
        Ok(self.drain_effects())
    }

    /// Evaluates a Lua chunk against a fresh staged state and callback table.
    ///
    /// Built-in Firefox defaults are loaded into the staged keymap before the
    /// chunk runs. Setting `b.opt.firefox_defaults = false` removes only
    /// default-origin bindings, preserving user bindings regardless of order.
    /// Non-builtin entries in `package.loaded` are cleared before evaluation so
    /// user modules under `lua/` re-run and pick up edits on reload.
    /// On any error, the staged state, callbacks, and `package.loaded` revert
    /// to their previous live snapshot.
    pub fn load_lua(&self, src: &str, chunk_name: &str) -> Result<(), String> {
        self.refresh_package_path().map_err(|e| e.to_string())?;

        let staged_callbacks = self.lua.create_table().map_err(|e| e.to_string())?;
        self.lua
            .set_named_registry_value(STAGED_CALLBACKS_KEY, staged_callbacks)
            .map_err(|e| e.to_string())?;

        let saved_modules = match self.snapshot_and_clear_user_modules() {
            Ok(modules) => modules,
            Err(err) => {
                let _ = self
                    .lua
                    .set_named_registry_value(STAGED_CALLBACKS_KEY, Value::Nil);
                return Err(err.to_string());
            }
        };

        let saved_effects = {
            let mut inner = self.inner.borrow_mut();
            inner.staging = Some(RuntimeState::new_with_defaults());
            std::mem::take(&mut inner.effects)
        };

        let result = self
            .lua
            .load(src)
            .set_name(chunk_name)
            .set_mode(ChunkMode::Text)
            .exec();

        match result {
            Ok(()) => {
                let staged_table = match self.lua.named_registry_value::<Table>(STAGED_CALLBACKS_KEY) {
                    Ok(table) => table,
                    Err(err) => {
                        self.rollback_reload(saved_modules, saved_effects);
                        return Err(err.to_string());
                    }
                };
                if let Err(err) = self
                    .lua
                    .set_named_registry_value(LIVE_CALLBACKS_KEY, staged_table)
                {
                    self.rollback_reload(saved_modules, saved_effects);
                    return Err(err.to_string());
                }
                let _ = self
                    .lua
                    .set_named_registry_value(STAGED_CALLBACKS_KEY, Value::Nil);

                let mut inner = self.inner.borrow_mut();
                if let Some(mut staged) = inner.staging.take() {
                    staged.keymap.reset_pending();
                    inner.live = staged;
                }
                inner.effects = saved_effects;
                Ok(())
            }
            Err(err) => {
                self.rollback_reload(saved_modules, saved_effects);
                Err(err.to_string())
            }
        }
    }

    fn rollback_reload(&self, saved_modules: Vec<(Value, Value)>, saved_effects: Vec<HostEffect>) {
        let _ = self.restore_user_modules(saved_modules);
        let _ = self
            .lua
            .set_named_registry_value(STAGED_CALLBACKS_KEY, Value::Nil);
        let mut inner = self.inner.borrow_mut();
        inner.staging = None;
        inner.effects = saved_effects;
    }

    pub fn handle_key(&self, mode: Mode, chord: KeyChord) -> (KeyHandleResult, Vec<HostEffect>) {
        let matched = {
            let mut inner = self.inner.borrow_mut();
            inner.tab.mode = mode;
            inner.live.keymap.resolve(mode, chord)
        };

        let result = match matched {
            KeyMatch::Pending => KeyHandleResult::Pending,
            KeyMatch::Consumed => KeyHandleResult::Consumed,
            KeyMatch::Unmatched => KeyHandleResult::Unmatched,
            KeyMatch::Matched(action) => {
                self.execute_action(action);
                KeyHandleResult::Matched
            }
        };

        (result, self.drain_effects())
    }

    pub fn complete_command(
        &self,
        line: &str,
        pages: &[crate::PickerItem],
        containers: &[String],
    ) -> Vec<crate::completion::Completion> {
        let inner = self.inner.borrow();
        let live = &inner.live;
        crate::completion::complete(line, live.commands.keys(), &live.options, pages, containers)
    }

    pub fn run_command(&self, line: &str) -> (Result<(), String>, Vec<HostEffect>) {
        let res = self.execute_command_line(line);
        (res, self.drain_effects())
    }

    pub fn fire_autocmd(&self, event: &str, url: &str, tab_id: Option<u64>) -> Vec<HostEffect> {
        let matching: Vec<CallbackId> = {
            let inner = self.inner.borrow();
            inner
                .live
                .autocmds
                .iter()
                .filter(|a| a.event == event)
                .filter(|a| match &a.pattern {
                    Some(pat) => wildcard_match(pat, url),
                    None => true,
                })
                .map(|a| a.callback_id)
                .collect()
        };

        for cb_id in matching {
            if let Err(err) = self.invoke_autocmd_callback(cb_id, event, url, tab_id) {
                self.push_effect(HostEffect::Notify(format!("autocmd error: {err}")));
            }
        }
        self.drain_effects()
    }

    fn execute_action(&self, action: Action) {
        match action {
            Action::LuaCallback(id) => {
                if let Err(err) = self.invoke_unit_callback(id) {
                    self.push_effect(HostEffect::Notify(format!("lua error: {err}")));
                }
            }
            Action::CommandString(cmd) => {
                if let Err(err) = self.execute_command_line(&cmd) {
                    self.push_effect(HostEffect::Notify(err));
                }
            }
            Action::SetMode(mode) => {
                self.set_mode(mode);
                self.push_effect(HostEffect::SetMode(mode));
            }
            other => {
                if let Some(effect) = other.to_host_effect() {
                    self.push_effect(effect);
                }
            }
        }
    }

    fn execute_command_line(&self, line: &str) -> Result<(), String> {
        let cmd = parse_command(line).map_err(|e| e.to_string())?;
        match cmd {
            ParsedCommand::Open(raw) => {
                let (template, bangs) = {
                    let inner = self.inner.borrow();
                    let opts = &inner.live.options;
                    (opts.search_url_template.clone(), opts.search_bangs.clone())
                };
                let url = resolve_input_with_bangs(&raw, &template, &bangs);
                self.push_effect(HostEffect::OpenUrl(url));
            }
            ParsedCommand::TabNew(raw) => {
                let url = raw.map(|r| {
                    let (template, bangs) = {
                        let inner = self.inner.borrow();
                        let opts = &inner.live.options;
                        (opts.search_url_template.clone(), opts.search_bangs.clone())
                    };
                    resolve_input_with_bangs(&r, &template, &bangs)
                });
                self.push_effect(HostEffect::NewTab {
                    url,
                    container: None,
                    private: false,
                });
            }
            ParsedCommand::TabClose => self.push_effect(HostEffect::CloseTab),
            ParsedCommand::Reload => self.push_effect(HostEffect::Reload),
            ParsedCommand::HardReload => self.push_effect(HostEffect::HardReload),
            ParsedCommand::Back => self.push_effect(HostEffect::Back),
            ParsedCommand::Forward => self.push_effect(HostEffect::Forward),
            ParsedCommand::Stop => self.push_effect(HostEffect::Stop),
            ParsedCommand::Container(id) => self.push_effect(HostEffect::SwitchContainer(id)),
            ParsedCommand::Quit => self.push_effect(HostEffect::Quit),
            ParsedCommand::Mode(mode) => {
                self.set_mode(mode);
                self.push_effect(HostEffect::SetMode(mode));
            }
            ParsedCommand::Map { modes, lhs, rhs } => {
                let mask =
                    ModeMask::parse(&modes).ok_or_else(|| format!("invalid mode '{modes}'"))?;
                let leader = self.inner.borrow().live.options.leader.clone();
                let seq = parse_key_seq(&lhs, &leader).map_err(|e| e.to_string())?;
                let action = parse_rhs_string(&rhs)?;
                self.inner.borrow_mut().live.keymap.set(mask, seq, action, None);
            }
            ParsedCommand::Unmap { modes, lhs } => {
                let mask =
                    ModeMask::parse(&modes).ok_or_else(|| format!("invalid mode '{modes}'"))?;
                let leader = self.inner.borrow().live.options.leader.clone();
                let seq = parse_key_seq(&lhs, &leader).map_err(|e| e.to_string())?;
                self.inner.borrow_mut().live.keymap.del(mask, &seq);
            }
            ParsedCommand::Find(query) => {
                if query.is_empty() {
                    self.push_effect(HostEffect::FindOpen { links_only: false });
                } else {
                    self.push_effect(HostEffect::FindQuery(query));
                }
            }
            ParsedCommand::Zoom(ZoomArg::In) => self.push_effect(HostEffect::ZoomIn),
            ParsedCommand::Zoom(ZoomArg::Out) => self.push_effect(HostEffect::ZoomOut),
            ParsedCommand::Zoom(ZoomArg::Reset) => self.push_effect(HostEffect::ZoomReset),
            ParsedCommand::Zoom(ZoomArg::Set(v)) => self.push_effect(HostEffect::ZoomSet(v)),
            ParsedCommand::Js(enabled) => {
                let tab_id = self.inner.borrow().tab.tab_id;
                self.push_effect(HostEffect::SetTabJs { tab_id, enabled });
            }
            ParsedCommand::Shield(arg) => self.push_effect(HostEffect::ToggleShield(arg)),
            ParsedCommand::ShieldUpdate => self.push_effect(HostEffect::UpdateFilters),
            ParsedCommand::Pick => self.push_effect(HostEffect::OpenPicker(PickerSource::All)),
            ParsedCommand::ClearData(target) => self.push_effect(HostEffect::ClearData(target)),
            ParsedCommand::Sidebar(kind) => self.push_effect(HostEffect::ToggleSidebar(kind)),
            ParsedCommand::Hint(mode) => self.push_effect(HostEffect::StartHints(mode)),
            ParsedCommand::Perm(action) => self.push_effect(HostEffect::PermissionCommand(action)),
            ParsedCommand::Bookmark => self.push_effect(HostEffect::BookmarkPage),
            ParsedCommand::Source => self.push_effect(HostEffect::ReloadConfig),
            ParsedCommand::Reader => self.push_effect(HostEffect::ToggleReader),
            ParsedCommand::ToggleSpellcheck => self.push_effect(HostEffect::ToggleSpellcheck),
            ParsedCommand::ToggleMute => self.push_effect(HostEffect::ToggleMute),
            ParsedCommand::TogglePlayback => self.push_effect(HostEffect::TogglePlayback),
            ParsedCommand::ListMarks => self.push_effect(HostEffect::ListMarks),
            ParsedCommand::DeleteMarks(names) => self.push_effect(HostEffect::DeleteMarks(names)),
            ParsedCommand::ListJumps => self.push_effect(HostEffect::ListJumps),
            ParsedCommand::ImportFirefox(path) => self.push_effect(HostEffect::ImportFirefox(path)),
            ParsedCommand::Session(action) => self.push_effect(HostEffect::Session(action)),
            ParsedCommand::Hibernate => self.push_effect(HostEffect::Hibernate),
            ParsedCommand::TogglePin => self.push_effect(HostEffect::TogglePin),
            ParsedCommand::DevTools => self.push_effect(HostEffect::ToggleDevTools),
            ParsedCommand::Password(mode) => self.push_effect(HostEffect::Password(mode)),
            ParsedCommand::WhichKey => self.push_effect(HostEffect::ToggleWhichKey),
            ParsedCommand::Custom { name, args } => {
                let cb_id = self
                    .inner
                    .borrow()
                    .live
                    .commands
                    .get(&name)
                    .copied()
                    .ok_or_else(|| format!("unknown command ':{name}'"))?;
                self.invoke_command_callback(cb_id, &name, &args)
                    .map_err(|e| format!("command ':{name}' error: {e}"))?;
            }
        }
        Ok(())
    }

    fn invoke_unit_callback(&self, id: CallbackId) -> LuaResult<()> {
        let tbl: Table = self.lua.named_registry_value(LIVE_CALLBACKS_KEY)?;
        let func: Function = tbl.get(id.0)?;
        func.call::<()>(())
    }

    fn invoke_command_callback(&self, id: CallbackId, name: &str, args: &[String]) -> LuaResult<()> {
        let tbl: Table = self.lua.named_registry_value(LIVE_CALLBACKS_KEY)?;
        let func: Function = tbl.get(id.0)?;
        let ctx = self.lua.create_table()?;
        ctx.set("name", name)?;
        let args_tbl = self.lua.create_table()?;
        for (i, arg) in args.iter().enumerate() {
            args_tbl.set(i + 1, arg.as_str())?;
        }
        ctx.set("args", args_tbl)?;
        ctx.set("raw", args.join(" "))?;
        func.call::<()>(ctx)
    }

    fn invoke_autocmd_callback(
        &self,
        id: CallbackId,
        event: &str,
        url: &str,
        tab_id: Option<u64>,
    ) -> LuaResult<()> {
        let tbl: Table = self.lua.named_registry_value(LIVE_CALLBACKS_KEY)?;
        let func: Function = tbl.get(id.0)?;
        let ctx = self.lua.create_table()?;
        ctx.set("event", event)?;
        ctx.set("url", url)?;
        if let Some(tid) = tab_id {
            ctx.set("tab_id", tid)?;
        }
        func.call::<()>(ctx)
    }

    fn push_effect(&self, effect: HostEffect) {
        self.inner.borrow_mut().effects.push(effect);
    }

    fn drain_effects(&self) -> Vec<HostEffect> {
        std::mem::take(&mut self.inner.borrow_mut().effects)
    }

    fn refresh_package_path(&self) -> LuaResult<()> {
        let dirs = self.inner.borrow().paths.lua_search_dirs();
        let mut segments = Vec::new();
        for dir in dirs {
            if !is_safe_lua_search_dir(&dir) {
                continue;
            }
            let dir_str = dir.to_string_lossy();
            segments.push(format!("{dir_str}/?.lua"));
            segments.push(format!("{dir_str}/?/init.lua"));
        }
        if !self.base_package_path.is_empty() {
            segments.push(self.base_package_path.clone());
        }
        let package: Table = self.lua.globals().get("package")?;
        package.set("path", segments.join(";"))?;
        package.set("cpath", "")?;
        Ok(())
    }

    fn is_builtin_module(&self, key: &Value) -> bool {
        matches!(
            key,
            Value::String(s)
                if s.to_str()
                    .is_ok_and(|name| self.builtin_modules.contains(&*name))
        )
    }

    fn user_loaded_entries(&self, loaded: &Table) -> LuaResult<Vec<(Value, Value)>> {
        let mut entries = Vec::new();
        for pair in loaded.pairs::<Value, Value>() {
            let (key, val) = pair?;
            if !self.is_builtin_module(&key) {
                entries.push((key, val));
            }
        }
        Ok(entries)
    }

    fn snapshot_and_clear_user_modules(&self) -> LuaResult<Vec<(Value, Value)>> {
        let loaded: Table = self
            .lua
            .globals()
            .get::<Table>("package")?
            .get("loaded")?;
        let snapshot = self.user_loaded_entries(&loaded)?;
        for (key, _) in &snapshot {
            loaded.set(key.clone(), Value::Nil)?;
        }
        Ok(snapshot)
    }

    fn restore_user_modules(&self, snapshot: Vec<(Value, Value)>) -> LuaResult<()> {
        let loaded: Table = self
            .lua
            .globals()
            .get::<Table>("package")?
            .get("loaded")?;
        for (key, _) in self.user_loaded_entries(&loaded)? {
            loaded.set(key, Value::Nil)?;
        }
        for (key, val) in snapshot {
            loaded.set(key, val)?;
        }
        Ok(())
    }

    fn install_api(&self) -> LuaResult<()> {
        let b = self.lua.create_table()?;

        b.set("opt", self.build_opt_table()?)?;
        b.set("keymap", self.build_keymap_table()?)?;
        b.set("cmd", self.build_cmd_table()?)?;
        b.set("autocmd", self.build_autocmd_table()?)?;
        b.set("tab", self.build_tab_table()?)?;
        b.set("container", self.build_container_table()?)?;
        b.set("mode", self.build_mode_table()?)?;
        b.set("clipboard", self.build_clipboard_table()?)?;
        b.set("picker", self.build_picker_table()?)?;

        let inner = Rc::clone(&self.inner);
        b.set(
            "notify",
            self.lua.create_function(move |_, msg: String| {
                inner.borrow_mut().effects.push(HostEffect::Notify(msg));
                Ok(())
            })?,
        )?;

        let inner = Rc::clone(&self.inner);
        b.set(
            "reload",
            self.lua.create_function(move |_, ()| {
                inner.borrow_mut().effects.push(HostEffect::ReloadConfig);
                Ok(())
            })?,
        )?;

        let inner = Rc::clone(&self.inner);
        b.set(
            "set_hl",
            self.lua
                .create_function(move |_, (group, opts): (String, Table)| {
                    let hl = parse_highlight_table(&opts)?;
                    inner
                        .borrow_mut()
                        .active_state_mut()
                        .highlights
                        .set(&group, hl)
                        .map_err(mlua::Error::external)?;
                    Ok(())
                })?,
        )?;

        let inner = Rc::clone(&self.inner);
        b.set(
            "get_hl",
            self.lua.create_function(move |lua, group: String| {
                let hl = inner.borrow().active_state().highlights.resolve(&group);
                let tbl = lua.create_table()?;
                if let Some(fg) = hl.fg {
                    tbl.set("fg", fg)?;
                }
                if let Some(bg) = hl.bg {
                    tbl.set("bg", bg)?;
                }
                if let Some(border) = hl.border {
                    tbl.set("border", border)?;
                }
                if let Some(bold) = hl.bold {
                    tbl.set("bold", bold)?;
                }
                if let Some(radius) = hl.radius {
                    tbl.set("radius", radius)?;
                }
                if let Some(font_size) = hl.font_size {
                    tbl.set("font_size", font_size)?;
                }
                if let Some(font_family) = hl.font_family {
                    tbl.set("font_family", font_family)?;
                }
                Ok(tbl)
            })?,
        )?;

        self.lua.globals().set("b", b)?;
        Ok(())
    }

    fn build_opt_table(&self) -> LuaResult<Table> {
        let opt = self.lua.create_table()?;
        let mt = self.lua.create_table()?;

        let inner = Rc::clone(&self.inner);
        mt.set(
            "__index",
            self.lua.create_function(move |lua, (_tbl, key): (Table, String)| {
                let inner = inner.borrow();
                let o = &inner.active_state().options;
                let val = match key.as_str() {
                    "home_url" => Value::String(lua.create_string(&o.home_url)?),
                    "default_container" => {
                        Value::String(lua.create_string(o.default_container.as_str())?)
                    }
                    "leader" => Value::String(lua.create_string(&o.leader)?),
                    "firefox_defaults" => Value::Boolean(o.firefox_defaults),
                    "quit_shortcut" => Value::Boolean(o.quit_shortcut),
                    "auto_update_filters" => Value::Boolean(o.auto_update_filters),
                    "spellcheck" => Value::Boolean(o.spellcheck),
                    "autoplay" => Value::Boolean(o.autoplay),
                    "js_enabled" => Value::Boolean(o.js_enabled),
                    "block_enabled" => Value::Boolean(o.block_enabled),
                    "strip_tracking" => Value::Boolean(o.strip_tracking),
                    "https_only" => Value::Boolean(o.https_only),
                    "cookie_block_hosts" => Value::Table(lua.create_sequence_from(o.cookie_block_hosts.clone())?),
                    "cookie_policy" => Value::String(lua.create_string(o.cookie_policy.as_str())?),
                    "webrtc_enabled" => Value::Boolean(o.webrtc_enabled),
                    "media_stream_enabled" => Value::Boolean(o.media_stream_enabled),
                    "webgl_enabled" => Value::Boolean(o.webgl_enabled),
                    "encrypted_media_enabled" => Value::Boolean(o.encrypted_media_enabled),
                    "strip_cross_origin_referer" => Value::Boolean(o.strip_cross_origin_referer),
                    "clear_data_on_exit" => Value::Boolean(o.clear_data_on_exit),
                    "hibernate_after_secs" => Value::Integer(o.hibernate_after_secs.into()),
                    "restore_session" => Value::Boolean(o.restore_session),
                    "search_url_template" => {
                        Value::String(lua.create_string(&o.search_url_template)?)
                    }
                    "search_bangs" => {
                        let tbl = lua.create_table()?;
                        for (key, template) in &o.search_bangs {
                            tbl.set(key.as_str(), template.as_str())?;
                        }
                        Value::Table(tbl)
                    }
                    "password_provider" => {
                        Value::String(lua.create_string(&o.password_provider)?)
                    }
                    "password_db" => match &o.password_db {
                        Some(db) => Value::String(lua.create_string(db)?),
                        None => Value::Nil,
                    },
                    "password_command" => match &o.password_command {
                        Some(cmd) => Value::String(lua.create_string(cmd)?),
                        None => Value::Nil,
                    },
                    _ => Value::Nil,
                };
                Ok(val)
            })?,
        )?;

        let inner = Rc::clone(&self.inner);
        mt.set(
            "__newindex",
            self.lua.create_function(move |_, (_tbl, key, val): (Table, String, Value)| {
                let mut inner = inner.borrow_mut();
                let state = inner.active_state_mut();
                match key.as_str() {
                    "home_url" => state.options.home_url = expect_string(val, "home_url")?,
                    "default_container" => {
                        let raw = expect_string(val, "default_container")?;
                        state.options.default_container =
                            ContainerId::new(&raw).map_err(mlua::Error::external)?;
                    }
                    "leader" => state.options.leader = expect_string(val, "leader")?,
                    "firefox_defaults" => {
                        let enabled = expect_bool(val, "firefox_defaults")?;
                        let prev = state.options.firefox_defaults;
                        state.options.firefox_defaults = enabled;
                        if prev && !enabled {
                            state.keymap.clear_defaults();
                            state.defaults_loaded = false;
                        } else if !prev && enabled && !state.defaults_loaded {
                            load_firefox_defaults(&mut state.keymap, state.options.quit_shortcut);
                            state.defaults_loaded = true;
                        }
                    }
                    "quit_shortcut" => {
                        let enabled = expect_bool(val, "quit_shortcut")?;
                        let prev = state.options.quit_shortcut;
                        state.options.quit_shortcut = enabled;
                        if state.options.firefox_defaults && prev && !enabled {
                            if let Ok(seq) = parse_key_seq("<C-q>", " ") {
                                state.keymap.del_default(ModeMask::NORMAL_INSERT, &seq);
                            }
                        } else if state.options.firefox_defaults
                            && !prev
                            && enabled
                            && let Ok(seq) = parse_key_seq("<C-q>", " ")
                        {
                            state.keymap.set_default(
                                ModeMask::NORMAL_INSERT,
                                seq,
                                Action::Quit,
                                Some("Quit browser".to_string()),
                            );
                        }
                    }
                    "auto_update_filters" => {
                        state.options.auto_update_filters = expect_bool(val, "auto_update_filters")?;
                    }
                    "spellcheck" => state.options.spellcheck = expect_bool(val, "spellcheck")?,
                    "autoplay" => state.options.autoplay = expect_bool(val, "autoplay")?,
                    "js_enabled" => state.options.js_enabled = expect_bool(val, "js_enabled")?,
                    "block_enabled" => {
                        state.options.block_enabled = expect_bool(val, "block_enabled")?;
                    }
                    "strip_tracking" => {
                        state.options.strip_tracking = expect_bool(val, "strip_tracking")?;
                    }
                    "https_only" => {
                        state.options.https_only = expect_bool(val, "https_only")?;
                    }
                    "cookie_block_hosts" => {
                        let Value::Table(table) = val else {
                            return Err(mlua::Error::external("cookie_block_hosts expects a list"));
                        };
                        let mut hosts = Vec::new();
                        for pair in table.pairs::<Value, Value>() {
                            let (Value::Integer(index), Value::String(raw)) = pair? else {
                                return Err(mlua::Error::external("expected a list of cookie hosts"));
                            };
                            let host = raw.to_str()?.to_ascii_lowercase();
                            if !(1..=256).contains(&index) || host.len() > 253 ||
                                host.split('.').any(|label| label.is_empty() || label.len() > 63
                                    || label.starts_with('-') || label.ends_with('-')
                                    || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
                            {
                                return Err(mlua::Error::external("invalid cookie host or list index"));
                            }
                            hosts.push((index, host));
                        }
                        hosts.sort_unstable();
                        state.options.cookie_block_hosts = hosts.into_iter().map(|(_, host)| host).collect();
                    }
                    "cookie_policy" => {
                        let raw = expect_string(val, "cookie_policy")?;
                        state.options.cookie_policy = crate::CookiePolicy::parse(&raw).ok_or_else(
                            || {
                                mlua::Error::external(format!(
                                    "invalid cookie_policy '{raw}' (expected itp, block_third_party, or block_all)"
                                ))
                            },
                        )?;
                    }
                    "webrtc_enabled" => {
                        state.options.webrtc_enabled = expect_bool(val, "webrtc_enabled")?;
                    }
                    "media_stream_enabled" => {
                        state.options.media_stream_enabled =
                            expect_bool(val, "media_stream_enabled")?;
                    }
                    "webgl_enabled" => {
                        state.options.webgl_enabled = expect_bool(val, "webgl_enabled")?;
                    }
                    "encrypted_media_enabled" => {
                        state.options.encrypted_media_enabled =
                            expect_bool(val, "encrypted_media_enabled")?;
                    }
                    "strip_cross_origin_referer" => {
                        state.options.strip_cross_origin_referer =
                            expect_bool(val, "strip_cross_origin_referer")?;
                    }
                    "clear_data_on_exit" => {
                        state.options.clear_data_on_exit =
                            expect_bool(val, "clear_data_on_exit")?;
                    }
                    "hibernate_after_secs" => {
                        let Value::Integer(seconds) = val else {
                            return Err(mlua::Error::external("hibernate_after_secs must be an integer"));
                        };
                        state.options.hibernate_after_secs = u32::try_from(seconds)
                            .map_err(|_| mlua::Error::external("hibernate_after_secs out of range"))?;
                    }
                    "restore_session" => {
                        state.options.restore_session = expect_bool(val, "restore_session")?;
                    }
                    "search_url_template" => {
                        state.options.search_url_template =
                            expect_string(val, "search_url_template")?;
                    }
                    "search_bangs" => {
                        state.options.search_bangs = parse_search_bangs_table(val)?;
                    }
                    "password_provider" => {
                        state.options.password_provider =
                            expect_string(val, "password_provider")?;
                    }
                    "password_db" => {
                        state.options.password_db =
                            expect_optional_string(val, "password_db")?;
                    }
                    "password_command" => {
                        state.options.password_command =
                            expect_optional_string(val, "password_command")?;
                    }
                    other => {
                        return Err(mlua::Error::external(format!("unknown option '{other}'")));
                    }
                }
                Ok(())
            })?,
        )?;

        opt.set_metatable(Some(mt))?;
        Ok(opt)
    }

    fn build_keymap_table(&self) -> LuaResult<Table> {
        let tbl = self.lua.create_table()?;

        let inner = Rc::clone(&self.inner);
        tbl.set(
            "set",
            self.lua.create_function(
                move |lua, (modes_val, lhs, rhs, opts): (Value, String, Value, Option<Table>)| {
                    let modes = parse_modes_value(modes_val)?;
                    let desc = match opts {
                        Some(t) => t.get::<Option<String>>("desc")?,
                        None => None,
                    };

                    let seq = {
                        let inner_ref = inner.borrow();
                        parse_key_seq(&lhs, &inner_ref.active_state().options.leader)
                            .map_err(mlua::Error::external)?
                    };

                    let (action, cb_slot) = match rhs {
                        Value::String(s) => {
                            let s_str = s.to_str()?.to_owned();
                            let action = parse_rhs_string(&s_str).map_err(mlua::Error::external)?;
                            (action, None)
                        }
                        Value::Function(func) => {
                            let mut inner_mut = inner.borrow_mut();
                            let id = inner_mut.active_state_mut().alloc_callback_id();
                            let key = inner_mut.active_callbacks_key();
                            (Action::LuaCallback(id), Some((id, func, key)))
                        }
                        other => {
                            return Err(mlua::Error::external(format!(
                                "keymap rhs must be string or function, got {}",
                                other.type_name()
                            )));
                        }
                    };

                    if let Some((id, func, reg_key)) = cb_slot {
                        let cb_tbl: Table = lua.named_registry_value(reg_key)?;
                        cb_tbl.set(id.0, func)?;
                    }

                    inner
                        .borrow_mut()
                        .active_state_mut()
                        .keymap
                        .set(modes, seq, action, desc);
                    Ok(())
                },
            )?,
        )?;

        let inner = Rc::clone(&self.inner);
        tbl.set(
            "del",
            self.lua
                .create_function(move |_, (modes_val, lhs): (Value, String)| {
                    let modes = parse_modes_value(modes_val)?;
                    let mut inner_mut = inner.borrow_mut();
                    let state = inner_mut.active_state_mut();
                    let seq = parse_key_seq(&lhs, &state.options.leader)
                        .map_err(mlua::Error::external)?;
                    Ok(state.keymap.del(modes, &seq))
                })?,
        )?;

        let inner = Rc::clone(&self.inner);
        tbl.set(
            "clear",
            self.lua.create_function(move |_, modes_val: Option<Value>| {
                let modes = match modes_val {
                    Some(v) if !matches!(v, Value::Nil) => parse_modes_value(v)?,
                    _ => ModeMask::ALL,
                };
                inner.borrow_mut().active_state_mut().keymap.clear(modes);
                Ok(())
            })?,
        )?;

        let inner = Rc::clone(&self.inner);
        tbl.set(
            "list",
            self.lua
                .create_function(move |lua, mode_val: Option<String>| {
                    let inner = inner.borrow();
                    let bindings = match mode_val {
                        Some(m) => {
                            let mode = Mode::parse(&m).ok_or_else(|| {
                                mlua::Error::external(format!("unknown mode '{m}'"))
                            })?;
                            inner.active_state().keymap.list(mode)
                        }
                        None => inner.active_state().keymap.list_all(),
                    };
                    let out = lua.create_table()?;
                    for (i, info) in bindings.into_iter().enumerate() {
                        let row = lua.create_table()?;
                        row.set("mode", info.mode.name())?;
                        row.set("lhs", info.lhs)?;
                        row.set("action", info.action)?;
                        if let Some(desc) = info.desc {
                            row.set("desc", desc)?;
                        }
                        out.set(i + 1, row)?;
                    }
                    Ok(out)
                })?,
        )?;

        Ok(tbl)
    }

    fn build_cmd_table(&self) -> LuaResult<Table> {
        let tbl = self.lua.create_table()?;
        let inner = Rc::clone(&self.inner);
        tbl.set(
            "create",
            self.lua.create_function(
                move |lua, (name, func, _opts): (String, Function, Option<Table>)| {
                    let clean = name.trim().strip_prefix(':').unwrap_or(name.trim()).to_ascii_lowercase();
                    if clean.is_empty() {
                        return Err(mlua::Error::external("command name cannot be empty"));
                    }
                    let (id, reg_key) = {
                        let mut inner_mut = inner.borrow_mut();
                        let id = inner_mut.active_state_mut().alloc_callback_id();
                        let key = inner_mut.active_callbacks_key();
                        (id, key)
                    };
                    let cb_tbl: Table = lua.named_registry_value(reg_key)?;
                    cb_tbl.set(id.0, func)?;
                    inner.borrow_mut().active_state_mut().commands.insert(clean, id);
                    Ok(())
                },
            )?,
        )?;
        Ok(tbl)
    }

    fn build_autocmd_table(&self) -> LuaResult<Table> {
        let tbl = self.lua.create_table()?;
        let inner = Rc::clone(&self.inner);
        tbl.set(
            "on",
            self.lua
                .create_function(move |lua, (event, opts): (String, Table)| {
                    let callback: Function = opts.get("callback")?;
                    let pattern: Option<String> = opts.get("pattern")?;
                    let (id, reg_key) = {
                        let mut inner_mut = inner.borrow_mut();
                        let id = inner_mut.active_state_mut().alloc_callback_id();
                        let key = inner_mut.active_callbacks_key();
                        (id, key)
                    };
                    let cb_tbl: Table = lua.named_registry_value(reg_key)?;
                    cb_tbl.set(id.0, callback)?;
                    inner.borrow_mut().active_state_mut().autocmds.push(AutocmdEntry {
                        event,
                        pattern,
                        callback_id: id,
                    });
                    Ok(())
                })?,
        )?;
        Ok(tbl)
    }

    fn build_tab_table(&self) -> LuaResult<Table> {
        let tbl = self.lua.create_table()?;

        let inner = Rc::clone(&self.inner);
        tbl.set(
            "new",
            self.lua
                .create_function(move |_, (url, opts): (Option<String>, Option<Table>)| {
                    let (container, private) = match opts {
                        Some(t) => {
                            let c: Option<String> = t.get("container")?;
                            let cid = c
                                .map(|raw| ContainerId::new(&raw).map_err(mlua::Error::external))
                                .transpose()?;
                            let priv_flag: bool = t.get::<Option<bool>>("private")?.unwrap_or(false);
                            (cid, priv_flag)
                        }
                        None => (None, false),
                    };
                    let mut inner_mut = inner.borrow_mut();
                    let resolved = url.map(|raw| {
                        let opts = &inner_mut.active_state().options;
                        resolve_input_with_bangs(&raw, &opts.search_url_template, &opts.search_bangs)
                    });
                    inner_mut.effects.push(HostEffect::NewTab {
                        url: resolved,
                        container,
                        private,
                    });
                    Ok(())
                })?,
        )?;

        let inner = Rc::clone(&self.inner);
        tbl.set(
            "close",
            self.lua.create_function(move |_, ()| {
                inner.borrow_mut().effects.push(HostEffect::CloseTab);
                Ok(())
            })?,
        )?;

        let inner = Rc::clone(&self.inner);
        tbl.set(
            "next",
            self.lua.create_function(move |_, ()| {
                inner.borrow_mut().effects.push(HostEffect::NextTab);
                Ok(())
            })?,
        )?;

        let inner = Rc::clone(&self.inner);
        tbl.set(
            "prev",
            self.lua.create_function(move |_, ()| {
                inner.borrow_mut().effects.push(HostEffect::PrevTab);
                Ok(())
            })?,
        )?;

        // Named `focus` because `goto` is a reserved keyword in LuaJIT 2.1.
        let inner = Rc::clone(&self.inner);
        tbl.set(
            "focus",
            self.lua.create_function(move |_, index: u8| {
                match index {
                    1..=8 => inner.borrow_mut().effects.push(HostEffect::GotoTab(index)),
                    9 => inner.borrow_mut().effects.push(HostEffect::GotoLastTab),
                    _ => {
                        return Err(mlua::Error::external(format!(
                            "tab index {index} out of range (expected 1..=9)"
                        )));
                    }
                }
                Ok(())
            })?,
        )?;

        let inner = Rc::clone(&self.inner);
        tbl.set(
            "url",
            self.lua.create_function(move |_, ()| Ok(inner.borrow().tab.url.clone()))?,
        )?;

        let inner = Rc::clone(&self.inner);
        tbl.set(
            "title",
            self.lua.create_function(move |_, ()| Ok(inner.borrow().tab.title.clone()))?,
        )?;

        let inner = Rc::clone(&self.inner);
        tbl.set(
            "set_js",
            self.lua
                .create_function(move |_, (enabled, tab_id): (bool, Option<u64>)| {
                    let mut inner_mut = inner.borrow_mut();
                    let target = tab_id.or(inner_mut.tab.tab_id);
                    inner_mut.effects.push(HostEffect::SetTabJs {
                        tab_id: target,
                        enabled,
                    });
                    Ok(())
                })?,
        )?;

        Ok(tbl)
    }

    fn build_container_table(&self) -> LuaResult<Table> {
        let tbl = self.lua.create_table()?;
        let inner = Rc::clone(&self.inner);
        tbl.set(
            "switch",
            self.lua.create_function(move |_, name: String| {
                let id = ContainerId::new(&name).map_err(mlua::Error::external)?;
                inner
                    .borrow_mut()
                    .effects
                    .push(HostEffect::SwitchContainer(id));
                Ok(())
            })?,
        )?;
        Ok(tbl)
    }

    fn build_mode_table(&self) -> LuaResult<Table> {
        let tbl = self.lua.create_table()?;

        let inner = Rc::clone(&self.inner);
        tbl.set(
            "get",
            self.lua.create_function(move |_, ()| Ok(inner.borrow().tab.mode.name()))?,
        )?;

        let inner = Rc::clone(&self.inner);
        tbl.set(
            "set",
            self.lua.create_function(move |_, spec: String| {
                let mode = Mode::parse(&spec)
                    .ok_or_else(|| mlua::Error::external(format!("unknown mode '{spec}'")))?;
                let mut inner_mut = inner.borrow_mut();
                inner_mut.tab.mode = mode;
                inner_mut.live.keymap.reset_pending();
                inner_mut.effects.push(HostEffect::SetMode(mode));
                Ok(())
            })?,
        )?;

        Ok(tbl)
    }

    fn build_clipboard_table(&self) -> LuaResult<Table> {
        let tbl = self.lua.create_table()?;
        let inner = Rc::clone(&self.inner);
        tbl.set(
            "set",
            self.lua.create_function(move |_, text: String| {
                inner
                    .borrow_mut()
                    .effects
                    .push(HostEffect::ClipboardSet(text));
                Ok(())
            })?,
        )?;
        Ok(tbl)
    }

    fn build_picker_table(&self) -> LuaResult<Table> {
        let tbl = self.lua.create_table()?;
        let inner = Rc::clone(&self.inner);
        tbl.set(
            "open",
            self.lua
                .create_function(move |_, source: Option<String>| {
                    let parsed = match source.as_deref().map(str::trim) {
                        None | Some("") | Some("all") => PickerSource::All,
                        Some("bookmarks") => PickerSource::Bookmarks,
                        Some("history") => PickerSource::History,
                        Some(other) => {
                            return Err(mlua::Error::external(format!(
                                "unknown picker source '{other}' (expected all, bookmarks, or history)"
                            )));
                        }
                    };
                    inner
                        .borrow_mut()
                        .effects
                        .push(HostEffect::OpenPicker(parsed));
                    Ok(())
                })?,
        )?;
        Ok(tbl)
    }
}

fn parse_rhs_string(rhs: &str) -> Result<Action, String> {
    let trimmed = rhs.trim();
    if trimmed.starts_with(':') {
        Ok(Action::CommandString(trimmed.to_string()))
    } else {
        parse_action_name(trimmed).ok_or_else(|| format!("unknown action '{trimmed}'"))
    }
}

fn parse_modes_value(value: Value) -> LuaResult<ModeMask> {
    match value {
        Value::String(s) => {
            let text = s.to_str()?;
            ModeMask::parse(&text)
                .ok_or_else(|| mlua::Error::external(format!("invalid mode spec '{text}'")))
        }
        Value::Table(t) => {
            let mut items = Vec::new();
            for pair in t.sequence_values::<String>() {
                items.push(pair?);
            }
            ModeMask::parse_list(&items)
                .ok_or_else(|| mlua::Error::external("invalid or empty mode list"))
        }
        other => Err(mlua::Error::external(format!(
            "modes must be string or table, got {}",
            other.type_name()
        ))),
    }
}

fn expect_string(value: Value, name: &str) -> LuaResult<String> {
    match value {
        Value::String(s) => Ok(s.to_str()?.to_owned()),
        other => Err(mlua::Error::external(format!(
            "option '{name}' expects string, got {}",
            other.type_name()
        ))),
    }
}

fn expect_optional_string(value: Value, name: &str) -> LuaResult<Option<String>> {
    match value {
        Value::Nil => Ok(None),
        Value::String(s) => {
            let owned = s.to_str()?.to_owned();
            if owned.is_empty() {
                Ok(None)
            } else {
                Ok(Some(owned))
            }
        }
        other => Err(mlua::Error::external(format!(
            "option '{name}' expects string or nil, got {}",
            other.type_name()
        ))),
    }
}

fn parse_search_bangs_table(value: Value) -> LuaResult<BTreeMap<String, String>> {
    let tbl = match value {
        Value::Table(t) => t,
        other => {
            return Err(mlua::Error::external(format!(
                "option 'search_bangs' expects table, got {}",
                other.type_name()
            )));
        }
    };
    let mut bangs = BTreeMap::new();
    for pair in tbl.pairs::<Value, Value>() {
        if bangs.len() >= crate::url::MAX_SEARCH_BANGS {
            return Err(mlua::Error::external(format!(
                "search_bangs exceeds limit of {} entries",
                crate::url::MAX_SEARCH_BANGS
            )));
        }
        let (k, v) = pair?;
        let raw_key = match k {
            Value::String(s) => s.to_str()?.to_owned(),
            other => {
                return Err(mlua::Error::external(format!(
                    "search_bangs key expects string, got {}",
                    other.type_name()
                )));
            }
        };
        if !is_valid_bang_key(&raw_key) {
            return Err(mlua::Error::external(format!(
                "invalid search bang key '{raw_key}'"
            )));
        }
        let key = raw_key.to_ascii_lowercase();
        if bangs.contains_key(&key) {
            return Err(mlua::Error::external(format!(
                "duplicate search bang key '{key}'"
            )));
        }
        let raw_tpl = match v {
            Value::String(s) => s.to_str()?.to_owned(),
            other => {
                return Err(mlua::Error::external(format!(
                    "search_bangs['{raw_key}'] expects string, got {}",
                    other.type_name()
                )));
            }
        };
        if !is_safe_search_template(&raw_tpl) {
            return Err(mlua::Error::external(format!(
                "unsafe search bang template for '{key}': '{raw_tpl}'"
            )));
        }
        bangs.insert(key, raw_tpl.trim().to_string());
    }
    Ok(bangs)
}

fn parse_highlight_table(opts: &Table) -> LuaResult<Highlight> {
    let opt_str = |key: &str| -> LuaResult<Option<String>> {
        match opts.get::<Value>(key)? {
            Value::Nil => Ok(None),
            Value::String(s) => Ok(Some(s.to_str()?.to_string())),
            _ => Err(mlua::Error::external(format!(
                "highlight field '{key}' must be a string"
            ))),
        }
    };
    let opt_u16 = |key: &str| -> LuaResult<Option<u16>> {
        match opts.get::<Value>(key)? {
            Value::Nil => Ok(None),
            Value::Integer(n) if (0..=u16::MAX as i64).contains(&n) => Ok(Some(n as u16)),
            Value::Number(n)
                if n.is_finite() && n >= 0.0 && n <= u16::MAX as f64 && n.fract() == 0.0 =>
            {
                Ok(Some(n as u16))
            }
            _ => Err(mlua::Error::external(format!(
                "highlight field '{key}' must be a non-negative integer"
            ))),
        }
    };
    let bold = match opts.get::<Value>("bold")? {
        Value::Nil => None,
        Value::Boolean(b) => Some(b),
        _ => {
            return Err(mlua::Error::external(
                "highlight field 'bold' must be a boolean",
            ));
        }
    };
    Ok(Highlight {
        fg: opt_str("fg")?,
        bg: opt_str("bg")?,
        border: opt_str("border")?,
        bold,
        radius: opt_u16("radius")?,
        font_size: opt_u16("font_size")?,
        font_family: opt_str("font_family")?,
        link: opt_str("link")?,
    })
}

fn expect_bool(value: Value, name: &str) -> LuaResult<bool> {
    match value {
        Value::Boolean(b) => Ok(b),
        other => Err(mlua::Error::external(format!(
            "option '{name}' expects boolean, got {}",
            other.type_name()
        ))),
    }
}

/// Simple glob matcher supporting `*` and `?`.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(si) = star_idx {
            pi = si + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::SidebarKind;
    use std::env;

    fn temp_paths(tag: &str) -> XdgPaths {
        let base = env::temp_dir().join(format!("browser-core-lua-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        XdgPaths::from_base_dirs(
            base.join("config"),
            base.join("data"),
            base.join("cache"),
        )
    }

    #[test]
    fn mark_commands_complete_and_validate_before_deletion() {
        let paths = temp_paths("mark-commands");
        let rt = BrowserRuntime::new(paths.clone()).unwrap();
        assert_eq!(rt.complete_command(":imp", &[], &[])[0].line, ":import");
        assert_eq!(
            rt.run_command(":import firefox"),
            (Ok(()), vec![HostEffect::ImportFirefox(None)])
        );
        assert_eq!(
            rt.run_command(":import firefox /tmp/my  profile/places.sqlite"),
            (
                Ok(()),
                vec![HostEffect::ImportFirefox(Some(
                    "/tmp/my  profile/places.sqlite".into()
                ))]
            )
        );
        assert!(rt.run_command(":import").0.is_err());
        assert!(rt.run_command(":import chrome").0.is_err());
        assert_eq!(
            rt.run_command(":session save work"),
            (Ok(()), vec![HostEffect::Session(crate::SessionAction::Save("work".into()))])
        );
        assert_eq!(
            rt.run_command(":session load work"),
            (Ok(()), vec![HostEffect::Session(crate::SessionAction::Load("work".into()))])
        );
        assert_eq!(
            rt.run_command(":session list"),
            (Ok(()), vec![HostEffect::Session(crate::SessionAction::List)])
        );
        assert_eq!(
            rt.run_command(":session delete work"),
            (Ok(()), vec![HostEffect::Session(crate::SessionAction::Delete("work".into()))])
        );
        assert!(rt.run_command(":session save clear").0.is_err());
        assert!(rt.run_command(":session save ../bad").0.is_err());
        assert!(rt.run_command(":session load").0.is_err());
        assert!(rt.complete_command(":session ", &[], &[]).iter().any(|c| c.label == "save"));
        assert_eq!(rt.complete_command(":mar", &[], &[])[0].line, ":marks");
        assert_eq!(rt.complete_command(":jum", &[], &[])[0].line, ":jumps");
        assert_eq!(rt.run_command(":jumps"), (Ok(()), vec![HostEffect::ListJumps]));
        assert!(rt.run_command(":jumps extra").0.is_err());
        assert_eq!(rt.run_command(":marks"), (Ok(()), vec![HostEffect::ListMarks]));
        assert_eq!(rt.run_command(":delmarks aB C"), (Ok(()), vec![HostEffect::DeleteMarks("aBC".into())]));
        for invalid in [":marks extra", ":delmarks", ":delmarks a1", ":delmarks A λ"] {
            let (result, effects) = rt.run_command(invalid);
            assert!(result.is_err() && effects.is_empty());
        }
        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn hibernation_is_opt_in_and_available_as_command_and_mapping() {
        let paths = temp_paths("hibernate");
        let rt = BrowserRuntime::new(paths.clone()).unwrap();
        assert_eq!(rt.options().hibernate_after_secs, 0);
        assert_eq!(rt.complete_command("hib", &[], &[])[0].line, "hibernate");
        assert_eq!(rt.run_command(":hibernate"), (Ok(()), vec![HostEffect::Hibernate]));
        assert!(rt.run_command(":hibernate current").1.is_empty());
        rt.load_lua(r#"
            b.opt.hibernate_after_secs = 60
            assert(b.opt.hibernate_after_secs == 60)
            b.keymap.set("n", "Z", "hibernate")
        "#, "hibernate").unwrap();
        assert_eq!(rt.options().hibernate_after_secs, 60);
        let key = parse_key_seq("Z", " ").unwrap().0.pop().unwrap();
        assert_eq!(rt.handle_key(Mode::Normal, key), (KeyHandleResult::Matched, vec![HostEffect::Hibernate]));
        for bad in ["-1", "0.5", "true", "4294967296"] {
            assert!(rt.load_lua(&format!("b.opt.hibernate_after_secs = {bad}"), "bad").is_err());
            assert_eq!(rt.options().hibernate_after_secs, 60);
        }
        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn command_completion_tracks_only_live_lua_commands_without_calling_them() {
        let paths = temp_paths("command-completion");
        let rt = BrowserRuntime::new(paths.clone()).unwrap();
        rt.load_lua(r#"b.cmd.create("work", function() b.notify("ran") end)"#, "good").unwrap();
        let rows = rt.complete_command(":wor", &[], &[]);
        assert_eq!(rows[0].line, ":work");
        assert!(rt.drain_effects().is_empty());
        assert!(rt.load_lua(r#"b.cmd.create("wrong", function() end) error("no")"#, "bad").is_err());
        assert_eq!(rt.complete_command(":wor", &[], &[]), rows);
        assert!(rt.complete_command(":wro", &[], &[]).is_empty());
        rt.load_lua("", "reset").unwrap();
        assert!(rt.complete_command(":wor", &[], &[]).is_empty());
        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn overrides_firefox_defaults_and_registers_commands_and_autocmds() {
        let paths = temp_paths("overrides");
        let rt = BrowserRuntime::new(paths.clone()).unwrap();
        rt.load_lua(
            r#"
            b.opt.leader = " "
            b.keymap.del("ni", "<C-q>")
            b.keymap.set("ni", "<C-k>", "focus_address_bar", { desc = "Address bar" })
            b.keymap.set("n", "<Leader>w", function()
                b.container.switch("work")
            end)
            b.keymap.set("n", "<Leader>2", function()
                b.tab.focus(2)
            end)
            b.cmd.create("work", function(ctx)
                b.notify("work:" .. ctx.raw)
            end)
            b.autocmd.on("page_load", {
                pattern = "*example.com*",
                callback = function(ctx)
                    b.tab.set_js(false, ctx.tab_id)
                end
            })
            "#,
            "init.lua",
        )
        .unwrap();

        let cq = parse_key_seq("<C-q>", " ").unwrap().0.pop().unwrap();
        assert_eq!(rt.handle_key(Mode::Normal, cq).0, KeyHandleResult::Unmatched);

        let ck = parse_key_seq("<C-k>", " ").unwrap().0.pop().unwrap();
        assert_eq!(
            rt.handle_key(Mode::Normal, ck),
            (KeyHandleResult::Matched, vec![HostEffect::FocusAddressBar])
        );

        let leader = parse_key_seq("<Space>", " ").unwrap().0.pop().unwrap();
        let w = parse_key_seq("w", " ").unwrap().0.pop().unwrap();
        assert_eq!(rt.handle_key(Mode::Normal, leader.clone()).0, KeyHandleResult::Pending);
        assert_eq!(
            rt.handle_key(Mode::Normal, w),
            (
                KeyHandleResult::Matched,
                vec![HostEffect::SwitchContainer(ContainerId::new("work").unwrap())]
            )
        );

        let two = parse_key_seq("2", " ").unwrap().0.pop().unwrap();
        assert_eq!(rt.handle_key(Mode::Normal, leader).0, KeyHandleResult::Pending);
        assert_eq!(
            rt.handle_key(Mode::Normal, two),
            (KeyHandleResult::Matched, vec![HostEffect::GotoTab(2)])
        );

        assert_eq!(
            rt.run_command(":work docs"),
            (Ok(()), vec![HostEffect::Notify("work:docs".to_string())])
        );

        assert_eq!(
            rt.fire_autocmd("page_load", "https://sub.example.com/a", Some(7)),
            vec![HostEffect::SetTabJs {
                tab_id: Some(7),
                enabled: false,
            }]
        );
        assert!(
            rt.fire_autocmd("page_load", "https://other.org/", Some(7))
                .is_empty()
        );

        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn failed_reload_preserves_prior_keymap_options_commands_and_callbacks() {
        let paths = temp_paths("atomic");
        let rt = BrowserRuntime::new(paths.clone()).unwrap();

        rt.load_lua(
            r#"
            b.opt.home_url = "https://good.example"
            b.keymap.set("n", "<C-y>", function()
                b.notify("still-live")
            end)
            b.cmd.create("ping", function()
                b.notify("pong")
            end)
            b.autocmd.on("page_load", {
                pattern = "*",
                callback = function()
                    b.notify("auto-ok")
                end
            })
            "#,
            "good.lua",
        )
        .unwrap();

        let err = rt.load_lua(
            r#"
            b.opt.home_url = "https://broken.example"
            b.keymap.clear("n")
            b.keymap.set("n", "<C-y>", function()
                b.notify("must-not-activate")
            end)
            b.cmd.create("ping", function()
                b.notify("bad-pong")
            end)
            error("boom")
            "#,
            "bad.lua",
        );
        assert!(err.is_err());
        assert_eq!(rt.options().home_url, "https://good.example");

        let cy = parse_key_seq("<C-y>", " ").unwrap().0.pop().unwrap();
        assert_eq!(
            rt.handle_key(Mode::Normal, cy),
            (KeyHandleResult::Matched, vec![HostEffect::Notify("still-live".into())])
        );
        assert_eq!(
            rt.run_command(":ping"),
            (Ok(()), vec![HostEffect::Notify("pong".into())])
        );
        assert_eq!(
            rt.fire_autocmd("page_load", "https://example.com", Some(1)),
            vec![HostEffect::Notify("auto-ok".into())]
        );

        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn loads_plugin_lua_directory_and_honors_firefox_defaults_toggle() {
        let paths = temp_paths("plugin");
        let plugin_lua = paths.plugins_dir.join("sample/lua");
        fs::create_dir_all(&plugin_lua).unwrap();
        fs::write(
            plugin_lua.join("sample.lua"),
            r#"
            return {
                setup = function()
                    b.keymap.set("n", "X", function()
                        b.notify("from-plugin")
                    end)
                end
            }
            "#,
        )
        .unwrap();

        let rt = BrowserRuntime::new(paths.clone()).unwrap();
        rt.load_lua(
            r#"
            require("sample").setup()
            b.opt.firefox_defaults = false
            "#,
            "init.lua",
        )
        .unwrap();

        let ct = parse_key_seq("<C-t>", " ").unwrap().0.pop().unwrap();
        assert_eq!(rt.handle_key(Mode::Normal, ct).0, KeyHandleResult::Unmatched);

        let big_x = parse_key_seq("X", " ").unwrap().0.pop().unwrap();
        assert_eq!(
            rt.handle_key(Mode::Normal, big_x),
            (KeyHandleResult::Matched, vec![HostEffect::Notify("from-plugin".into())])
        );

        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn exposes_shield_session_options_commands_and_picker_api() {
        let paths = temp_paths("new-api");
        let rt = BrowserRuntime::new(paths.clone()).unwrap();
        assert!(rt.options().block_enabled);
        assert!(rt.options().strip_tracking);
        assert!(rt.options().https_only);
        assert!(!rt.options().webrtc_enabled);
        assert!(!rt.options().media_stream_enabled);
        assert!(rt.options().webgl_enabled);
        assert!(rt.options().encrypted_media_enabled);
        assert!(rt.options().strip_cross_origin_referer);
        assert!(!rt.options().clear_data_on_exit);
        assert!(rt.options().restore_session);

        rt.load_lua(
            r#"
            b.opt.block_enabled = false
            b.opt.strip_tracking = false
            b.opt.https_only = false
            b.opt.webrtc_enabled = true
            b.opt.media_stream_enabled = true
            b.opt.webgl_enabled = false
            b.opt.encrypted_media_enabled = false
            b.opt.strip_cross_origin_referer = false
            b.opt.clear_data_on_exit = true
            b.opt.restore_session = false
            assert(b.opt.block_enabled == false)
            assert(b.opt.strip_tracking == false)
            assert(b.opt.https_only == false)
            assert(b.opt.webrtc_enabled == true)
            assert(b.opt.media_stream_enabled == true)
            assert(b.opt.webgl_enabled == false)
            assert(b.opt.encrypted_media_enabled == false)
            assert(b.opt.strip_cross_origin_referer == false)
            assert(b.opt.clear_data_on_exit == true)
            assert(b.opt.restore_session == false)
            b.keymap.set("n", "<Leader>p", function() b.picker.open("all") end)
            b.keymap.set("n", "<Leader>b", function() b.picker.open("bookmarks") end)
            b.keymap.set("n", "<Leader>h", function() b.picker.open("history") end)
            b.keymap.set("n", "<Leader>r", "reader")
            b.keymap.set("n", "<Leader>R", "toggle_reader")
            "#,
            "init.lua",
        )
        .unwrap();

        assert!(!rt.options().block_enabled);
        assert!(!rt.options().strip_tracking);
        assert!(!rt.options().https_only);
        assert!(rt.options().webrtc_enabled);
        assert!(rt.options().media_stream_enabled);
        assert!(!rt.options().webgl_enabled);
        assert!(!rt.options().encrypted_media_enabled);
        assert!(!rt.options().strip_cross_origin_referer);
        assert!(rt.options().clear_data_on_exit);
        assert!(!rt.options().restore_session);

        assert_eq!(
            rt.run_command(":shield off"),
            (Ok(()), vec![HostEffect::ToggleShield(crate::action::ShieldArg::Off)])
        );
        assert_eq!(
            rt.run_command(":history"),
            (Ok(()), vec![HostEffect::ToggleSidebar(SidebarKind::History)])
        );
        assert_eq!(
            rt.run_command(":bookmarks"),
            (Ok(()), vec![HostEffect::ToggleSidebar(SidebarKind::Bookmarks)])
        );
        assert_eq!(
            rt.run_command(":pick"),
            (Ok(()), vec![HostEffect::OpenPicker(PickerSource::All)])
        );
        assert_eq!(
            rt.run_command(":session clear"),
            (Ok(()), vec![HostEffect::ClearData(crate::action::ClearTarget::Session)])
        );
        assert_eq!(
            rt.run_command(":session-clear"),
            (Ok(()), vec![HostEffect::ClearData(crate::action::ClearTarget::Session)])
        );
        assert_eq!(
            rt.run_command(":history clear"),
            (Ok(()), vec![HostEffect::ClearData(crate::action::ClearTarget::History)])
        );
        assert_eq!(
            rt.run_command(":cookies clear"),
            (Ok(()), vec![HostEffect::ClearData(crate::action::ClearTarget::Cookies)])
        );
        assert_eq!(
            rt.run_command(":cache clear"),
            (Ok(()), vec![HostEffect::ClearData(crate::action::ClearTarget::Cache)])
        );
        assert_eq!(
            rt.run_command(":clear all"),
            (Ok(()), vec![HostEffect::ClearData(crate::action::ClearTarget::All)])
        );
        assert!(rt.run_command(":clear").0.is_err());
        assert!(rt.run_command(":cookies").0.is_err());
        assert!(rt.run_command(":cache").0.is_err());
        assert!(rt.run_command(":history bogus").0.is_err());
        for (idx, (action_name, target)) in [
            ("clear_history", crate::action::ClearTarget::History),
            ("clear_cookies", crate::action::ClearTarget::Cookies),
            ("clear_cache", crate::action::ClearTarget::Cache),
            ("clear_session", crate::action::ClearTarget::Session),
            ("clear_all", crate::action::ClearTarget::All),
        ]
        .into_iter()
        .enumerate()
        {
            let key = format!("<C-F{}>", idx + 1);
            let cmd = format!(":map n {key} {action_name}");
            assert_eq!(rt.run_command(&cmd).0, Ok(()));
            let seq = parse_key_seq(&key, "\\").unwrap();
            assert_eq!(
                rt.handle_key(Mode::Normal, seq.0[0].clone()),
                (KeyHandleResult::Matched, vec![HostEffect::ClearData(target)])
            );
        }
        assert_eq!(
            rt.run_command(":downloads"),
            (Ok(()), vec![HostEffect::ToggleSidebar(SidebarKind::Downloads)])
        );
        assert_eq!(
            rt.run_command(":perm allow notifications"),
            (
                Ok(()),
                vec![HostEffect::PermissionCommand(
                    crate::action::PermAction::Allow(Some(
                        crate::permissions::PermissionKind::Notifications
                    ))
                )]
            )
        );
        assert_eq!(
            rt.run_command(":perm list"),
            (
                Ok(()),
                vec![HostEffect::PermissionCommand(crate::action::PermAction::List)]
            )
        );
        assert_eq!(
            rt.run_command(":reader"),
            (Ok(()), vec![HostEffect::ToggleReader])
        );
        assert!(rt.run_command(":reader extra").0.is_err());
        assert_eq!(
            rt.run_command(":devtools"),
            (Ok(()), vec![HostEffect::ToggleDevTools])
        );
        assert!(rt.run_command(":devtools extra").0.is_err());
        assert!(rt.run_command(":perm bogus").0.is_err());

        let leader = parse_key_seq("<Space>", " ").unwrap().0.pop().unwrap();
        let p = parse_key_seq("p", " ").unwrap().0.pop().unwrap();
        let b = parse_key_seq("b", " ").unwrap().0.pop().unwrap();
        let h = parse_key_seq("h", " ").unwrap().0.pop().unwrap();
        let r = parse_key_seq("r", " ").unwrap().0.pop().unwrap();
        let big_r = parse_key_seq("R", " ").unwrap().0.pop().unwrap();

        assert_eq!(rt.handle_key(Mode::Normal, leader.clone()).0, KeyHandleResult::Pending);
        assert_eq!(
            rt.handle_key(Mode::Normal, p),
            (KeyHandleResult::Matched, vec![HostEffect::OpenPicker(PickerSource::All)])
        );
        assert_eq!(rt.handle_key(Mode::Normal, leader.clone()).0, KeyHandleResult::Pending);
        assert_eq!(
            rt.handle_key(Mode::Normal, b),
            (KeyHandleResult::Matched, vec![HostEffect::OpenPicker(PickerSource::Bookmarks)])
        );
        assert_eq!(rt.handle_key(Mode::Normal, leader.clone()).0, KeyHandleResult::Pending);
        assert_eq!(
            rt.handle_key(Mode::Normal, h),
            (KeyHandleResult::Matched, vec![HostEffect::OpenPicker(PickerSource::History)])
        );
        assert_eq!(rt.handle_key(Mode::Normal, leader.clone()).0, KeyHandleResult::Pending);
        assert_eq!(
            rt.handle_key(Mode::Normal, r),
            (KeyHandleResult::Matched, vec![HostEffect::ToggleReader])
        );
        assert_eq!(rt.handle_key(Mode::Normal, leader).0, KeyHandleResult::Pending);
        assert_eq!(
            rt.handle_key(Mode::Normal, big_r),
            (KeyHandleResult::Matched, vec![HostEffect::ToggleReader])
        );

        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn toggles_spellcheck_and_reads_privacy_options() {
        let paths = temp_paths("spell");
        let rt = BrowserRuntime::new(paths.clone()).unwrap();
        rt.load_lua(r#"
            assert(not b.opt.spellcheck and not b.opt.auto_update_filters)
            b.opt.spellcheck = true
            b.opt.auto_update_filters = true
            b.opt.cookie_block_hosts = {"Ads.Example"}
            assert(b.opt.cookie_block_hosts[1] == "ads.example")
            assert(not pcall(function() b.opt.cookie_block_hosts = {"*.example"} end))
        "#, "options.lua").unwrap();
        assert!(rt.options().spellcheck && rt.options().auto_update_filters);
        assert_eq!(rt.run_command(":spell").1, vec![HostEffect::ToggleSpellcheck]);
        assert!(rt.run_command(":spell bad").0.is_err());
        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn exposes_password_options_commands_and_actions() {
        let paths = temp_paths("passwords");
        let rt = BrowserRuntime::new(paths.clone()).unwrap();
        assert_eq!(rt.options().password_provider, "auto");
        assert_eq!(rt.options().password_db, None);
        assert_eq!(rt.options().password_command, None);

        rt.load_lua(
            r#"
            assert(b.opt.password_provider == "auto")
            assert(b.opt.password_db == nil)
            assert(b.opt.password_command == nil)
            b.opt.password_provider = "keepassxc"
            b.opt.password_db = "/tmp/vault.kdbx"
            b.opt.password_command = "my-pw-cmd"
            assert(b.opt.password_provider == "keepassxc")
            assert(b.opt.password_db == "/tmp/vault.kdbx")
            assert(b.opt.password_command == "my-pw-cmd")
            b.opt.password_command = nil
            assert(b.opt.password_command == nil)
            b.keymap.set("n", "<Leader>pf", "pw_fill")
            b.keymap.set("n", "<Leader>pu", "pw_user")
            b.keymap.set("n", "<Leader>pc", "pw_copy")
            b.keymap.set("n", "<Leader>pg", "pw_generate")
            "#,
            "init.lua",
        )
        .unwrap();

        assert_eq!(rt.options().password_provider, "keepassxc");
        assert_eq!(rt.options().password_db.as_deref(), Some("/tmp/vault.kdbx"));
        assert_eq!(rt.options().password_command, None);

        assert_eq!(rt.options().cookie_policy, crate::CookiePolicy::Itp);
        rt.load_lua(
            r#"
            assert(b.opt.cookie_policy == "itp")
            b.opt.cookie_policy = "block_third_party"
            assert(b.opt.cookie_policy == "block_third_party")
            b.opt.cookie_policy = "block-all"
            assert(b.opt.cookie_policy == "block_all")
            "#,
            "cookie.lua",
        )
        .unwrap();
        assert_eq!(rt.options().cookie_policy, crate::CookiePolicy::BlockAll);
        assert!(
            rt.load_lua(r#"b.opt.cookie_policy = "allow_all""#, "bad_cookie.lua")
                .is_err()
        );

        assert_eq!(
            rt.run_command(":pw"),
            (
                Ok(()),
                vec![HostEffect::Password(crate::passwords::PasswordMode::Fill)]
            )
        );
        assert_eq!(
            rt.run_command(":pw user"),
            (
                Ok(()),
                vec![HostEffect::Password(crate::passwords::PasswordMode::User)]
            )
        );
        assert_eq!(
            rt.run_command(":pw copy"),
            (
                Ok(()),
                vec![HostEffect::Password(crate::passwords::PasswordMode::Copy)]
            )
        );
        assert_eq!(
            rt.run_command(":pw gen 24"),
            (
                Ok(()),
                vec![HostEffect::Password(
                    crate::passwords::PasswordMode::Generate(Some(24))
                )]
            )
        );

        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn exposes_neovim_style_highlight_api() {
        let paths = temp_paths("highlights");
        let rt = BrowserRuntime::new(paths.clone()).unwrap();
        rt.load_lua(
            r##"
            b.set_hl("HintClick", { bg = "#67d9f0", fg = "#000000", radius = 2, bold = true })
            local resolved = b.get_hl("HintNewTab")
            assert(resolved.bg == "#67d9f0")
            assert(resolved.fg == "#000000")
            assert(resolved.radius == 2)
            assert(resolved.bold == true)
            b.set_hl("LinkFindMatch", { bg = "#000000", fg = "#f2f2f2", border = "#67d9f0" })
            "##,
            "init.lua",
        )
        .unwrap();
        assert_eq!(
            rt.highlights().resolve("HintClick").bg.as_deref(),
            Some("#67d9f0")
        );
        assert_eq!(
            rt.highlights().resolve("LinkFindMatch").border.as_deref(),
            Some("#67d9f0")
        );
        assert!(
            rt.load_lua(r#"b.set_hl("HintClick", { bg = "not-hex" })"#, "bad.lua")
                .is_err()
        );
        assert_eq!(
            rt.highlights().resolve("HintClick").bg.as_deref(),
            Some("#67d9f0")
        );
        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn reloads_user_lua_modules_and_restores_loaded_cache_on_error() {
        let paths = temp_paths("module-reload");
        let lua_dir = paths.config_dir.join("lua");
        fs::create_dir_all(&lua_dir).unwrap();
        let styles_path = lua_dir.join("styles.lua");
        let old_path = lua_dir.join("old.lua");
        fs::write(
            &styles_path,
            r##"
            b.set_hl("HintClick", { bg = "#67d9f0", fg = "#000000" })
            b.keymap.set("n", "Z", function() b.notify("v1") end)
            return { version = 1 }
            "##,
        )
        .unwrap();
        fs::write(&old_path, "return { alive = true }\n").unwrap();
        fs::write(
            &paths.init_lua,
            r#"
            local styles = require("styles")
            local old = require("old")
            assert(styles.version >= 1)
            assert(old.alive == true)
            assert(type(string.upper) == "function")
            "#,
        )
        .unwrap();

        let rt = BrowserRuntime::new(paths.clone()).unwrap();
        rt.reload().unwrap();
        assert_eq!(
            rt.highlights().resolve("HintClick").bg.as_deref(),
            Some("#67d9f0")
        );
        let z = parse_key_seq("Z", " ").unwrap().0.pop().unwrap();
        assert_eq!(
            rt.handle_key(Mode::Normal, z.clone()),
            (KeyHandleResult::Matched, vec![HostEffect::Notify("v1".into())])
        );

        // Reloading unchanged files re-runs top-level side effects in styles.lua.
        rt.reload().unwrap();
        assert_eq!(
            rt.highlights().resolve("HintClick").bg.as_deref(),
            Some("#67d9f0")
        );
        assert_eq!(
            rt.handle_key(Mode::Normal, z.clone()),
            (KeyHandleResult::Matched, vec![HostEffect::Notify("v1".into())])
        );

        // Editing styles.lua takes effect immediately on reload.
        fs::write(
            &styles_path,
            r##"
            b.set_hl("HintClick", { bg = "#a6e32d", fg = "#000000" })
            b.keymap.set("n", "Z", function() b.notify("v2") end)
            return { version = 2 }
            "##,
        )
        .unwrap();
        rt.reload().unwrap();
        assert_eq!(
            rt.highlights().resolve("HintClick").bg.as_deref(),
            Some("#a6e32d")
        );
        assert_eq!(
            rt.handle_key(Mode::Normal, z.clone()),
            (KeyHandleResult::Matched, vec![HostEffect::Notify("v2".into())])
        );

        // A failing reload restores both live state and package.loaded.
        fs::write(
            &styles_path,
            r##"
            b.set_hl("HintClick", { bg = "not-a-color" })
            return { version = 3 }
            "##,
        )
        .unwrap();
        assert!(rt.reload().is_err());
        assert_eq!(
            rt.highlights().resolve("HintClick").bg.as_deref(),
            Some("#a6e32d")
        );
        assert_eq!(
            rt.handle_key(Mode::Normal, z.clone()),
            (KeyHandleResult::Matched, vec![HostEffect::Notify("v2".into())])
        );
        let styles_ver: i64 = rt
            .lua
            .load(r#"return package.loaded["styles"].version"#)
            .eval()
            .unwrap();
        assert_eq!(styles_ver, 2);

        // Recovering styles.lua and removing require("old") drops stale cache entry.
        fs::write(
            &styles_path,
            r##"
            b.set_hl("HintClick", { bg = "#c48dff", fg = "#000000" })
            return { version = 4 }
            "##,
        )
        .unwrap();
        fs::write(&paths.init_lua, r#"require("styles")"#).unwrap();
        rt.reload().unwrap();
        assert_eq!(
            rt.highlights().resolve("HintClick").bg.as_deref(),
            Some("#c48dff")
        );
        let old_loaded: Value = rt
            .lua
            .load(r#"return package.loaded["old"]"#)
            .eval()
            .unwrap();
        assert!(matches!(old_loaded, Value::Nil));
        let builtin_ok: bool = rt
            .lua
            .load(r#"return package.loaded["string"] ~= nil"#)
            .eval()
            .unwrap();
        assert!(builtin_ok);

        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn preserves_user_bindings_on_default_toggle_resets_pending_and_validates_tab_focus() {
        let paths = temp_paths("core-safety");
        let rt = BrowserRuntime::new(paths.clone()).unwrap();
        rt.load_lua(
            r#"
            b.keymap.set("n", "<C-t>", function() b.notify("user-ct") end)
            b.keymap.set("n", "<C-q>", function() b.notify("user-cq") end)
            b.opt.firefox_defaults = false
            b.opt.firefox_defaults = true
            b.opt.quit_shortcut = false
            b.opt.quit_shortcut = true
            b.keymap.set("n", "gz", "reload")
            "#,
            "init.lua",
        )
        .unwrap();

        let ct = parse_key_seq("<C-t>", " ").unwrap().0.pop().unwrap();
        assert_eq!(
            rt.handle_key(Mode::Normal, ct),
            (KeyHandleResult::Matched, vec![HostEffect::Notify("user-ct".into())])
        );
        let cq = parse_key_seq("<C-q>", " ").unwrap().0.pop().unwrap();
        assert_eq!(
            rt.handle_key(Mode::Normal, cq),
            (KeyHandleResult::Matched, vec![HostEffect::Notify("user-cq".into())])
        );

        // b.mode.set clears pending multi-key chords.
        rt.load_lua(
            r#"
            b.keymap.set("n", "gz", "reload")
            b.cmd.create("ins", function() b.mode.set("insert") end)
            b.keymap.set("i", "z", "stop")
            "#,
            "init.lua",
        )
        .unwrap();
        let g = parse_key_seq("g", " ").unwrap().0.pop().unwrap();
        assert_eq!(rt.handle_key(Mode::Normal, g).0, KeyHandleResult::Pending);
        assert!(rt.run_command(":ins").0.is_ok());
        assert_eq!(rt.mode(), Mode::Insert);
        let z = parse_key_seq("z", " ").unwrap().0.pop().unwrap();
        assert_eq!(
            rt.handle_key(Mode::Normal, z),
            (KeyHandleResult::Unmatched, vec![])
        );

        // b.tab.focus(0) fails loudly instead of silently focusing tab 1.
        assert!(rt.load_lua("b.tab.focus(0)", "bad-tab.lua").is_err());

        // Invalid lhs rejects before inserting a callback slot.
        let next_before = rt.inner.borrow().live.next_callback_id;
        assert!(
            rt.load_lua(r#"b.keymap.set("n", "<InvalidKey", function() end)"#, "bad-lhs.lua")
                .is_err()
        );
        assert_eq!(rt.inner.borrow().live.next_callback_id, next_before);

        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }

    #[test]
    fn hardens_lua_package_paths_chunk_mode_and_init_file_checks() {
        let base = std::env::temp_dir().join(format!(
            "browser-core-lua-sec-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let paths = XdgPaths::from_base_dirs(
            base.join("config"),
            base.join("data"),
            base.join("cache"),
        );
        fs::create_dir_all(&paths.config_dir).unwrap();
        let bad_dir = paths.config_dir.join("a;b?c");
        fs::create_dir_all(&bad_dir).unwrap();
        assert!(!is_safe_lua_search_dir(&bad_dir));
        assert_eq!(
            sanitize_package_path("./?.lua;?.lua;/usr/share/lua/5.1/?.lua;;"),
            "/usr/share/lua/5.1/?.lua"
        );

        let rt = BrowserRuntime::new(paths.clone()).unwrap();
        let pkg: Table = rt.lua.globals().get("package").unwrap();
        let path: String = pkg.get("path").unwrap();
        let cpath: String = pkg.get("cpath").unwrap();
        assert!(!path.split(';').any(|p| p.starts_with("./") || p == "?.lua"));
        assert_eq!(cpath, "");

        // Bytecode chunks are rejected.
        assert!(rt.load_lua("\x1bLJ\x01\x00bad", "bc.lua").is_err());

        // Symlinked init.lua to a safe dotfiles path still loads.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let real_init = base.join("dotfiles-init.lua");
            fs::write(&real_init, "b.opt.home_url = 'https://dot.example/'\n").unwrap();
            fs::set_permissions(&real_init, fs::Permissions::from_mode(0o600)).unwrap();
            std::os::unix::fs::symlink(&real_init, &paths.init_lua).unwrap();
            rt.reload().unwrap();
            assert_eq!(rt.options().home_url, "https://dot.example/");

            // World-writable target is rejected.
            fs::set_permissions(&real_init, fs::Permissions::from_mode(0o666)).unwrap();
            assert!(rt.reload().is_err());

            // Oversized init.lua is rejected.
            fs::set_permissions(&real_init, fs::Permissions::from_mode(0o600)).unwrap();
            let oversized = "--".to_string() + &"a".repeat((MAX_INIT_LUA_BYTES + 16) as usize);
            fs::write(&real_init, oversized).unwrap();
            assert!(rt.reload().is_err());

            // Broken symlink fails reload loudly instead of silently resetting to defaults.
            fs::remove_file(&real_init).unwrap();
            assert!(rt.reload().is_err());

            // World-writable package.path dir is stripped; require() rejects bytecode modules.
            let writable = base.join("writable-lua");
            fs::create_dir_all(&writable).unwrap();
            fs::set_permissions(&writable, fs::Permissions::from_mode(0o777)).unwrap();
            assert_eq!(
                sanitize_package_path(&format!("{}/?.lua", writable.display())),
                ""
            );
            let lua_dir = paths.config_dir.join("lua");
            fs::create_dir_all(&lua_dir).unwrap();
            fs::write(lua_dir.join("evilmod.lua"), b"\x1bLJ\x01\x00bad").unwrap();
            assert!(rt.load_lua("require('evilmod')", "req_bc.lua").is_err());
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn configures_search_bangs_validates_entries_and_rolls_back_on_error() {
        let paths = temp_paths("search-bangs");
        let rt = BrowserRuntime::new(paths.clone()).unwrap();
        assert_eq!(rt.options().search_bangs, crate::default_search_bangs());

        assert_eq!(
            rt.run_command(":open !gh tokio"),
            (
                Ok(()),
                vec![HostEffect::OpenUrl(
                    "https://github.com/search?q=tokio".into()
                )]
            )
        );
        assert_eq!(
            rt.run_command(":tabnew !gh"),
            (
                Ok(()),
                vec![HostEffect::NewTab {
                    url: Some("https://github.com/".into()),
                    container: None,
                    private: false,
                }]
            )
        );
        assert_eq!(
            rt.run_command(":open !unknown query"),
            (
                Ok(()),
                vec![HostEffect::OpenUrl(
                    "https://duckduckgo.com/?q=%21unknown%20query".into()
                )]
            )
        );

        // Reading returns a copy; mutating it does not bypass validation.
        rt.load_lua(
            r#"
            local bangs = b.opt.search_bangs
            bangs.evil = "javascript:alert(1)"
            assert(b.opt.search_bangs.evil == nil)

            local next_bangs = b.opt.search_bangs
            next_bangs.r = nil
            next_bangs.g = nil
            next_bangs.RS = "https://doc.rust-lang.org/std/?search={query}"
            b.opt.search_bangs = next_bangs
            assert(b.opt.search_bangs.g == nil)
            assert(b.opt.search_bangs.rs == "https://doc.rust-lang.org/std/?search={query}")
            b.cmd.create("rsnew", function()
                b.tab.new("!rs vec")
            end)
            "#,
            "init.lua",
        )
        .unwrap();

        assert!(!rt.options().search_bangs.contains_key("g"));
        assert_eq!(
            rt.run_command(":open !rs hashmap"),
            (
                Ok(()),
                vec![HostEffect::OpenUrl(
                    "https://doc.rust-lang.org/std/?search=hashmap".into()
                )]
            )
        );
        assert_eq!(
            rt.run_command(":rsnew"),
            (
                Ok(()),
                vec![HostEffect::NewTab {
                    url: Some("https://doc.rust-lang.org/std/?search=vec".into()),
                    container: None,
                    private: false,
                }]
            )
        );

        // Invalid assignments fail without mutating live search_bangs.
        let before = rt.options().search_bangs;
        for bad in [
            r#"b.opt.search_bangs = "not-a-table""#,
            r#"b.opt.search_bangs = { "https://example.com/?q={query}" }"#,
            r#"b.opt.search_bangs = { ["bad key"] = "https://example.com/?q={query}" }"#,
            r#"b.opt.search_bangs = { g = "https://a.example/?q={query}", G = "https://b.example/?q={query}" }"#,
            r#"b.opt.search_bangs = { x = "javascript:alert(1)" }"#,
            r#"b.opt.search_bangs = { x = "file:///etc/passwd" }"#,
            r#"b.opt.search_bangs = { x = "data:text/html,hi" }"#,
            r#"b.opt.search_bangs = { x = 123 }"#,
        ] {
            assert!(rt.load_lua(bad, "bad.lua").is_err(), "expected error for: {bad}");
            assert_eq!(rt.options().search_bangs, before);
        }

        // Reload rollback preserves live search_bangs when init.lua fails mid-way.
        fs::create_dir_all(&paths.config_dir).unwrap();
        fs::write(
            &paths.init_lua,
            r#"
            b.opt.search_bangs = { docs = "https://docs.rs/releases/search?query={query}" }
            "#,
        )
        .unwrap();
        rt.reload().unwrap();
        assert_eq!(rt.options().search_bangs.len(), 1);

        fs::write(
            &paths.init_lua,
            r#"
            b.opt.search_bangs = { ok = "https://example.com/?q={query}" }
            b.opt.search_bangs = { bad = "javascript:alert(1)" }
            "#,
        )
        .unwrap();
        assert!(rt.reload().is_err());
        assert_eq!(
            rt.options().search_bangs.get("docs").map(String::as_str),
            Some("https://docs.rs/releases/search?query={query}")
        );
        assert!(!rt.options().search_bangs.contains_key("ok"));

        let _ = fs::remove_dir_all(paths.config_dir.parent().unwrap());
    }
}
