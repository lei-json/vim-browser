mod command_menu;
mod hibernation;
mod jumplist;
mod marks;
mod sidebar_pages;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

use browser_core::{
    BrowserRuntime, ClearTarget, ContainerId, DEFAULT_PASSWORD_LEN, HintMode, HistoryStore,
    HostEffect, Key, KeyHandleResult, MAX_ZOOM, MIN_ZOOM, MarkPosition, Mode, PasswordMode, PermAction,
    PermissionKind, PickerItem, PickerKind, PickerSource, SessionAction, SessionTab, ShieldArg,
    SidebarKind,
    generate_password, host_from_url, origin_from_url, parse_origin, read_firefox_places,
    ensure_private_dir, resolve_firefox_places_path, resolve_input,
    sanitize_navigation_url, session_url, suggest_save_filename, unique_download_path,
};
use gtk4::glib::{self, Propagation};
use gtk4::prelude::*;
use gtk4::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, Entry, EventControllerKey,
    FileLauncher, Label, Orientation, PropagationPhase, ScrolledWindow, Stack, TextView, gio,
};
use webkit6::prelude::*;
use webkit6::{
    ClipboardPermissionRequest, CookieAcceptPolicy, DeviceInfoPermissionRequest, FindOptions,
    GeolocationPermissionRequest, LoadEvent, NavigationPolicyDecision, NavigationType,
    NetworkSession, NotificationPermissionRequest, PermissionRequest, PermissionState,
    PointerLockPermissionRequest, PolicyDecisionType, PrintOperation, UserContentManager,
    UserMediaPermissionRequest, WebView,
};

use crate::blocking::{FilterManager, sync_adblock_config_file, sync_shield_disabled_file};
use crate::downloads::{
    DownloadState, DownloadTracker, is_potentially_dangerous_filename, is_safe_http_retry_url,
};
use crate::hints;
use crate::keys::gdk_to_key_chord;
use crate::link_find;
use crate::passwords;
use crate::picker::{Picker, PickerTarget};
use crate::reader;
use crate::sidebar::{
    DownloadKeyAction, MarkSidebarItem, PageAction, PasswordSidebarMeta, SIDEBAR_HISTORY_LIMIT,
    Sidebar, SidebarData, SidebarEntry, download_key_action,
};
use crate::theme;
use crate::which_key::WhichKey;

const TOGGLE_PLAYBACK_JS: &str = r#"(function() {
  const media = Array.from(document.querySelectorAll("video, audio"));
  const playing = media.filter(el => !el.paused && !el.ended);
  if (playing.length) {
    for (const el of playing) el.pause();
    return "paused";
  }
  const target = media.find(el => el.currentSrc || el.src || el.srcObject);
  if (!target) return "none";
  target.play().catch(() => {});
  return "play";
})();"#;

const ZOOM_STEP: f64 = 0.1;
const ZOOM_EPSILON: f64 = 1e-6;
const PICKER_HISTORY_LIMIT: usize = 500;
const MAX_FIND_MATCHES: u32 = 1000;
const ISOLATED_JS_WORLD: &str = "browser_isolated";
const MAX_POPUPS_PER_TAB: u32 = 5;
const MAX_POPUPS_GLOBAL: u32 = 20;
const MAX_VIEW_SOURCE_BYTES: usize = 2 * 1024 * 1024;
static FILTERS_UPDATING: AtomicBool = AtomicBool::new(false);

pub struct SessionCoordinator {
    open_normal_windows: RefCell<HashSet<i64>>,
    windows: RefCell<Vec<(i64, Weak<RefCell<BrowserState>>)>>,
    all_sessions: RefCell<HashMap<ContainerId, NetworkSession>>,
    next_window_id: Cell<i64>,
    quitting: Cell<bool>,
    hibernate_timer: Cell<Option<glib::SourceId>>,
}

impl SessionCoordinator {
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            open_normal_windows: RefCell::new(HashSet::new()),
            windows: RefCell::new(Vec::new()),
            all_sessions: RefCell::new(HashMap::new()),
            next_window_id: Cell::new(1),
            quitting: Cell::new(false),
            hibernate_timer: Cell::new(None),
        })
    }

    pub fn schedule_filter_updates(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let mut last_attempt = None;
        glib::timeout_add_local(Duration::from_secs(60), move || {
            let Some(coord) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let window = coord
                .windows
                .borrow()
                .iter()
                .filter_map(|(_, w)| w.upgrade())
                .find(|w| {
                    w.try_borrow()
                        .is_ok_and(|st| st.tabs.iter().any(|t| !t.private))
                });
            if let Some(window) = window {
                let rt = Rc::clone(&window.borrow().runtime);
                let opts = rt.options();
                if opts.auto_update_filters
                    && opts.block_enabled
                    && !FILTERS_UPDATING.load(Ordering::Acquire)
                    && last_attempt
                        .is_none_or(|t: Instant| t.elapsed() >= Duration::from_secs(3600))
                    && crate::blocking::filters_due(&rt.paths().adblock_cache_dir)
                {
                    last_attempt = Some(Instant::now());
                    update_filters_async(&window);
                }
            }
            glib::ControlFlow::Continue
        });
    }

    fn register_session(&self, container: ContainerId, session: NetworkSession) {
        self.all_sessions.borrow_mut().insert(container, session);
    }

    fn all_session_entries(&self) -> (HashSet<ContainerId>, Vec<NetworkSession>) {
        let map = self.all_sessions.borrow();
        (map.keys().cloned().collect(), map.values().cloned().collect())
    }

    pub fn seed_next_window_id(&self, max_existing: i64) {
        let candidate = max_existing.saturating_add(1).max(1);
        if candidate > self.next_window_id.get() {
            self.next_window_id.set(candidate);
        }
    }

    pub fn alloc_window_id(&self) -> i64 {
        let id = self.next_window_id.get().max(1);
        self.next_window_id.set(id.saturating_add(1));
        id
    }

    fn register_normal_window(&self, window_id: i64, state: &Rc<RefCell<BrowserState>>) {
        self.open_normal_windows.borrow_mut().insert(window_id);
        let mut windows = self.windows.borrow_mut();
        windows.retain(|(id, weak)| *id != window_id && weak.strong_count() > 0);
        windows.push((window_id, Rc::downgrade(state)));
    }

    fn mark_quitting(&self) {
        self.quitting.set(true);
    }

    fn should_delete_on_close(&self) -> bool {
        !self.quitting.get() && self.open_normal_windows.borrow().len() > 1
    }

    fn should_clear_data_on_close(&self) -> bool {
        self.quitting.get() || self.open_normal_windows.borrow().len() <= 1
    }

    fn unregister_normal_window(&self, window_id: i64) {
        self.open_normal_windows.borrow_mut().remove(&window_id);
        self.windows
            .borrow_mut()
            .retain(|(id, weak)| *id != window_id && weak.strong_count() > 0);
    }

    fn persist_all_normal_windows(&self) {
        let live: Vec<Rc<RefCell<BrowserState>>> = self
            .windows
            .borrow()
            .iter()
            .filter_map(|(_, weak)| weak.upgrade())
            .collect();
        for st_rc in live {
            persist_session(&st_rc);
        }
    }
}

#[derive(Clone, Copy)]
enum Direction { Back, Forward }

#[derive(Default)]
struct Navigation {
    current: String,
    back: Vec<String>,
    forward: Vec<String>,
    pending: Option<Direction>,
    skip_next_jump: bool,
    restored: bool,
    scroll_y: i32,
    restore_y: Option<i32>,
}

impl Navigation {
    fn commit(&mut self, uri: &str) -> Option<(String, i32)> {
        let direction = self.pending.take();
        let skip = std::mem::take(&mut self.skip_next_jump);
        if uri == self.current { return None; }
        let old_scroll = self.scroll_y;
        let previous = std::mem::replace(&mut self.current, uri.to_owned());
        self.scroll_y = 0;
        self.restore_y = None;
        let stack = match direction {
            Some(Direction::Forward) => {
                self.forward.pop();
                &mut self.back
            }
            Some(Direction::Back) => {
                self.back.pop();
                &mut self.forward
            }
            None => {
                self.forward.clear();
                &mut self.back
            }
        };
        let is_valid = session_url(&previous);
        if is_valid {
            if stack.len() >= 50 { stack.remove(0); }
            stack.push(previous.clone());
        }
        (direction.is_none() && !skip && is_valid).then_some((previous, old_scroll))
    }
}

struct Tab {
    navigation: Navigation,
    local_marks: BTreeMap<char, (String, i32)>,
    pinned: bool,
    id: u64,
    container: ContainerId,
    private: bool,
    page: Option<LivePage>,
    background_since: Option<Instant>,
    muted: bool,
    title: String,
    url: String,
}

struct LivePage {
    view: WebView,
    ucm: UserContentManager,
    applied_shield: (bool, u64),
    non_get: bool,
    checking: Cell<bool>,
    waking: bool,
}

impl Tab {
    fn view(&self) -> Option<WebView> {
        self.page.as_ref().map(|p| p.view.clone())
    }

    fn with_view(&self) -> Option<(&Self, WebView)> {
        Some((self, self.view()?))
    }

    fn update_shield(&mut self, enabled: bool, generation: u64) -> Option<UserContentManager> {
        let page = self.page.as_mut()?;
        if page.applied_shield == (enabled, generation) {
            return None;
        }
        page.applied_shield = (enabled, generation);
        Some(page.ucm.clone())
    }
}

struct BrowserState {
    app: Application,
    window: ApplicationWindow,
    runtime: Rc<BrowserRuntime>,
    history: Rc<HistoryStore>,
    filters: Rc<FilterManager>,
    filter_listener_id: u64,
    downloads: Rc<DownloadTracker>,
    download_listener_id: u64,
    session_coord: Rc<SessionCoordinator>,
    window_id: i64,
    password_generation: u64,
    picker: Rc<Picker>,
    top_bar: GtkBox,
    fullscreen_banner: Label,
    bottom_bar: GtkBox,
    sidebar: Rc<Sidebar>,
    which_key: Rc<WhichKey>,
    mode_label: Label,
    container_label: Label,
    shield_label: Label,
    tab_strip: GtkBox,
    stack: Stack,
    status_label: Label,
    status_buffer_label: Label,
    command_bar: GtkBox,
    command_entry: Entry,
    command_menu: command_menu::CommandMenu,
    find_bar: GtkBox,
    find_prefix: Label,
    find_entry: Entry,
    find_count_label: Label,
    sessions: HashMap<ContainerId, NetworkSession>,
    ephemeral_session: Option<NetworkSession>,
    tabs: Vec<Tab>,
    closed_tabs: Vec<(String, ContainerId)>,
    deleted_bookmarks: VecDeque<browser_core::BookmarkEntry>,
    active_index: usize,
    active_container: ContainerId,
    window_private: bool,
    mode: Mode,
    next_tab_id: u64,
    find_query: String,
    find_links_only: bool,
    hint_input: String,
    hint_mode: HintMode,
    hint_gen: u64,
    hints_dirty: bool,
    hints_show_ready: bool,
    hints_in_flight: bool,
    last_block_enabled: bool,
    last_strip_referer: bool,
    last_js_enabled: bool,
    restoring_session: bool,
    last_blocked_permission: Option<(String, PermissionKind)>,
    private_permissions: HashSet<(String, String)>,
    private_zoom: HashMap<String, f64>,
    private_command_history: Vec<String>,
    private_marks: BTreeMap<char, MarkPosition>,
    previous_mark: Option<marks::PreviousMark>,
    private_previous_mark: Option<marks::PreviousMark>,
    jumplist: jumplist::JumpList,
    private_jumplist: jumplist::JumpList,
    redirect_rewrites: HashMap<u64, VecDeque<(String, Instant)>>,
    popup_tabs: HashSet<u64>,
    popup_counts: HashMap<u64, u32>,
    global_popups: u32,
    inspector_open: HashMap<u64, glib::SignalHandlerId>,
    chrome_fullscreen: bool,
    html5_fullscreen: bool,
    sidebar_was_open: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn open_window(
    app: &Application,
    runtime: Rc<BrowserRuntime>,
    history: Rc<HistoryStore>,
    filters: Rc<FilterManager>,
    downloads: Rc<DownloadTracker>,
    session_coord: Rc<SessionCoordinator>,
    window_id: i64,
    initial_container: ContainerId,
    private: bool,
    initial_url: Option<String>,
    initial_tabs: Option<Vec<SessionTab>>,
) {
    let window = ApplicationWindow::builder()
        .application(app)
        .title(if private {
            "Browser (Private)"
        } else {
            "Browser"
        })
        .default_width(1280)
        .default_height(800)
        .build();

    window.add_css_class("nvim-window");
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.add_css_class("root-box");

    // Compact square Neovim-style tabline (window/tab titles, no rounded pills).
    let top_bar = GtkBox::new(Orientation::Horizontal, 0);
    top_bar.add_css_class("top-bar");

    let tab_strip = GtkBox::new(Orientation::Horizontal, 0);
    tab_strip.add_css_class("tab-strip");
    let tab_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Automatic)
        .vscrollbar_policy(gtk4::PolicyType::Never)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .hexpand(true)
        .child(&tab_strip)
        .build();

    top_bar.append(&tab_scroll);

    let stack = Stack::new();
    stack.set_vexpand(true);
    stack.set_hexpand(true);

    let sidebar = Sidebar::new();
    let content_row = GtkBox::new(Orientation::Horizontal, 0);
    content_row.set_vexpand(true);
    content_row.set_hexpand(true);
    content_row.append(&sidebar.container);
    content_row.append(&stack);

    // Compact Neovim-style bottom bar: mini.statusline row, find prompt, bare `:` cmdline.
    let bottom_bar = GtkBox::new(Orientation::Vertical, 0);
    bottom_bar.add_css_class("bottom-bar");

    let mode_label = Label::new(Some(Mode::Normal.short_label()));
    mode_label.add_css_class("mode-pill");
    mode_label.add_css_class("mode-normal");
    mode_label.set_width_chars(2);
    mode_label.set_halign(Align::Center);

    let container_label = Label::new(Some(if private {
        "private"
    } else {
        initial_container.as_str()
    }));
    container_label.add_css_class("container-pill");
    if private {
        container_label.add_css_class("container-pill-private");
    }

    let command_bar = GtkBox::new(Orientation::Horizontal, 0);
    command_bar.add_css_class("command-bar");
    let command_prefix = Label::new(Some(":"));
    command_prefix.add_css_class("command-prefix");
    let command_entry = Entry::builder().hexpand(true).build();
    command_entry.set_has_frame(false);
    command_entry.set_tooltip_text(Some("Command line (press :, o, or <C-l>)"));
    command_entry.add_css_class("nvim-cmdline");
    command_entry.set_editable(false);
    command_bar.append(&command_prefix);
    command_bar.append(&command_entry);

    let find_bar = GtkBox::new(Orientation::Horizontal, 0);
    find_bar.add_css_class("find-bar");
    let find_prefix = Label::new(Some("/"));
    find_prefix.add_css_class("find-prefix");
    let find_entry = Entry::builder().hexpand(true).build();
    find_entry.set_has_frame(false);
    find_entry.set_tooltip_text(Some("Find in page"));
    find_entry.add_css_class("nvim-cmdline");
    find_entry.set_editable(false);
    let find_count_label = Label::new(None);
    find_count_label.add_css_class("find-count");
    find_count_label.set_margin_start(4);
    find_count_label.set_margin_end(4);
    find_bar.append(&find_prefix);
    find_bar.append(&find_entry);
    find_bar.append(&find_count_label);
    find_bar.set_visible(false);

    let shield_label = Label::new(Some("shield off"));
    shield_label.add_css_class("shield-pill-off");
    shield_label.set_tooltip_text(Some("Adblock shield is disabled (:shield on)"));
    shield_label.set_visible(false);

    let status_row = GtkBox::new(Orientation::Horizontal, 0);
    status_row.add_css_class("status-row");
    let status_label = Label::new(Some("Ready"));
    status_label.add_css_class("status-line");
    status_label.set_halign(Align::Start);
    status_label.set_hexpand(true);
    status_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);

    let status_buffer_label = Label::new(Some("[No Name]"));
    status_buffer_label.add_css_class("status-buffer");
    status_buffer_label.set_halign(Align::End);
    status_buffer_label.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
    status_buffer_label.set_max_width_chars(64);

    status_row.append(&mode_label);
    status_row.append(&container_label);
    status_row.append(&shield_label);
    status_row.append(&status_label);
    status_row.append(&status_buffer_label);

    bottom_bar.append(&status_row);
    bottom_bar.append(&find_bar);
    bottom_bar.append(&command_bar);

    let picker = Picker::new();
    let which_key = WhichKey::new();

    let fullscreen_banner = Label::new(None);
    fullscreen_banner.add_css_class("fullscreen-banner");
    fullscreen_banner.set_halign(Align::Fill);
    fullscreen_banner.set_visible(false);

    root.append(&top_bar);
    root.append(&fullscreen_banner);
    let command_menu = command_menu::CommandMenu::new();
    let overlay = gtk4::Overlay::new();
    overlay.set_child(Some(&content_row));
    overlay.add_overlay(&command_menu.list);
    root.append(&overlay);
    root.append(&picker.container);
    root.append(&which_key.container);
    root.append(&bottom_bar);
    window.set_child(Some(&root));

    let init_opts = runtime.options();
    let last_block_enabled = init_opts.block_enabled;
    let last_strip_referer = init_opts.strip_cross_origin_referer;
    let last_js_enabled = init_opts.js_enabled;
    let state = Rc::new(RefCell::new(BrowserState {
        app: app.clone(),
        window: window.clone(),
        runtime,
        history,
        filters: Rc::clone(&filters),
        filter_listener_id: 0,
        downloads: Rc::clone(&downloads),
        download_listener_id: 0,
        session_coord: Rc::clone(&session_coord),
        window_id,
        top_bar,
        fullscreen_banner,
        bottom_bar: bottom_bar.clone(),
        password_generation: 0,
        picker: Rc::clone(&picker),
        sidebar: Rc::clone(&sidebar),
        which_key: Rc::clone(&which_key),
        mode_label,
        container_label,
        shield_label,
        tab_strip,
        stack,
        status_label,
        status_buffer_label,
        command_bar,
        command_entry: command_entry.clone(),
        command_menu,
        find_bar,
        find_prefix,
        find_entry: find_entry.clone(),
        find_count_label,
        sessions: HashMap::new(),
        ephemeral_session: None,
        tabs: Vec::new(),
        closed_tabs: Vec::new(),
        deleted_bookmarks: VecDeque::new(),
        active_index: 0,
        active_container: initial_container,
        window_private: private,
        mode: Mode::Normal,
        next_tab_id: 1,
        find_query: String::new(),
        find_links_only: false,
        hint_input: String::new(),
        hint_mode: HintMode::Click,
        hint_gen: 0,
        hints_dirty: false,
        hints_show_ready: false,
        hints_in_flight: false,
        last_block_enabled,
        last_strip_referer,
        last_js_enabled,
        restoring_session: false,
        last_blocked_permission: None,
        private_permissions: HashSet::new(),
        private_zoom: HashMap::new(),
        private_command_history: Vec::new(),
        private_marks: BTreeMap::new(),
        previous_mark: None,
        private_previous_mark: None,
        jumplist: jumplist::JumpList::default(),
        private_jumplist: jumplist::JumpList::default(),
        redirect_rewrites: HashMap::new(),
        popup_tabs: HashSet::new(),
        popup_counts: HashMap::new(),
        global_popups: 0,
        inspector_open: HashMap::new(),
        chrome_fullscreen: false,
        html5_fullscreen: false,
        sidebar_was_open: false,
    }));

    // Keep browser chrome hidden whenever the window enters fullscreen
    // (covers F11, HTML5 video fullscreen, and WM fullscreen).
    {
        let state = Rc::clone(&state);
        window.connect_fullscreened_notify(move |win| {
            set_chrome_fullscreen(&state, win.is_fullscreen());
        });
    }

    // Ensure initial mode pill classes and locked entry state are applied.
    {
        let mut st = state.borrow_mut();
        set_mode(&mut st, Mode::Normal);
    }

    if !private {
        session_coord.register_normal_window(window_id, &state);
    }

    // Re-apply compiled content filters to open tabs as soon as compilation finishes.
    {
        let weak_state = Rc::downgrade(&state);
        let listener_id = filters.add_listener(move || {
            if let Some(state_rc) = weak_state.upgrade() {
                sync_all_shields(&state_rc);
            }
        });
        state.borrow_mut().filter_listener_id = listener_id;
    }

    // Surface download progress, completion, and failures in the status line
    // and refresh the downloads sidebar when open.
    {
        let weak_state = Rc::downgrade(&state);
        let listener_id = downloads.add_listener(move |private, msg| {
            let Some(state_rc) = weak_state.upgrade() else {
                return;
            };
            let refresh_downloads = {
                let Ok(st) = state_rc.try_borrow() else {
                    return;
                };
                let is_private_view = active_tab_is_private(&st);
                if private != is_private_view {
                    return;
                }
                set_status(&st, msg);
                st.sidebar.is_visible() && st.sidebar.active_kind() == Some(SidebarKind::Downloads)
            };
            if refresh_downloads {
                render_sidebar(&state_rc, SidebarKind::Downloads, false);
            }
        });
        state.borrow_mut().download_listener_id = listener_id;
    }

    // Persist or prune session state and detach listeners when the window closes.
    {
        let state = Rc::clone(&state);
        window.connect_close_request(move |_| {
            let (history, window_id, window_private, session_coord, filters, filter_id, downloads, download_id) = {
                let st = state.borrow();
                (
                    Rc::clone(&st.history),
                    st.window_id,
                    st.window_private,
                    Rc::clone(&st.session_coord),
                    Rc::clone(&st.filters),
                    st.filter_listener_id,
                    Rc::clone(&st.downloads),
                    st.download_listener_id,
                )
            };
            if !window_private {
                let (opts, app, paths) = {
                    let st = state.borrow();
                    (st.runtime.options(), st.app.clone(), st.runtime.paths())
                };
                if !opts.restore_session || opts.clear_data_on_exit {
                    let _ = history.clear_session();
                } else if session_coord.should_delete_on_close() {
                    let _ = history.delete_window_session(window_id);
                } else {
                    persist_session(&state);
                }
                if session_coord.should_clear_data_on_close() && opts.clear_data_on_exit {
                    clear_browsing_data_on_exit(&app, &history, &paths, &session_coord, false);
                }
                session_coord.unregister_normal_window(window_id);
            }
            filters.remove_listener(filter_id);
            downloads.remove_listener(download_id);
            Propagation::Proceed
        });
    }

    // Inline fuzzy picker live filtering and row activation.
    {
        let picker_ref = Rc::clone(&picker);
        picker.entry.connect_changed(move |_| {
            if picker_ref.is_visible() {
                picker_ref.refresh();
            }
        });
    }
    {
        let state = Rc::clone(&state);
        picker.list_box.connect_row_activated(move |_, _| {
            activate_picker(&state, false);
        });
    }

    command_menu::wire(&state);

    // Command bar submit.
    {
        let state = Rc::clone(&state);
        command_entry.connect_activate(move |entry| {
            let raw_line = entry.text().to_string();
            let (rt, wv, line) = {
                let mut st = state.borrow_mut();
                let line = command_menu::resolve_submit(&mut st, &raw_line);
                command_menu::record_command(&mut st, &line);
                set_mode(&mut st, Mode::Normal);
                entry.set_text("");
                let wv = st.active_view();
                (Rc::clone(&st.runtime), wv, line)
            };
            if let Some(wv) = wv {
                wv.grab_focus();
            }
            let (res, effects) = rt.run_command(&line);
            if let Err(err) = res {
                set_status(&state.borrow(), &err);
            }
            drain_effects(&state, effects);
        });
    }

    // Find bar live update and submit.
    {
        let state = Rc::clone(&state);
        find_entry.connect_changed(move |entry| {
            let query = entry.text().to_string();
            run_find_query(&state, query, false);
        });
    }
    {
        let state = Rc::clone(&state);
        find_entry.connect_activate(move |_| {
            let (wv, fc, links_only, has_query) = {
                let mut st = state.borrow_mut();
                let wv = st.active_view();
                let fc = wv.as_ref().and_then(WebViewExt::find_controller);
                let links_only = st.find_links_only;
                let has_query = !st.find_query.is_empty();
                st.find_bar.set_visible(false);
                if links_only {
                    reset_link_find_state(&mut st);
                }
                set_mode(&mut st, Mode::Normal);
                (wv, fc, links_only, has_query)
            };
            if links_only {
                if let Some(wv) = wv.as_ref()
                    && has_query
                {
                    eval_isolated_js(wv, &link_find::follow_link_find_js(), |_| {});
                }
            } else if let Some(fc) = fc
                && has_query
            {
                fc.search_next();
            }
            if let Some(wv) = wv {
                wv.grab_focus();
            }
        });
    }

    sidebar_pages::wire_rename(&state);

    // Left Neo-tree-style sidebar close, live search filter, and row activation.
    {
        let state = Rc::clone(&state);
        sidebar.close_btn.connect_clicked(move |_| {
            let (sidebar, wv) = {
                let st = state.borrow();
                (
                    Rc::clone(&st.sidebar),
                    st.active_view(),
                )
            };
            sidebar.close();
            if let Some(wv) = wv {
                wv.grab_focus();
            }
        });
    }
    {
        let state = Rc::clone(&state);
        sidebar.search_entry.connect_changed(move |_| {
            refresh_sidebar_if_open(&state);
        });
    }
    {
        let state = Rc::clone(&state);
        sidebar.search_entry.connect_activate(move |_| {
            let sidebar = {
                let mut st = state.borrow_mut();
                set_mode(&mut st, Mode::Normal);
                Rc::clone(&st.sidebar)
            };
            sidebar.select_first_leaf();
            sidebar.list_box.grab_focus();
        });
    }
    {
        let state = Rc::clone(&state);
        sidebar.list_box.connect_row_activated(move |_, row| {
            let idx = row.index();
            if idx >= 0 {
                activate_sidebar_row(&state, idx as usize);
            }
        });
    }

    // Window-level key routing in capture phase.
    let key_controller = EventControllerKey::new();
    key_controller.set_propagation_phase(PropagationPhase::Capture);
    {
        let state = Rc::clone(&state);
        key_controller.connect_key_pressed(move |_, keyval, _, modifiers| {
            let Some(chord) = gdk_to_key_chord(keyval, modifiers) else {
                return Propagation::Proceed;
            };

            let sidebar = Rc::clone(&state.borrow().sidebar);
            if sidebar.rename_id.get().is_some() {
                if chord.mods.is_empty() && chord.key == Key::Escape {
                    sidebar.focus_selection();
                    set_status(&state.borrow(), "Rename cancelled");
                    return Propagation::Stop;
                }
                return Propagation::Proceed;
            }

            let (picker_open, entry_focused, cmd_focused, find_focused, sb_search_focused, mode, rt) = {
                let st = state.borrow();
                let picker_open = st.picker.is_visible();
                let focus = GtkWindowExt::focus(&st.window);
                let cmd_focused = entry_focused_by(&st.command_entry, focus.as_ref());
                let find_focused = entry_focused_by(&st.find_entry, focus.as_ref());
                let sb_search_focused = entry_focused_by(&st.sidebar.search_entry, focus.as_ref());
                let focused = cmd_focused || find_focused || sb_search_focused;
                (
                    picker_open,
                    focused,
                    cmd_focused,
                    find_focused,
                    sb_search_focused,
                    st.mode,
                    Rc::clone(&st.runtime),
                )
            };

            if picker_open {
                if chord.mods.is_empty() && chord.key == Key::Escape {
                    let (picker, wv) = {
                        let mut st = state.borrow_mut();
                        set_mode(&mut st, Mode::Normal);
                        let wv = st.active_view();
                        (Rc::clone(&st.picker), wv)
                    };
                    picker.close();
                    if let Some(wv) = wv {
                        wv.grab_focus();
                    }
                    return Propagation::Stop;
                }
                if (chord.mods.is_empty() && chord.key == Key::Down)
                    || (chord.mods.ctrl
                        && !chord.mods.alt
                        && !chord.mods.shift
                        && chord.key == Key::Char('n'))
                {
                    let picker = Rc::clone(&state.borrow().picker);
                    picker.move_selection(1);
                    return Propagation::Stop;
                }
                if (chord.mods.is_empty() && chord.key == Key::Up)
                    || (chord.mods.ctrl
                        && !chord.mods.alt
                        && !chord.mods.shift
                        && chord.key == Key::Char('p'))
                {
                    let picker = Rc::clone(&state.borrow().picker);
                    picker.move_selection(-1);
                    return Propagation::Stop;
                }
                if chord.key == Key::Return && !chord.mods.alt && !chord.mods.super_key {
                    let new_tab = chord.mods.ctrl || chord.mods.shift;
                    activate_picker(&state, new_tab);
                    return Propagation::Stop;
                }
                if mode == Mode::Insert {
                    return Propagation::Proceed;
                }
            }

            if cmd_focused
                && mode == Mode::Command
                && command_menu::handle(&mut state.borrow_mut(), &chord)
            {
                return Propagation::Stop;
            }

            if sb_search_focused {
                if (chord.mods.is_empty() && chord.key == Key::Down)
                    || (chord.mods.ctrl
                        && !chord.mods.alt
                        && !chord.mods.shift
                        && chord.key == Key::Char('n'))
                {
                    let sidebar = Rc::clone(&state.borrow().sidebar);
                    sidebar.move_selection(1, false);
                    return Propagation::Stop;
                }
                if (chord.mods.is_empty() && chord.key == Key::Up)
                    || (chord.mods.ctrl
                        && !chord.mods.alt
                        && !chord.mods.shift
                        && chord.key == Key::Char('p'))
                {
                    let sidebar = Rc::clone(&state.borrow().sidebar);
                    sidebar.move_selection(-1, false);
                    return Propagation::Stop;
                }
            }

            if entry_focused {
                if find_focused {
                    let is_next = (chord.mods.ctrl
                        && !chord.mods.alt
                        && !chord.mods.shift
                        && !chord.mods.super_key
                        && matches!(chord.key, Key::Char('g' | 'G')))
                        || (chord.mods.is_empty() && chord.key == Key::F(3));
                    let is_prev = (chord.mods.ctrl
                        && chord.mods.shift
                        && !chord.mods.alt
                        && !chord.mods.super_key
                        && matches!(chord.key, Key::Char('g' | 'G')))
                        || (chord.mods.shift
                            && !chord.mods.ctrl
                            && !chord.mods.alt
                            && !chord.mods.super_key
                            && chord.key == Key::F(3));
                    if is_next {
                        step_find(&state, 1);
                        return Propagation::Stop;
                    }
                    if is_prev {
                        step_find(&state, -1);
                        return Propagation::Stop;
                    }
                }
                if chord.mods.is_empty() && chord.key == Key::Escape {
                    if sb_search_focused {
                        let (had_query, sidebar, wv) = {
                            let mut st = state.borrow_mut();
                            let had_query = !st.sidebar.search_entry.text().is_empty();
                            set_mode(&mut st, Mode::Normal);
                            let wv = st.active_view();
                            (had_query, Rc::clone(&st.sidebar), wv)
                        };
                        if had_query {
                            // Emit `changed` only after releasing `state` borrow.
                            sidebar.search_entry.set_text("");
                            sidebar.select_first_activatable();
                            sidebar.focus_selection();
                        } else if let Some(wv) = wv {
                            wv.grab_focus();
                        }
                        return Propagation::Stop;
                    }
                    close_find_bar(&state, true);
                    return Propagation::Stop;
                }
                let typing_allowed = mode == Mode::Insert
                    || (mode == Mode::Command && cmd_focused)
                    || (mode == Mode::Find && (find_focused || sb_search_focused));
                if typing_allowed {
                    return Propagation::Proceed;
                }
            }

            if mode == Mode::Hint {
                if chord.mods.is_empty() && chord.key == Key::Escape {
                    let wv = cancel_hints_if_active(&state);
                    set_status(&state.borrow(), "Ready");
                    if let Some(wv) = wv {
                        wv.grab_focus();
                    }
                    return Propagation::Stop;
                }
                if chord.mods.is_empty() && chord.key == Key::Backspace {
                    {
                        let mut st = state.borrow_mut();
                        st.hint_input.pop();
                        let status = format!("{}{}", hint_status_prefix(st.hint_mode), st.hint_input);
                        set_status(&st, &status);
                    }
                    dispatch_hint_filter(&state);
                    return Propagation::Stop;
                }
                if !chord.mods.ctrl
                    && !chord.mods.alt
                    && !chord.mods.super_key
                    && let Key::Char(ch) = chord.key
                    && ch.is_ascii_alphabetic()
                {
                    {
                        let mut st = state.borrow_mut();
                        st.hint_input.push(ch.to_ascii_lowercase());
                        let status = format!("{}{}", hint_status_prefix(st.hint_mode), st.hint_input);
                        set_status(&st, &status);
                    }
                    dispatch_hint_filter(&state);
                    return Propagation::Stop;
                }
                return Propagation::Stop;
            }

            if mode == Mode::Normal {
                let sidebar_focused = {
                    let st = state.borrow();
                    st.sidebar.is_visible()
                        && gtk4::prelude::GtkWindowExt::focus(&st.window).is_some_and(|w| {
                            w == st.sidebar.container.clone().upcast::<gtk4::Widget>()
                                || w.is_ancestor(&st.sidebar.container)
                        })
                };
                if sidebar_focused && !sb_search_focused {
                    if let Some(action) = sidebar.page_action(&chord) {
                        sidebar_pages::handle(&state, action);
                        return Propagation::Stop;
                    }
                    if sidebar.active_kind() == Some(SidebarKind::Downloads)
                        && let Some(action) = download_key_action(&chord)
                    {
                        handle_download_key_action(&state, action);
                        return Propagation::Stop;
                    }
                    if chord.mods.is_empty() {
                        match chord.key {
                            Key::Char('/') => {
                                let entry = {
                                    let mut st = state.borrow_mut();
                                    set_mode(&mut st, Mode::Find);
                                    st.sidebar.search_entry.clone()
                                };
                                entry.grab_focus();
                                entry.set_position(-1);
                                return Propagation::Stop;
                            }
                            Key::Char('j') | Key::Down => {
                                sidebar.move_selection(1, true);
                                return Propagation::Stop;
                            }
                            Key::Char('k') | Key::Up => {
                                sidebar.move_selection(-1, true);
                                return Propagation::Stop;
                            }
                            Key::Return | Key::Char('l') | Key::Right => {
                                if let Some((idx, _)) = sidebar.selected_entry() {
                                    activate_sidebar_row(&state, idx);
                                }
                                return Propagation::Stop;
                            }
                            Key::Char('h') | Key::Left => {
                                if let Some((idx, SidebarEntry::Group { key })) =
                                    sidebar.selected_entry()
                                    && sidebar.collapse_group(&key)
                                    && let Some(kind) = sidebar.active_kind()
                                {
                                    render_sidebar(&state, kind, false);
                                    sidebar.select_row_at(idx);
                                }
                                return Propagation::Stop;
                            }
                            Key::Char('q') => {
                                let wv = {
                                    let st = state.borrow();
                                    st.active_view()
                                };
                                sidebar.close();
                                if let Some(wv) = wv {
                                    wv.grab_focus();
                                }
                                return Propagation::Stop;
                            }
                            _ => {}
                        }
                    }
                }
            }

            if chord.mods.is_empty() && chord.key == Key::Escape {
                let exit_html5_fs = {
                    let st = state.borrow();
                    if st.html5_fullscreen {
                        Some((
                            st.window.clone(),
                            st.active_view(),
                        ))
                    } else {
                        None
                    }
                };
                if let Some((win, wv)) = exit_html5_fs {
                    if let Some(wv) = wv {
                        eval_isolated_js(
                            &wv,
                            "(function(){var fn=document.exitFullscreen||document.webkitExitFullscreen;if(fn&&(document.fullscreenElement||document.webkitFullscreenElement)){try{fn.call(document);}catch(_){}}})();",
                            |_| {},
                        );
                    }
                    win.unfullscreen();
                    set_chrome_fullscreen(&state, false);
                    if let Ok(mut st) = state.try_borrow_mut() {
                        st.html5_fullscreen = false;
                    }
                    return Propagation::Stop;
                }
            }

            if mode == Mode::Normal && chord.mods.is_empty() && chord.key == Key::Escape {
                let (dirty, wk_manual_open, sidebar_focused) = {
                    let st = state.borrow();
                    let wk_manual_open =
                        st.which_key.is_visible() && !st.which_key.is_auto_pending();
                    let sidebar_focused = st.sidebar.is_visible()
                        && gtk4::prelude::GtkWindowExt::focus(&st.window).is_some_and(|w| {
                            w == st.sidebar.container.clone().upcast::<gtk4::Widget>()
                                || w.is_ancestor(&st.sidebar.container)
                        });
                    (st.hints_dirty, wk_manual_open, sidebar_focused)
                };
                if dirty {
                    let wv = cancel_hints_if_active(&state);
                    set_status(&state.borrow(), "Ready");
                    if let Some(wv) = wv {
                        wv.grab_focus();
                    }
                    return Propagation::Stop;
                }
                if wk_manual_open {
                    let wk = Rc::clone(&state.borrow().which_key);
                    wk.close();
                    return Propagation::Stop;
                }
                if sidebar_focused {
                    let (sidebar, wv) = {
                        let st = state.borrow();
                        (
                            Rc::clone(&st.sidebar),
                            st.active_view(),
                        )
                    };
                    sidebar.close();
                    if let Some(wv) = wv {
                        wv.grab_focus();
                    }
                    return Propagation::Stop;
                }
            }

            if mode == Mode::Passthrough {
                if chord.mods.is_empty() && chord.key == Key::Escape {
                    let mut st = state.borrow_mut();
                    set_mode(&mut st, Mode::Normal);
                    return Propagation::Stop;
                }
                return Propagation::Proceed;
            }

            let block_typing = mode == Mode::Normal && is_typing_key(&chord);
            let (result, effects) = rt.handle_key(mode, chord);
            match result {
                KeyHandleResult::Unmatched => {
                    let wk = Rc::clone(&state.borrow().which_key);
                    if wk.is_auto_pending() {
                        wk.close();
                    }
                    if block_typing {
                        Propagation::Stop
                    } else {
                        Propagation::Proceed
                    }
                }
                KeyHandleResult::Pending => {
                    let km = rt.keymap();
                    let pending = km.pending();
                    if !pending.is_empty() {
                        let bindings = km.list_matching_prefix(mode, pending);
                        let (wk, picker) = {
                            let st = state.borrow();
                            (Rc::clone(&st.which_key), Rc::clone(&st.picker))
                        };
                        if picker.is_visible() {
                            picker.close();
                        }
                        wk.show(mode, pending, &bindings, true);
                    }
                    Propagation::Stop
                }
                KeyHandleResult::Consumed => {
                    let wk = Rc::clone(&state.borrow().which_key);
                    if wk.is_auto_pending() {
                        wk.close();
                    }
                    Propagation::Stop
                }
                KeyHandleResult::Matched => {
                    let wk = Rc::clone(&state.borrow().which_key);
                    if wk.is_auto_pending() {
                        wk.close();
                    }
                    drain_effects(&state, effects);
                    Propagation::Stop
                }
            }
        });
    }
    window.add_controller(key_controller);

    // Restore saved session tabs lazily: load only the active tab immediately and keep
    // restored background tabs sleeping (`page: None`) until selected.
    if let Some(saved_tabs) = initial_tabs.filter(|tabs| !tabs.is_empty()) {
        restore_tabs_lazily(&state, saved_tabs, private);
    } else {
        let start_url = initial_url.unwrap_or_else(|| state.borrow().runtime.options().home_url);
        add_tab(&state, Some(start_url), None, private);
    }
    if !private && !state.borrow().history.is_persistent() {
        set_status(
            &state.borrow(),
            "Warning: history database unavailable; running in temporary in-memory mode",
        );
    }
    window.present();
}

const ENABLED_WEBKIT_FEATURES: &[&str] = &["GlobalPrivacyControl", "PDFJSViewer"];
const DISABLED_WEBKIT_FEATURES: &[&str] = &[
    "SpeculationRulesPrefetch",
    "PrivateClickMeasurement",
    "SKAttribution",
];

fn set_js_enabled_on_settings(settings: &webkit6::Settings, enabled: bool) {
    settings.set_enable_javascript(enabled);
    settings.set_enable_javascript_markup(enabled);
}

fn configure_network_session(session: &NetworkSession, opts: &browser_core::Options) {
    session.set_persistent_credential_storage_enabled(false);
    session.set_tls_errors_policy(webkit6::TLSErrorsPolicy::Fail);
    let (itp, policy) = match opts.cookie_policy {
        browser_core::CookiePolicy::Itp => (true, CookieAcceptPolicy::NoThirdParty),
        browser_core::CookiePolicy::BlockThirdParty => (false, CookieAcceptPolicy::NoThirdParty),
        browser_core::CookiePolicy::BlockAll => (false, CookieAcceptPolicy::Never),
    };
    session.set_itp_enabled(itp);
    if let Some(cookies) = session.cookie_manager() {
        cookies.set_accept_policy(policy);
    }
}

fn configure_webview_settings(
    web_view: &WebView,
    opts: &browser_core::Options,
    js_enabled: bool,
    developer_extras: bool,
) {
    if let Some(settings) = WebViewExt::settings(web_view) {
        set_js_enabled_on_settings(&settings, js_enabled);
        settings.set_media_playback_requires_user_gesture(!opts.autoplay);
        settings.set_enable_webrtc(opts.webrtc_enabled);
        settings.set_enable_media_stream(opts.media_stream_enabled);
        settings.set_enable_webgl(opts.webgl_enabled);
        settings.set_enable_encrypted_media(opts.encrypted_media_enabled);
        settings.set_enable_html5_database(false);
        settings.set_javascript_can_open_windows_automatically(false);
        settings.set_javascript_can_access_clipboard(false);
        settings.set_enable_write_console_messages_to_stdout(false);
        settings.set_enable_developer_extras(developer_extras);
        settings.set_allow_file_access_from_file_urls(false);
        settings.set_allow_universal_access_from_file_urls(false);
        if let Some(features) = webkit6::Settings::all_features() {
            for i in 0..features.length() {
                let Some(feature) = features.get(i) else {
                    continue;
                };
                let Some(id) = feature.identifier() else {
                    continue;
                };
                if ENABLED_WEBKIT_FEATURES.contains(&id.as_str()) {
                    settings.set_feature_enabled(&feature, true);
                } else if DISABLED_WEBKIT_FEATURES.contains(&id.as_str()) {
                    settings.set_feature_enabled(&feature, false);
                }
            }
        }
    }
}

type ClearDoneCallback = Box<dyn FnOnce(usize, usize, usize)>;

fn clear_website_data_async(
    app: &Application,
    sessions: Vec<NetworkSession>,
    data_types: webkit6::WebsiteDataTypes,
    quit_after: bool,
    on_done: Option<ClearDoneCallback>,
) {
    let managers: Vec<_> = sessions
        .into_iter()
        .filter_map(|s| s.website_data_manager())
        .collect();
    if managers.is_empty() {
        if let Some(cb) = on_done {
            cb(0, 0, 0);
        }
        if quit_after {
            app.quit();
        }
        return;
    }
    let total = managers.len();
    let (tx, rx) = mpsc::channel::<bool>();
    for dm in managers {
        let tx = tx.clone();
        dm.clear(
            data_types,
            glib::TimeSpan::from_seconds(0),
            None::<&gio::Cancellable>,
            move |res| {
                let ok = match res {
                    Ok(()) => true,
                    Err(err) => {
                        eprintln!("[privacy warning] failed to clear website data: {err}");
                        false
                    }
                };
                let _ = tx.send(ok);
            },
        );
    }
    drop(tx);
    let mut hold = Some(app.hold());
    let app = app.clone();
    let mut cleared = 0usize;
    let mut failed = 0usize;
    let mut on_done = on_done;
    let started = Instant::now();
    glib::timeout_add_local(Duration::from_millis(20), move || {
        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(true) => cleared += 1,
                Ok(false) => failed += 1,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        let completed = cleared + failed;
        if completed >= total || disconnected || started.elapsed() >= Duration::from_secs(10) {
            if completed < total {
                let reason = if disconnected { "channel closed" } else { "timed out" };
                eprintln!(
                    "[privacy warning] website data clear {reason} ({completed}/{total} sessions finished, {cleared} cleared, {failed} failed)"
                );
            }
            if let Some(cb) = on_done.take() {
                cb(cleared, failed, total);
            }
            hold.take();
            if quit_after {
                app.quit();
            }
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

fn is_permission_granted(
    history: &HistoryStore,
    private_permissions: &HashSet<(String, String)>,
    is_private: bool,
    origin: &str,
    kind: PermissionKind,
) -> bool {
    if is_private {
        private_permissions.contains(&(origin.to_string(), kind.as_str().to_string()))
    } else {
        history
            .is_permission_allowed(origin, kind.as_str())
            .unwrap_or(false)
    }
}

fn js_enabled_for_url(
    opts: &browser_core::Options,
    history: &HistoryStore,
    private_permissions: &HashSet<(String, String)>,
    is_private: bool,
    url: &str,
) -> bool {
    if opts.js_enabled {
        return true;
    }
    origin_from_url(url).is_some_and(|origin| {
        is_permission_granted(
            history,
            private_permissions,
            is_private,
            &origin,
            PermissionKind::JavaScript,
        )
    })
}

fn zoom_for_url(
    history: &HistoryStore,
    private_zoom: &HashMap<String, f64>,
    is_private: bool,
    url: &str,
) -> f64 {
    let Some(host) = host_from_url(url) else {
        return 1.0;
    };
    let saved = if is_private {
        private_zoom.get(&host).copied()
    } else {
        history.site_zoom(&host).ok().flatten()
    };
    saved
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(MIN_ZOOM, MAX_ZOOM))
        .unwrap_or(1.0)
}

fn set_private_zoom(private_zoom: &mut HashMap<String, f64>, host: &str, zoom: f64) {
    if !zoom.is_finite() {
        return;
    }
    let clamped = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    if (clamped - 1.0).abs() < ZOOM_EPSILON {
        private_zoom.remove(host);
    } else {
        private_zoom.insert(host.to_string(), clamped);
    }
}

fn apply_zoom_for_tab(state: &Rc<RefCell<BrowserState>>, tab_id: u64, url: &str) {
    let (wv, zoom) = {
        let Ok(st) = state.try_borrow() else {
            return;
        };
        let Some(tab) = st.tabs.iter().find(|t| t.id == tab_id) else {
            return;
        };
        let is_private = tab.private || st.window_private;
        let zoom = zoom_for_url(&st.history, &st.private_zoom, is_private, url);
        let Some(view) = tab.view() else { return; };
        (view, zoom)
    };
    if (wv.zoom_level() - zoom).abs() > ZOOM_EPSILON {
        wv.set_zoom_level(zoom);
    }
}

fn save_and_apply_zoom(state: &Rc<RefCell<BrowserState>>, next: f64) {
    if !next.is_finite() {
        return;
    }
    let clamped = next.clamp(MIN_ZOOM, MAX_ZOOM);
    let targets = {
        let Ok(mut st) = state.try_borrow_mut() else {
            return;
        };
        let Some(active) = st.tabs.get(st.active_index) else {
            return;
        };
        let tab_private = active.private || st.window_private;
        let Some(active_wv) = active.view() else { return; };
        let url = active_wv
            .uri()
            .map(|u| u.to_string())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| active.url.clone());
        let host = host_from_url(&url);
        let mut targets = vec![active_wv];
        if let Some(host_str) = host.as_deref() {
            if tab_private {
                set_private_zoom(&mut st.private_zoom, host_str, clamped);
            } else {
                let _ = st.history.set_site_zoom(host_str, clamped);
            }
            for (idx, tab) in st.tabs.iter().enumerate() {
                if idx == st.active_index || (tab.private || st.window_private) != tab_private {
                    continue;
                }
                let Some(view) = tab.view() else { continue; };
                let tab_url = view
                    .uri()
                    .map(|u| u.to_string())
                    .filter(|u| !u.is_empty())
                    .unwrap_or_else(|| tab.url.clone());
                if host_from_url(&tab_url).as_deref() == Some(host_str) {
                    targets.push(view);
                }
            }
        }
        set_status(&st, &format!("Zoom {}%", (clamped * 100.0).round() as i64));
        targets
    };
    for wv in targets {
        if (wv.zoom_level() - clamped).abs() > ZOOM_EPSILON {
            wv.set_zoom_level(clamped);
        }
    }
}

fn clear_browsing_data_on_exit(
    app: &Application,
    history: &HistoryStore,
    paths: &browser_core::XdgPaths,
    session_coord: &SessionCoordinator,
    quit_after: bool,
) {
    let (sessions, _db_errors, _failed_dirs) =
        clear_all_persistent_sync(history, paths, session_coord);
    clear_website_data_async(
        app,
        sessions,
        webkit6::WebsiteDataTypes::ALL,
        quit_after,
        None,
    );
}

fn clear_all_persistent_sync(
    history: &HistoryStore,
    paths: &browser_core::XdgPaths,
    session_coord: &SessionCoordinator,
) -> (Vec<NetworkSession>, Vec<&'static str>, usize) {
    let mut db_errors = Vec::new();
    if let Err(err) = history.clear_history() {
        eprintln!("[privacy warning] failed to clear history: {err}");
        db_errors.push("history");
    }
    if let Err(err) = history.clear_session() {
        eprintln!("[privacy warning] failed to clear session: {err}");
        db_errors.push("session");
    }
    if let Err(err) = history.clear_site_data_records() {
        eprintln!("[privacy warning] failed to clear site data records: {err}");
        db_errors.push("site data");
    }
    sync_shield_disabled_file(history, &paths.shield_disabled_file);
    let (opened, sessions) = session_coord.all_session_entries();
    let failed_dirs = clear_unopened_container_dirs(paths, &opened, true, true);
    (sessions, db_errors, failed_dirs)
}

/// Removes unopened container directories for each enabled root (`data_dir`, `cache_dir`)
/// and returns the count of unique unopened container IDs that failed to delete.
/// When both flags are false, deletes nothing and returns the count of unopened container IDs
/// remaining under `data_dir/containers`.
fn clear_unopened_container_dirs(
    paths: &browser_core::XdgPaths,
    opened: &HashSet<ContainerId>,
    clear_data: bool,
    clear_cache: bool,
) -> usize {
    let mut skipped = HashSet::new();
    let count_only = !clear_data && !clear_cache;
    let roots = [
        (paths.data_dir.join("containers"), clear_data, true),
        (paths.cache_dir.join("containers"), clear_cache, false),
    ];
    for (root, should_remove, is_data_root) in roots {
        if !should_remove && !(count_only && is_data_root) {
            continue;
        }
        if !fs::symlink_metadata(&root).is_ok_and(|meta| meta.is_dir()) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() || ft.is_symlink() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let Ok(cid) = ContainerId::new(&name) else {
                continue;
            };
            if opened.contains(&cid) {
                continue;
            }
            if should_remove {
                if let Err(err) = fs::remove_dir_all(entry.path()) {
                    eprintln!(
                        "[privacy warning] failed to remove unopened container dir {}: {err}",
                        entry.path().display()
                    );
                    skipped.insert(cid);
                }
            } else {
                skipped.insert(cid);
            }
        }
    }
    skipped.len()
}

fn unopened_containers_note(count: usize, noun_suffix: &str) -> String {
    let label = if count == 1 { "container" } else { "containers" };
    format!("{count} unopened {label} {noun_suffix}")
}

fn format_clear_status(
    what: &str,
    cleared: usize,
    failed: usize,
    total: usize,
    notes: &[String],
    has_failure: bool,
) -> String {
    let mut details = Vec::new();
    let session_incomplete = failed > 0 || cleared < total;
    if total == 0 {
        details.push("no active sessions".to_string());
    } else if session_incomplete {
        let timed_out = total.saturating_sub(cleared + failed);
        details.push(format!("{cleared}/{total} sessions cleared"));
        if failed > 0 {
            details.push(format!("{failed} failed"));
        }
        if timed_out > 0 {
            details.push(format!("{timed_out} timed out"));
        }
    }
    details.extend(notes.iter().cloned());
    let prefix = if has_failure || session_incomplete {
        format!("Clear {what} incomplete")
    } else {
        format!("Cleared {what}")
    };
    if details.is_empty() {
        prefix
    } else {
        format!("{prefix} ({})", details.join("; "))
    }
}

fn make_clear_status_callback(
    state: &Rc<RefCell<BrowserState>>,
    what: &'static str,
    notes: Vec<String>,
    has_failure: bool,
) -> ClearDoneCallback {
    let weak = Rc::downgrade(state);
    Box::new(move |cleared, failed, total| {
        if let Some(state) = weak.upgrade()
            && let Ok(st) = state.try_borrow()
        {
            let msg = format_clear_status(what, cleared, failed, total, &notes, has_failure);
            set_status(&st, &msg);
        }
    })
}

fn disable_live_js_permissions(state: &Rc<RefCell<BrowserState>>, private_only: bool) {
    let webviews: Vec<WebView> = {
        let st = state.borrow();
        if st.runtime.options().js_enabled {
            return;
        }
        st.tabs
            .iter()
            .filter(|tab| (tab.private || st.window_private) == private_only)
            .filter_map(Tab::view)
            .collect()
    };
    for wv in webviews {
        if let Some(settings) = WebViewExt::settings(&wv) {
            set_js_enabled_on_settings(&settings, false);
        }
    }
}

fn reset_live_zoom(state: &Rc<RefCell<BrowserState>>, private_only: bool) {
    let webviews: Vec<WebView> = {
        let st = state.borrow();
        st.tabs
            .iter()
            .filter(|tab| (tab.private || st.window_private) == private_only)
            .filter_map(Tab::view)
            .collect()
    };
    for wv in webviews {
        if (wv.zoom_level() - 1.0).abs() > ZOOM_EPSILON {
            wv.set_zoom_level(1.0);
        }
    }
}

fn handle_import_firefox(state: &Rc<RefCell<BrowserState>>, explicit_path: Option<String>) {
    {
        let st = state.borrow();
        if active_tab_is_private(&st) {
            set_status(&st, "Cannot import into persistent storage from a private tab");
            return;
        }
        set_status(&st, "Importing Firefox bookmarks and history...");
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = resolve_firefox_places_path(explicit_path.as_deref())
            .and_then(|path| read_firefox_places(&path));
        let _ = tx.send(result);
    });
    let weak = Rc::downgrade(state);
    glib::timeout_add_local(Duration::from_millis(25), move || {
        let res = match rx.try_recv() {
            Ok(res) => res,
            Err(TryRecvError::Empty) => return glib::ControlFlow::Continue,
            Err(TryRecvError::Disconnected) => {
                if let Some(state) = weak.upgrade()
                    && let Ok(st) = state.try_borrow()
                {
                    set_status(&st, "Firefox import cancelled unexpectedly");
                }
                return glib::ControlFlow::Break;
            }
        };
        let Some(state) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        match res {
            Ok(data) => {
                let outcome = {
                    let mut st = state.borrow_mut();
                    let result = st.history.import_firefox_data(&data);
                    if let Ok((bm, hist)) = result {
                        if bm > 0 || hist > 0 {
                            command_menu::invalidate_pages(&mut st);
                        }
                        set_status(
                            &st,
                            &format!("Imported {bm} bookmarks and {hist} history entries from Firefox"),
                        );
                        true
                    } else if let Err(err) = result {
                        set_status(&st, &format!("Firefox import failed: {err}"));
                        false
                    } else {
                        false
                    }
                };
                if outcome {
                    refresh_sidebar_if_open(&state);
                }
            }
            Err(err) => {
                if let Ok(st) = state.try_borrow() {
                    set_status(&st, &format!("Firefox import failed: {err}"));
                }
            }
        }
        glib::ControlFlow::Break
    });
}

fn restore_tabs_lazily(
    state: &Rc<RefCell<BrowserState>>,
    saved_tabs: Vec<SessionTab>,
    private: bool,
) {
    let active_restore = saved_tabs.iter().position(|t| t.active).unwrap_or(0);
    let offset = state.borrow().tabs.len();
    state.borrow_mut().restoring_session = true;
    for (idx, tab) in saved_tabs.into_iter().enumerate() {
        let navigation_for =
            |target_url: &str, back: Vec<String>, forward: Vec<String>, scroll_y: i32| {
                if session_url(target_url) {
                    let clean = |entries: Vec<String>| {
                        entries
                            .into_iter()
                            .filter(|u| session_url(u))
                            .take(50)
                            .collect()
                    };
                    Navigation {
                        current: target_url.to_owned(),
                        restored: !back.is_empty() || !forward.is_empty(),
                        back: clean(back),
                        forward: clean(forward),
                        scroll_y,
                        restore_y: (scroll_y > 0).then_some(scroll_y),
                        pending: None,
                        skip_next_jump: false,
                    }
                } else {
                    Navigation::default()
                }
            };
        if idx == active_restore {
            let url = (!tab.url.trim().is_empty()).then_some(tab.url);
            add_tab(state, url, Some(tab.container), private);
            if let Some(restored) = state.borrow_mut().tabs.last_mut() {
                restored.pinned = tab.pinned;
                restored.navigation =
                    navigation_for(&restored.url, tab.back, tab.forward, tab.scroll_y);
            }
        } else {
            let mut st = state.borrow_mut();
            let tab_id = st.next_tab_id;
            st.next_tab_id += 1;
            let opts = st.runtime.options();
            let raw_target = if tab.url.trim().is_empty() {
                opts.home_url.clone()
            } else {
                tab.url
            };
            let candidate =
                sanitize_navigation_url(&raw_target, opts.strip_tracking, opts.https_only);
            let target_url = if should_block_navigation(&candidate) {
                "about:blank".to_string()
            } else {
                candidate
            };
            let title = if tab.title.trim().is_empty() {
                target_url.clone()
            } else {
                tab.title
            };
            let navigation = navigation_for(&target_url, tab.back, tab.forward, tab.scroll_y);
            let tab_private = private || st.window_private;
            st.tabs.push(Tab {
                navigation,
                local_marks: BTreeMap::new(),
                pinned: tab.pinned,
                id: tab_id,
                container: tab.container,
                private: tab_private,
                page: None,
                background_since: Some(Instant::now()),
                muted: false,
                title,
                url: target_url,
            });
        }
    }
    {
        let mut st = state.borrow_mut();
        st.restoring_session = false;
        if offset + active_restore < st.tabs.len() {
            st.active_index = offset + active_restore;
        }
        rebuild_tab_strip(state, &st);
        sync_active_tab_ui(&mut st);
    }
    focus_active_webview(state);
}

fn handle_session_action(state: &Rc<RefCell<BrowserState>>, action: SessionAction) {
    if state.borrow().window_private {
        set_status(&state.borrow(), "Named sessions are disabled in private windows");
        return;
    }
    match action {
        SessionAction::Save(name) => {
            let (history, tabs) = {
                let st = state.borrow();
                (Rc::clone(&st.history), collect_session_tabs(&st))
            };
            if tabs.is_empty() {
                set_status(&state.borrow(), "No normal tabs to save");
                return;
            }
            let count = tabs.len();
            match history.save_named_session(&name, &tabs) {
                Ok(()) => set_status(
                    &state.borrow(),
                    &format!("Saved session '{name}' ({count} tab(s))"),
                ),
                Err(err) => set_status(&state.borrow(), &format!("Session save failed: {err}")),
            }
        }
        SessionAction::List => {
            let res = state.borrow().history.list_named_sessions();
            match res {
                Ok(list) if list.is_empty() => set_status(&state.borrow(), "No saved sessions"),
                Ok(list) => {
                    let summary = list
                        .into_iter()
                        .map(|(name, n)| format!("{name} ({n})"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    set_status(&state.borrow(), &format!("Sessions: {summary}"));
                }
                Err(err) => set_status(&state.borrow(), &format!("Session list failed: {err}")),
            }
        }
        SessionAction::Delete(name) => {
            let res = state.borrow().history.delete_named_session(&name);
            match res {
                Ok(true) => set_status(&state.borrow(), &format!("Deleted session '{name}'")),
                Ok(false) => set_status(&state.borrow(), &format!("No session named '{name}'")),
                Err(err) => set_status(&state.borrow(), &format!("Session delete failed: {err}")),
            }
        }
        SessionAction::Load(name) => {
            let saved = match state.borrow().history.load_named_session(&name) {
                Ok(tabs) if tabs.is_empty() => {
                    set_status(&state.borrow(), &format!("No session named '{name}'"));
                    return;
                }
                Ok(tabs) => tabs,
                Err(err) => {
                    set_status(&state.borrow(), &format!("Session load failed: {err}"));
                    return;
                }
            };
            // Remove existing normal tabs while keeping open private tabs untouched.
            let (stack, removed_items) = {
                let mut st = state.borrow_mut();
                let mut kept = Vec::new();
                let mut removed = Vec::new();
                for tab in std::mem::take(&mut st.tabs) {
                    if tab.private {
                        kept.push(tab);
                    } else {
                        let insp = st.inspector_open.remove(&tab.id);
                        st.redirect_rewrites.remove(&tab.id);
                        st.popup_counts.remove(&tab.id);
                        if st.popup_tabs.remove(&tab.id) {
                            st.global_popups = st.global_popups.saturating_sub(1);
                        }
                        removed.push((tab.page, insp));
                    }
                }
                st.tabs = kept;
                st.active_index = 0;
                st.jumplist.clear();
                st.previous_mark = None;
                (st.stack.clone(), removed)
            };
            for (page, insp) in removed_items {
                if let Some(page) = page {
                    if let Some(handler_id) = insp {
                        if let Some(inspector) = page.view.inspector() {
                            inspector.disconnect(handler_id);
                            inspector.close();
                        }
                        if let Some(settings) = WebViewExt::settings(&page.view) {
                            settings.set_enable_developer_extras(false);
                        }
                    }
                    stack.remove(&page.view);
                }
            }
            let count = saved.len();
            restore_tabs_lazily(state, saved, false);
            persist_session(state);
            set_status(
                &state.borrow(),
                &format!("Loaded session '{name}' ({count} tab(s))"),
            );
        }
    }
}

fn handle_clear_data(state: &Rc<RefCell<BrowserState>>, target: ClearTarget) {
    let (app, window_private, ephemeral_session) = {
        let st = state.borrow();
        (
            st.app.clone(),
            st.window_private,
            st.ephemeral_session.clone(),
        )
    };

    if window_private {
        match target {
            ClearTarget::History => {
                set_status(&state.borrow(), "Private window has no persistent history");
            }
            ClearTarget::Session => {
                set_status(&state.borrow(), "Private window has no persistent session");
            }
            ClearTarget::Cookies | ClearTarget::Cache | ClearTarget::All => {
                let (data_types, what) = match target {
                    ClearTarget::Cookies => (webkit6::WebsiteDataTypes::COOKIES, "private cookies"),
                    ClearTarget::Cache => (
                        webkit6::WebsiteDataTypes::DISK_CACHE
                            | webkit6::WebsiteDataTypes::MEMORY_CACHE,
                        "private cache",
                    ),
                    ClearTarget::All => {
                        {
                            let mut st = state.borrow_mut();
                            st.private_permissions.clear();
                            st.private_zoom.clear();
                            st.private_command_history.clear();
                            st.private_marks.clear();
                            st.private_previous_mark = None;
                            st.private_jumplist.clear();
                            for tab in &mut st.tabs {
                                tab.local_marks.clear();
                            }
                            st.last_blocked_permission = None;
                        }
                        disable_live_js_permissions(state, true);
                        reset_live_zoom(state, true);
                        (webkit6::WebsiteDataTypes::ALL, "private browsing data")
                    }
                    ClearTarget::History | ClearTarget::Session => unreachable!(),
                };
                let Some(ephemeral) = ephemeral_session else {
                    let msg = if target == ClearTarget::All {
                        "Cleared private permissions and zoom (no active private session)"
                    } else {
                        "No active private session to clear"
                    };
                    set_status(&state.borrow(), msg);
                    return;
                };
                set_status(&state.borrow(), &format!("Clearing {what}..."));
                clear_website_data_async(
                    &app,
                    vec![ephemeral],
                    data_types,
                    false,
                    Some(make_clear_status_callback(state, what, Vec::new(), false)),
                );
            }
        }
        return;
    }

    let (history, paths, session_coord) = {
        let st = state.borrow();
        (
            Rc::clone(&st.history),
            st.runtime.paths(),
            Rc::clone(&st.session_coord),
        )
    };
    if matches!(target, ClearTarget::History | ClearTarget::Session | ClearTarget::All) {
        let active_has_private = ephemeral_session.is_some();
        for (_, window) in session_coord.windows.borrow().iter() {
            if let Some(window) = window.upgrade() {
                let mut st = window.borrow_mut();
                if target != ClearTarget::Session {
                    command_menu::invalidate_pages(&mut st);
                    st.jumplist.clear();
                }
                if target == ClearTarget::All {
                    if !active_has_private && st.ephemeral_session.is_none() {
                        st.last_blocked_permission = None;
                    }
                    st.previous_mark = None;
                    for tab in &mut st.tabs {
                        if !tab.private {
                            tab.local_marks.clear();
                        }
                    }
                }
                st.closed_tabs.clear();
                if target != ClearTarget::Session {
                    for tab in &mut st.tabs {
                        if !tab.private {
                            tab.navigation = Navigation::default();
                        }
                    }
                }
            }
        }
    }
    let has_private_tabs = ephemeral_session.is_some();
    match target {
        ClearTarget::History => match history.clear_history() {
            Ok(()) => {
                set_status(&state.borrow(), "Cleared browsing history");
                refresh_sidebar_if_open(state);
            }
            Err(err) => {
                set_status(&state.borrow(), &format!("History clear failed: {err}"));
            }
        },
        ClearTarget::Session => match history.clear_session() {
            Ok(()) => set_status(&state.borrow(), "Cleared saved session"),
            Err(err) => set_status(&state.borrow(), &format!("Session clear failed: {err}")),
        },
        ClearTarget::Cookies => {
            let (opened, sessions) = session_coord.all_session_entries();
            let unopened = clear_unopened_container_dirs(&paths, &opened, false, false);
            let mut notes = Vec::new();
            if unopened > 0 {
                notes.push(unopened_containers_note(unopened, "untouched"));
            }
            if has_private_tabs {
                notes.push("private tabs untouched".to_string());
            }
            set_status(&state.borrow(), "Clearing cookies...");
            clear_website_data_async(
                &app,
                sessions,
                webkit6::WebsiteDataTypes::COOKIES,
                false,
                Some(make_clear_status_callback(state, "cookies", notes, false)),
            );
        }
        ClearTarget::Cache => {
            let (opened, sessions) = session_coord.all_session_entries();
            let failed_dirs = clear_unopened_container_dirs(&paths, &opened, false, true);
            let mut notes = Vec::new();
            let has_failure = failed_dirs > 0;
            if has_failure {
                let label = if failed_dirs == 1 {
                    "container cache"
                } else {
                    "container caches"
                };
                notes.push(format!("{failed_dirs} unopened {label} failed to clear"));
            }
            if has_private_tabs {
                notes.push("private tabs untouched".to_string());
            }
            set_status(&state.borrow(), "Clearing cache...");
            clear_website_data_async(
                &app,
                sessions,
                webkit6::WebsiteDataTypes::DISK_CACHE | webkit6::WebsiteDataTypes::MEMORY_CACHE,
                false,
                Some(make_clear_status_callback(state, "cache", notes, has_failure)),
            );
        }
        ClearTarget::All => {
            let (sessions, db_errors, failed_dirs) =
                clear_all_persistent_sync(&history, &paths, &session_coord);
            sync_all_shields(state);
            disable_live_js_permissions(state, false);
            reset_live_zoom(state, false);
            refresh_sidebar_if_open(state);
            let mut notes = Vec::new();
            let has_failure = !db_errors.is_empty() || failed_dirs > 0;
            if !db_errors.is_empty() {
                notes.push(format!("DB clear failed: {}", db_errors.join(", ")));
            }
            if failed_dirs > 0 {
                notes.push(unopened_containers_note(failed_dirs, "failed to clear"));
            }
            if has_private_tabs {
                notes.push("private tabs untouched".to_string());
            }
            set_status(&state.borrow(), "Clearing browsing data...");
            clear_website_data_async(
                &app,
                sessions,
                webkit6::WebsiteDataTypes::ALL,
                false,
                Some(make_clear_status_callback(
                    state,
                    "browsing data",
                    notes,
                    has_failure,
                )),
            );
        }
    }
}

fn session_for(
    st: &mut BrowserState,
    container: &ContainerId,
    private: bool,
) -> (NetworkSession, bool) {
    let opts = st.runtime.options();
    if private {
        if let Some(existing) = st.ephemeral_session.as_ref() {
            return (existing.clone(), false);
        }
        let session = NetworkSession::new_ephemeral();
        configure_network_session(&session, &opts);
        st.ephemeral_session = Some(session.clone());
        return (session, true);
    }
    if let Some(existing) = st.sessions.get(container) {
        return (existing.clone(), false);
    }
    let paths = st.runtime.paths();
    let dirs = paths.container_dirs(container);
    let _ = ensure_private_dir(&paths.data_dir);
    let _ = ensure_private_dir(&paths.cache_dir);
    if let Some(parent) = dirs.data_dir.parent() {
        let _ = ensure_private_dir(parent);
    }
    if let Some(parent) = dirs.cache_dir.parent() {
        let _ = ensure_private_dir(parent);
    }
    let _ = ensure_private_dir(&dirs.data_dir);
    let _ = ensure_private_dir(&dirs.cache_dir);
    let data = dirs.data_dir.to_string_lossy().into_owned();
    let cache = dirs.cache_dir.to_string_lossy().into_owned();
    let session = NetworkSession::new(Some(&data), Some(&cache));
    configure_network_session(&session, &opts);
    st.session_coord
        .register_session(container.clone(), session.clone());
    st.sessions.insert(container.clone(), session.clone());
    (session, true)
}

impl LivePage {
    fn new(view: &WebView, ucm: UserContentManager, applied_shield: (bool, u64)) -> Self {
        Self {
            view: view.clone(),
            ucm,
            applied_shield,
            non_get: false,
            checking: Cell::new(false),
            waking: false,
        }
    }
}

fn create_page(
    st: &mut BrowserState,
    id: u64,
    container: &ContainerId,
    private: bool,
    url: &str,
) -> LivePage {
    let (session, is_new) = session_for(st, container, private);
    if is_new {
        st.downloads.hook_session(&session, private, (!private).then(|| container.clone()));
    }
    let opts = st.runtime.options();
    let ucm = UserContentManager::new();
    let view = WebView::builder().network_session(&session).user_content_manager(&ucm).build();
    view.set_background_color(&gtk4::gdk::RGBA::new(0.0, 0.0, 0.0, 1.0));
    let js = js_enabled_for_url(&opts, &st.history, &st.private_permissions, private, url);
    configure_webview_settings(&view, &opts, js, false);
    let zoom = zoom_for_url(&st.history, &st.private_zoom, private, url);
    if (view.zoom_level() - zoom).abs() > ZOOM_EPSILON {
        view.set_zoom_level(zoom);
    }
    let enabled = shield_enabled_for_url(&st.runtime, &st.history, url);
    st.filters.apply_to_ucm(&ucm, enabled);
    st.stack.add_named(&view, Some(&format!("tab-{id}")));
    LivePage::new(&view, ucm, (enabled, st.filters.generation()))
}

fn add_tab(
    state: &Rc<RefCell<BrowserState>>,
    url: Option<String>,
    container: Option<ContainerId>,
    private: bool,
) {
    add_tab_with_options(state, url, container, private, true, None);
}

fn add_tab_with_options(
    state: &Rc<RefCell<BrowserState>>,
    url: Option<String>,
    container: Option<ContainerId>,
    private: bool,
    focus: bool,
    popup_opener: Option<u64>,
) {
    if focus {
        clear_link_find_if_active(state);
    }
    let (tab_id, web_view, target_url) = {
        let mut st = state.borrow_mut();
        if let Some(opener_id) = popup_opener {
            let per_tab = st.popup_counts.get(&opener_id).copied().unwrap_or(0);
            if per_tab >= MAX_POPUPS_PER_TAB || st.global_popups >= MAX_POPUPS_GLOBAL {
                set_status(&st, "Blocked excessive popup");
                return;
            }
            st.popup_counts.insert(opener_id, per_tab.saturating_add(1));
        }
        let tab_id = st.next_tab_id;
        st.next_tab_id += 1;
        if popup_opener.is_some() {
            st.global_popups = st.global_popups.saturating_add(1);
            st.popup_tabs.insert(tab_id);
        }
        let tab_private = private || st.window_private;
        let cid = container.unwrap_or_else(|| st.active_container.clone());
        let opts = st.runtime.options();
        let raw_target = url.unwrap_or_else(|| opts.home_url.clone());
        let candidate_target = sanitize_navigation_url(&raw_target, opts.strip_tracking, opts.https_only);
        let blocked_target = should_block_navigation(&candidate_target);
        let target_url = if blocked_target {
            "about:blank".to_string()
        } else {
            candidate_target
        };
        let page = create_page(&mut st, tab_id, &cid, tab_private, &target_url);
        let web_view = page.view.clone();
        st.tabs.push(Tab {
            navigation: Navigation::default(),
            local_marks: BTreeMap::new(),
            pinned: false,
            id: tab_id,
            container: cid,
            private: tab_private,
            page: Some(page),
            background_since: None,
            muted: false,
            title: "New Tab".to_string(),
            url: target_url.clone(),
        });
        if focus {
            let idx = st.tabs.len() - 1;
            st.active_index = idx;
        }
        rebuild_tab_strip(state, &st);
        sync_active_tab_ui(&mut st);
        if blocked_target {
            set_status(
                &st,
                &format!(
                    "Blocked navigation to unsafe scheme: {}",
                    sanitize_display_text(&raw_target)
                ),
            );
        } else if popup_opener.is_some() && !focus {
            set_status(&st, "Opened popup in background (no user gesture)");
        }
        (tab_id, web_view, target_url)
    };

    wire_tab_signals(state, tab_id, &web_view);
    web_view.load_uri(&target_url);
    if focus {
        let stack = state.borrow().stack.clone();
        stack.set_visible_child_name(&format!("tab-{tab_id}"));
        focus_active_webview(state);
    }
    refresh_sidebar_if_open(state);
    persist_session(state);
}

fn wire_tab_signals(state: &Rc<RefCell<BrowserState>>, tab_id: u64, web_view: &WebView) {
    if let Some(ucm) = web_view.user_content_manager()
        && ucm.register_script_message_handler("scrollPosition", Some(ISOLATED_JS_WORLD))
    {
        let weak = Rc::downgrade(state);
        ucm.connect_script_message_received(Some("scrollPosition"), move |_, value| {
            let Some(state) = weak.upgrade() else { return; };
            let Ok(mut st) = state.try_borrow_mut() else { return; };
            if let Some(tab) = st.tabs.iter_mut().find(|t| t.id == tab_id && !t.private) {
                tab.navigation.scroll_y = value.to_int32().max(0);
            }
        });
        ucm.add_script(&webkit6::UserScript::for_world(
            r#"(() => {
              window.__vimBrowserEdited = false;
              window.addEventListener("input", () => { window.__vimBrowserEdited = true; },
                  {capture: true, once: true});
              let timer;
              window.addEventListener("scroll", () => {
                if (!timer) timer = setTimeout(() => {
                  timer = null;
                  window.webkit.messageHandlers.scrollPosition.postMessage(Math.round(window.scrollY));
                }, 100);
              }, {passive:true});
            })();"#,
            webkit6::UserContentInjectedFrames::TopFrame, webkit6::UserScriptInjectionTime::Start,
            ISOLATED_JS_WORLD, &[], &[],
        ));
    }
    let weak = Rc::downgrade(state);
    web_view.connect_load_failed(move |_, _, _, _| {
        if let Some(state) = weak.upgrade()
            && let Ok(mut st) = state.try_borrow_mut()
            && let Some(tab) = st.tabs.iter_mut().find(|t| t.id == tab_id)
        {
            tab.navigation.pending = None;
            tab.navigation.restore_y = None;
        }
        false
    });
    let weak = Rc::downgrade(state);
    web_view.connect_is_playing_audio_notify(move |_| {
        if let Some(state) = weak.upgrade() && let Ok(st) = state.try_borrow() {
            rebuild_tab_strip(&state, &st);
        }
    });
    if let Some(ucm) = web_view.user_content_manager()
        && ucm.register_script_message_handler("suggestPassword", Some(ISOLATED_JS_WORLD))
    {
        let weak = Rc::downgrade(state);
        ucm.connect_script_message_received(Some("suggestPassword"), move |_, _| {
            let Some(state) = weak.upgrade() else {
                return;
            };
            let Ok(st) = state.try_borrow() else {
                return;
            };
            if let Some(tab) = st.tabs.get(st.active_index)
                && tab.id == tab_id
                && is_secure_for_autofill(&tab.url)
            {
                set_status(&st, "Strong password available. Press Esc then :pw gen");
            }
        });
        ucm.add_script(&webkit6::UserScript::for_world(
            r#"document.addEventListener("focusin", event => {
                if (event.isTrusted && event.target.matches('input[type=password][autocomplete~="new-password" i]'))
                    window.webkit.messageHandlers.suggestPassword.postMessage(true);
            }, true);"#,
            webkit6::UserContentInjectedFrames::TopFrame, webkit6::UserScriptInjectionTime::Start,
            ISOLATED_JS_WORLD, &[], &[],
        ));
    }
    {
        let weak = Rc::downgrade(state);
        web_view.connect_uri_notify(move |wv| {
            let Some(state) = weak.upgrade() else {
                return;
            };
            let uri = wv.uri().map(|u| u.to_string()).unwrap_or_default();
            let shield_target = {
                let Ok(mut st) = state.try_borrow_mut() else {
                    return;
                };
                let opts = st.runtime.options();
                let is_private = st.window_private
                    || st
                        .tabs
                        .iter()
                        .find(|t| t.id == tab_id)
                        .is_some_and(|t| t.private);
                if let Some(settings) = WebViewExt::settings(wv) {
                    let js_allowed = js_enabled_for_url(
                        &opts,
                        &st.history,
                        &st.private_permissions,
                        is_private,
                        &uri,
                    );
                    set_js_enabled_on_settings(&settings, js_allowed);
                }
                let enabled = shield_enabled_for_url(&st.runtime, &st.history, &uri);
                let filter_gen = st.filters.generation();
                let filters = Rc::clone(&st.filters);
                let mut ucm = None;
                let mut tab_title = String::new();
                if let Some(tab) = st.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.url = uri.clone();
                    tab_title = tab.title.clone();
                    ucm = tab.update_shield(enabled, filter_gen);
                }
                if is_active_tab(&st, tab_id) {
                    set_status_buffer(&st, &tab_title, &uri);
                    sync_shield_pill(&st);
                    sync_runtime_tab(&st);
                }
                rebuild_tab_strip(&state, &st);
                ucm.map(|manager| (filters, manager, enabled))
            };
            if let Some((filters, ucm, enabled)) = shield_target {
                filters.apply_to_ucm(&ucm, enabled);
            }
        });
    }
    {
        let weak = Rc::downgrade(state);
        web_view.connect_title_notify(move |wv| {
            let Some(state) = weak.upgrade() else {
                return;
            };
            let title = wv
                .title()
                .map(|t| t.to_string())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "New Tab".to_string());
            let st_ref = Rc::clone(&state);
            let Ok(mut st) = state.try_borrow_mut() else {
                return;
            };
            let active = is_active_tab(&st, tab_id);
            let mut tab_url = String::new();
            if let Some(tab) = st.tabs.iter_mut().find(|t| t.id == tab_id) {
                tab.title = title.clone();
                tab_url = tab.url.clone();
            }
            rebuild_tab_strip(&st_ref, &st);
            if active {
                set_status_buffer(&st, &title, &tab_url);
                sync_runtime_tab(&st);
            }
        });
    }
    {
        let weak = Rc::downgrade(state);
        web_view.connect_load_changed(move |wv, event| {
            let Some(state) = weak.upgrade() else {
                return;
            };
            if event == LoadEvent::Started {
                let uri = wv.uri().map(|u| u.to_string()).unwrap_or_default();
                let (should_cancel_hints, shield_target) = {
                    let Ok(mut st) = state.try_borrow_mut() else {
                        return;
                    };
                    let active = is_active_tab(&st, tab_id);
                    if active {
                        invalidate_password_lookup(&mut st);
                    }
                    let cancel_hints = (st.mode == Mode::Hint || st.hints_dirty) && active;
                    if active && st.find_links_only {
                        reset_link_find_state(&mut st);
                    }
                    let enabled = shield_enabled_for_url(&st.runtime, &st.history, &uri);
                    let filter_gen = st.filters.generation();
                    let filters = Rc::clone(&st.filters);
                    let ucm = st.tabs.iter_mut().find(|t| t.id == tab_id).and_then(|tab| {
                        if tab.background_since.is_some() {
                            tab.background_since = Some(Instant::now());
                        }
                        if !uri.is_empty() {
                            tab.url = uri.clone();
                        }
                        tab.update_shield(enabled, filter_gen)
                    });
                    let shield = ucm.map(|manager| (filters, manager, enabled));
                    (cancel_hints, shield)
                };
                if should_cancel_hints {
                    cancel_hints_if_active(&state);
                }
                if let Some((filters, ucm, enabled)) = shield_target {
                    filters.apply_to_ucm(&ucm, enabled);
                }
                return;
            }
            if event == LoadEvent::Committed {
                let uri = wv.uri().map(|u| u.to_string()).unwrap_or_default();
                {
                    let mut st = state.borrow_mut();
                    let recorded = st
                        .tabs
                        .iter_mut()
                        .find(|t| t.id == tab_id)
                        .and_then(|tab| tab.navigation.commit(&uri));
                    if let Some((prev_url, prev_y)) = recorded {
                        jumplist::record_for_tab(&mut st, tab_id, prev_url, prev_y);
                    }
                }
                apply_zoom_for_tab(&state, tab_id, &uri);
                return;
            }
            if event != LoadEvent::Finished {
                return;
            }
            let uri = wv.uri().map(|u| u.to_string()).unwrap_or_default();
            let title = wv.title().map(|t| t.to_string()).unwrap_or_default();
            let (rt, history, private, scroll, resumed) = {
                let Ok(mut st) = state.try_borrow_mut() else { return; };
                let Some(tab) = st.tabs.iter_mut().find(|t| t.id == tab_id) else { return; };
                let Some(page) = tab.page.as_mut().filter(|page| page.view == *wv) else { return; };
                let scroll = tab.navigation.restore_y.take();
                if let Some(y) = scroll {
                    tab.navigation.scroll_y = y;
                }
                let resumed = std::mem::take(&mut page.waking) && scroll.is_some();
                let private = tab.private;
                tab.url = uri.clone();
                if !title.is_empty() {
                    tab.title = title.clone();
                }
                if is_active_tab(&st, tab_id) {
                    sync_runtime_tab(&st);
                }
                (Rc::clone(&st.runtime), Rc::clone(&st.history), private, scroll, resumed)
            };
            if let Some(y) = scroll {
                eval_isolated_js(wv, &format!("window.scrollTo(0, {y})"), |_| {});
            }
            if !private && !resumed && !uri.is_empty() && uri != "about:blank" {
                let _ = history.record_visit(&uri, &title);
            }
            refresh_sidebar_if_open(&state);
            persist_session(&state);
            let effects = rt.fire_autocmd("page_load", &uri, Some(tab_id));
            drain_effects(&state, effects);
        });
    }
    {
        let weak = Rc::downgrade(state);
        web_view.connect_create(move |parent_wv, nav_action| {
            let state = weak.upgrade()?;
            let can_open = state.try_borrow().ok().is_some_and(|st| {
                let per_tab = st.popup_counts.get(&tab_id).copied().unwrap_or(0);
                per_tab < MAX_POPUPS_PER_TAB && st.global_popups < MAX_POPUPS_GLOBAL
            });
            if !can_open {
                if let Ok(st) = state.try_borrow() {
                    set_status(&st, "Blocked excessive popup");
                }
                return None;
            }
            let initial_uri = nav_action
                .request()
                .and_then(|req| req.uri())
                .map(|uri| uri.to_string())
                .unwrap_or_default();
            if !initial_uri.is_empty() && should_block_navigation(&initial_uri) {
                if let Ok(st) = state.try_borrow() {
                    set_status(
                        &st,
                        &format!(
                            "Blocked popup to unsafe scheme: {}",
                            sanitize_display_text(&initial_uri)
                        ),
                    );
                }
                return None;
            }
            let is_gesture = nav_action.is_user_gesture();
            let ucm = UserContentManager::new();
            let new_wv = WebView::builder()
                .related_view(parent_wv)
                .user_content_manager(&ucm)
                .build();
            new_wv.set_background_color(&gtk4::gdk::RGBA::new(0.0, 0.0, 0.0, 1.0));

            let registered = {
                let Ok(mut st) = state.try_borrow_mut() else {
                    return None;
                };
                let per_tab = st.popup_counts.get(&tab_id).copied().unwrap_or(0);
                if per_tab >= MAX_POPUPS_PER_TAB || st.global_popups >= MAX_POPUPS_GLOBAL {
                    set_status(&st, "Blocked excessive popup");
                    return None;
                }
                let (container, private) = st
                    .tabs
                    .iter()
                    .find(|t| t.id == tab_id)
                    .map(|t| (t.container.clone(), t.private))
                    .unwrap_or_else(|| (st.active_container.clone(), st.window_private));
                let new_tab_id = st.next_tab_id;
                st.next_tab_id += 1;
                st.popup_counts.insert(tab_id, per_tab.saturating_add(1));
                st.global_popups = st.global_popups.saturating_add(1);
                st.popup_tabs.insert(new_tab_id);
                let opts = st.runtime.options();
                let shield_enabled =
                    shield_enabled_for_url(&st.runtime, &st.history, &initial_uri);
                let filters = Rc::clone(&st.filters);
                let filter_gen = filters.generation();
                let stack = st.stack.clone();
                st.tabs.push(Tab {
                    navigation: Navigation::default(),
                    local_marks: BTreeMap::new(),
                    pinned: false,
                    id: new_tab_id,
                    container: container.clone(),
                    private,
                    page: Some(LivePage::new(&new_wv, ucm.clone(), (shield_enabled, filter_gen))),
                    background_since: None,
                    muted: false,
                    title: "New Tab".to_string(),
                    url: initial_uri.clone(),
                });
                if is_gesture {
                    st.active_index = st.tabs.len() - 1;
                    set_mode(&mut st, Mode::Normal);
                } else {
                    set_status(&st, "Opened popup in background (no user gesture)");
                }
                rebuild_tab_strip(&state, &st);
                sync_active_tab_ui(&mut st);
                let js_enabled = js_enabled_for_url(
                    &opts,
                    &st.history,
                    &st.private_permissions,
                    private,
                    &initial_uri,
                );
                let initial_zoom =
                    zoom_for_url(&st.history, &st.private_zoom, private, &initial_uri);
                (
                    new_tab_id,
                    opts,
                    filters,
                    shield_enabled,
                    js_enabled,
                    initial_zoom,
                    stack,
                )
            };

            if is_gesture {
                cancel_hints_if_active(&state);
                clear_link_find_if_active(&state);
            }
            let (new_tab_id, opts, filters, shield_enabled, js_enabled, initial_zoom, stack) =
                registered;
            configure_webview_settings(&new_wv, &opts, js_enabled, false);
            if (new_wv.zoom_level() - initial_zoom).abs() > ZOOM_EPSILON {
                new_wv.set_zoom_level(initial_zoom);
            }
            filters.apply_to_ucm(&ucm, shield_enabled);
            wire_tab_signals(&state, new_tab_id, &new_wv);
            let stack_name = format!("tab-{new_tab_id}");
            stack.add_named(&new_wv, Some(&stack_name));
            if is_gesture {
                stack.set_visible_child_name(&stack_name);
                new_wv.grab_focus();
            }
            persist_session(&state);
            Some(new_wv.upcast())
        });
    }
    {
        let weak = Rc::downgrade(state);
        web_view.connect_enter_fullscreen(move |_| {
            let Some(state) = weak.upgrade() else {
                return false;
            };
            if let Ok(mut st) = state.try_borrow_mut() {
                st.html5_fullscreen = true;
            }
            set_chrome_fullscreen(&state, true);
            false
        });
    }
    {
        let weak = Rc::downgrade(state);
        web_view.connect_leave_fullscreen(move |_| {
            let Some(state) = weak.upgrade() else {
                return false;
            };
            let win_fullscreen = if let Ok(mut st) = state.try_borrow_mut() {
                st.html5_fullscreen = false;
                st.window.is_fullscreen()
            } else {
                false
            };
            if !win_fullscreen {
                set_chrome_fullscreen(&state, false);
            }
            false
        });
    }
    {
        let weak = Rc::downgrade(state);
        web_view.connect_close(move |_| {
            if let Some(state) = weak.upgrade() {
                close_tab_by_id(&state, tab_id);
            }
        });
    }
    {
        let weak = Rc::downgrade(state);
        web_view.connect_permission_request(move |wv, req| {
            let Some(state) = weak.upgrade() else {
                req.deny();
                return true;
            };
            let Some(kind) = classify_permission_request(req) else {
                req.deny();
                return true;
            };
            let origin = permission_request_origin(wv, req);
            let allowed = origin.as_deref().is_some_and(|origin| {
                state.try_borrow().is_ok_and(|st| {
                    let is_private = st
                        .tabs
                        .iter()
                        .find(|t| t.id == tab_id)
                        .is_some_and(|t| t.private)
                        || st.window_private;
                    is_permission_granted(
                        &st.history,
                        &st.private_permissions,
                        is_private,
                        origin,
                        kind,
                    )
                })
            });
            if allowed {
                req.allow();
                return true;
            }
            req.deny();
            if let Ok(mut st) = state.try_borrow_mut() {
                if let Some(origin) = origin {
                    st.last_blocked_permission = Some((origin.clone(), kind));
                    set_status(&st, &format!("Blocked {kind} from {origin} (:perm allow)"));
                } else {
                    set_status(&st, &format!("Blocked {kind}"));
                }
            }
            true
        });
    }
    {
        let weak = Rc::downgrade(state);
        web_view.connect_query_permission_state(move |_wv, query| {
            let Some(state) = weak.upgrade() else {
                query.finish(PermissionState::Denied);
                return true;
            };
            let kind = query.name().and_then(|n| classify_permission_query_name(&n));
            let origin = query
                .security_origin()
                .and_then(|sec_origin| origin_from_url(&sec_origin.to_str()));
            let allowed = if let (Some(kind), Some(origin)) = (kind, origin.as_deref()) {
                state.try_borrow().is_ok_and(|st| {
                    let is_private = st
                        .tabs
                        .iter()
                        .find(|t| t.id == tab_id)
                        .is_some_and(|t| t.private)
                        || st.window_private;
                    is_permission_granted(
                        &st.history,
                        &st.private_permissions,
                        is_private,
                        origin,
                        kind,
                    )
                })
            } else {
                false
            };
            query.finish(if allowed {
                PermissionState::Granted
            } else {
                PermissionState::Denied
            });
            true
        });
    }
    {
        let weak = Rc::downgrade(state);
        web_view.connect_decide_policy(move |wv, decision, decision_type| {
            let Some(state) = weak.upgrade() else {
                decision.ignore();
                return true;
            };
            if !matches!(
                decision_type,
                PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction
            ) {
                return false;
            }
            let Ok(nav_decision) = decision.clone().downcast::<NavigationPolicyDecision>() else {
                decision.ignore();
                return true;
            };
            let Some(action) = nav_decision.navigation_action() else {
                decision.ignore();
                return true;
            };
            let Some(req) = action.request() else {
                decision.ignore();
                return true;
            };
            let Some(uri) = req.uri() else {
                decision.ignore();
                return true;
            };
            let uri_str = uri.to_string();
            let (rt, tab_container, tab_private) = match state.try_borrow() {
                Ok(st) => {
                    let tab = st.tabs.iter().find(|t| t.id == tab_id);
                    (
                        Some(Rc::clone(&st.runtime)),
                        tab.map(|t| t.container.clone()),
                        tab.is_some_and(|t| t.private) || st.window_private,
                    )
                }
                Err(_) => (None, None, true),
            };
            let Some(rt) = rt else {
                if should_block_navigation(&uri_str) {
                    decision.ignore();
                    return true;
                }
                return false;
            };
            let opts = rt.options();
            let sanitized = sanitize_for_runtime(&rt, &uri_str);
            let is_new_window = decision_type == PolicyDecisionType::NewWindowAction;
            let is_gesture = action.is_user_gesture();
            let has_frame_name = action.frame_name().is_some();
            let nav_type = action.navigation_type();
            let is_get = req
                .http_method()
                .is_some_and(|m| m.eq_ignore_ascii_case("GET"));
            let is_post = req
                .http_method()
                .is_some_and(|m| m.eq_ignore_ascii_case("POST"));
            let loop_detected = if sanitized != uri_str
                && let Ok(st) = state.try_borrow()
            {
                is_redirect_loop(&st.redirect_rewrites, tab_id, &uri_str, Instant::now())
            } else {
                false
            };
            let outcome = decide_policy_outcome(
                &uri_str,
                &sanitized,
                is_new_window,
                has_frame_name,
                nav_type,
                is_post,
                opts.https_only,
                loop_detected,
            );
            match outcome {
                PolicyDecisionOutcome::Allow => {
                    if !is_new_window
                        && let Ok(mut st) = state.try_borrow_mut()
                        && let Some(page) = st
                            .tabs
                            .iter_mut()
                            .find(|t| t.id == tab_id)
                            .and_then(|t| t.page.as_mut())
                    {
                        if !is_get {
                            page.non_get = true;
                        } else if !has_frame_name && nav_type == NavigationType::LinkClicked {
                            page.non_get = false;
                        }
                    }
                    false
                }
                PolicyDecisionOutcome::BlockUnsafeScheme => {
                    decision.ignore();
                    if let Ok(st) = state.try_borrow() {
                        set_status(
                            &st,
                            &format!(
                                "Blocked navigation to unsafe scheme: {}",
                                sanitize_display_text(&uri_str)
                            ),
                        );
                    }
                    true
                }
                PolicyDecisionOutcome::BlockPlaintextPost => {
                    decision.ignore();
                    if let Ok(st) = state.try_borrow() {
                        set_status(&st, "Blocked plaintext HTTP form submission");
                    }
                    true
                }
                PolicyDecisionOutcome::OpenSanitizedNewTab(target) => {
                    decision.ignore();
                    let state_ref = Rc::clone(&state);
                    glib::idle_add_local_once(move || {
                        add_tab_with_options(
                            &state_ref,
                            Some(target),
                            tab_container,
                            tab_private,
                            is_gesture,
                            Some(tab_id),
                        );
                    });
                    true
                }
                PolicyDecisionOutcome::BlockDowngradeLoop => {
                    decision.ignore();
                    if let Ok(st) = state.try_borrow() {
                        set_status(&st, "Blocked HTTPS downgrade redirect loop");
                    }
                    true
                }
                PolicyDecisionOutcome::Rewrite(target) => {
                    // Record incoming URL in an 8-entry ring so multi-hop bounces trigger BlockDowngradeLoop.
                    if let Ok(mut st) = state.try_borrow_mut() {
                        record_redirect_rewrite(
                            &mut st.redirect_rewrites,
                            tab_id,
                            uri_str.clone(),
                            Instant::now(),
                        );
                    }
                    decision.ignore();
                    wv.load_uri(&target);
                    true
                }
            }
        });
    }
    if let Some(fc) = web_view.find_controller() {
        {
            let weak = Rc::downgrade(state);
            fc.connect_counted_matches(move |_, count| {
                if let Some(state) = weak.upgrade()
                    && let Ok(st) = state.try_borrow()
                    && is_active_tab(&st, tab_id)
                    && !st.find_links_only
                {
                    let text = if count >= MAX_FIND_MATCHES {
                        format!(">{MAX_FIND_MATCHES}")
                    } else if count == 1 {
                        "1 match".to_string()
                    } else {
                        format!("{count} matches")
                    };
                    st.find_count_label.set_text(&text);
                }
            });
        }
        {
            let weak = Rc::downgrade(state);
            fc.connect_failed_to_find_text(move |_| {
                if let Some(state) = weak.upgrade()
                    && let Ok(st) = state.try_borrow()
                    && is_active_tab(&st, tab_id)
                    && !st.find_links_only
                {
                    st.find_count_label.set_text("0 matches");
                }
            });
        }
    }
}

fn drain_effects(state: &Rc<RefCell<BrowserState>>, effects: Vec<HostEffect>) {
    for effect in effects {
        match effect {
            HostEffect::NewTab {
                url,
                container,
                private,
            } => add_tab(state, url, container, private),
            HostEffect::CloseTab => close_active_tab(state),
            HostEffect::ReopenClosedTab => {
                let popped = state.borrow_mut().closed_tabs.pop();
                if let Some((url, container)) = popped {
                    add_tab(state, Some(url), Some(container), false);
                } else {
                    set_status(&state.borrow(), "No closed tabs to reopen");
                }
            }
            HostEffect::NextTab => {
                switch_to_tab_with(state, |active, len| (active + 1) % len);
            }
            HostEffect::PrevTab => {
                switch_to_tab_with(state, |active, len| (active + len - 1) % len);
            }
            HostEffect::GotoTab(n) => {
                let target = usize::from(n.saturating_sub(1));
                switch_to_tab_index(state, target);
            }
            HostEffect::GotoLastTab => {
                switch_to_tab_with(state, |_, len| len - 1);
            }
            HostEffect::MoveTabLeft => {
                {
                    let mut st = state.borrow_mut();
                    if st.active_index > 0 {
                        let i = st.active_index;
                        if st.tabs[i].pinned != st.tabs[i - 1].pinned { continue; }
                        st.tabs.swap(i, i - 1);
                        st.active_index = i - 1;
                        rebuild_tab_strip(state, &st);
                    }
                }
                persist_session(state);
            }
            HostEffect::MoveTabRight => {
                {
                    let mut st = state.borrow_mut();
                    if st.active_index + 1 < st.tabs.len() {
                        let i = st.active_index;
                        if st.tabs[i].pinned != st.tabs[i + 1].pinned { continue; }
                        st.tabs.swap(i, i + 1);
                        st.active_index = i + 1;
                        rebuild_tab_strip(state, &st);
                    }
                }
                persist_session(state);
            }
            HostEffect::NewWindow => spawn_browser_window(state, false),
            HostEffect::NewPrivateWindow => spawn_browser_window(state, true),
            HostEffect::CloseWindow => {
                let win = state.borrow().window.clone();
                win.close();
            }
            HostEffect::Quit => {
                let (session_coord, app, history, paths, opts) = {
                    let st = state.borrow();
                    (
                        Rc::clone(&st.session_coord),
                        st.app.clone(),
                        Rc::clone(&st.history),
                        st.runtime.paths(),
                        st.runtime.options(),
                    )
                };
                session_coord.mark_quitting();
                if !opts.clear_data_on_exit {
                    if opts.restore_session {
                        session_coord.persist_all_normal_windows();
                    } else {
                        let _ = history.clear_session();
                    }
                    app.quit();
                } else {
                    clear_browsing_data_on_exit(&app, &history, &paths, &session_coord, true);
                }
            }
            HostEffect::Back => travel(state, Direction::Back),
            HostEffect::Forward => travel(state, Direction::Forward),
            HostEffect::Reload => {
                if let Some(wv) = active_webview(state) {
                    wv.reload();
                }
            }
            HostEffect::HardReload => {
                if let Some(wv) = active_webview(state) {
                    wv.reload_bypass_cache();
                }
            }
            HostEffect::Stop => {
                if let Some(wv) = active_webview(state) {
                    wv.stop_loading();
                }
            }
            HostEffect::GoHome => {
                let home = {
                    let st = state.borrow();
                    sanitize_for_runtime(&st.runtime, &st.runtime.options().home_url)
                };
                navigate_active_tab_checked(state, &home, false);
            }
            HostEffect::OpenUrl(url) => {
                let target = {
                    let st = state.borrow();
                    sanitize_for_runtime(&st.runtime, &url)
                };
                navigate_active_tab_checked(state, &target, false);
            }
            HostEffect::YankUrl => {
                let (win, url) = {
                    let st = state.borrow();
                    let url = st
                        .tabs
                        .get(st.active_index)
                        .map(|t| t.url.clone())
                        .unwrap_or_default();
                    (st.window.clone(), url)
                };
                if url.is_empty() {
                    set_status(&state.borrow(), "No URL to copy");
                } else {
                    set_clipboard_text(&win.clipboard(), &url);
                    set_status(&state.borrow(), &format!("Copied {url}"));
                }
            }
            HostEffect::PasteOpen { new_tab } => {
                let clipboard = state.borrow().window.clipboard();
                let state_ref = Rc::clone(state);
                clipboard.read_text_async(None::<&gio::Cancellable>, move |res| {
                    let text = match res {
                        Ok(Some(text)) => text,
                        Ok(None) | Err(_) => {
                            if let Ok(st) = state_ref.try_borrow() {
                                set_status(&st, "Clipboard is empty");
                            }
                            return;
                        }
                    };
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        if let Ok(st) = state_ref.try_borrow() {
                            set_status(&st, "Clipboard is empty");
                        }
                        return;
                    }
                    let (target, tab_private) = {
                        let Ok(st) = state_ref.try_borrow() else {
                            return;
                        };
                        let opts = st.runtime.options();
                        let resolved = resolve_input(trimmed, &opts.search_url_template);
                        let active = st.tabs.get(st.active_index);
                        let priv_flag =
                            st.window_private || active.is_some_and(|t| t.private);
                        (
                            sanitize_navigation_url(&resolved, opts.strip_tracking, opts.https_only),
                            priv_flag,
                        )
                    };
                    if should_block_navigation(&target) {
                        if let Ok(st) = state_ref.try_borrow() {
                            set_status(
                                &st,
                                &format!(
                                    "Blocked navigation to unsafe scheme: {}",
                                    sanitize_display_text(&target)
                                ),
                            );
                        }
                        return;
                    }
                    if new_tab {
                        if state_ref.try_borrow().is_ok() {
                            add_tab(&state_ref, Some(target), None, tab_private);
                        }
                    } else if let Some(wv) = state_ref
                        .try_borrow()
                        .ok()
                        .and_then(|st| st.active_view())
                    {
                        wv.load_uri(&target);
                        wv.grab_focus();
                    }
                });
            }
            HostEffect::OpenPrompt(prefill) => {
                let text = if prefill.is_empty() {
                    "open ".to_string()
                } else {
                    format!("open {prefill}")
                };
                open_command_bar(state, &text, None);
            }
            HostEffect::FocusAddressBar => {
                let current_url = {
                    let st = state.borrow();
                    st.tabs
                        .get(st.active_index)
                        .map(|t| t.url.clone())
                        .unwrap_or_default()
                };
                let select_url = !current_url.is_empty() && current_url != "about:blank";
                let prefill = if select_url {
                    format!("open {current_url}")
                } else {
                    "open ".to_string()
                };
                open_command_bar(state, &prefill, select_url.then_some(5));
            }
            HostEffect::FocusSearch => {
                open_command_bar(state, "open ", None);
            }
            HostEffect::ToggleFullscreen => {
                let win = state.borrow().window.clone();
                let next = !win.is_fullscreen();
                if next {
                    set_chrome_fullscreen(state, true);
                    win.fullscreen();
                } else {
                    win.unfullscreen();
                    set_chrome_fullscreen(state, false);
                }
            }
            HostEffect::ToggleSpellcheck => {
                if let Some(context) = webkit6::WebContext::default() {
                    let enable = !context.is_spell_checking_enabled();
                    let message = crate::configure_spellcheck(&context, enable);
                    set_status(&state.borrow(), message);
                }
            }
            HostEffect::ToggleMute => {
                if let Some(view) = active_webview(state) {
                    view.set_is_muted(!view.is_muted());
                    let mut st = state.borrow_mut();
                    let idx = st.active_index;
                    st.tabs[idx].muted = view.is_muted();
                    rebuild_tab_strip(state, &st);
                    set_status(&st, if view.is_muted() { "Tab muted" } else { "Tab unmuted" });
                }
            }
            HostEffect::TogglePlayback => {
                if let Some(view) = active_webview(state) {
                    let weak = Rc::downgrade(state);
                    eval_isolated_js(&view, TOGGLE_PLAYBACK_JS, move |res| {
                        let Some(state) = weak.upgrade() else { return; };
                        let msg = match res.ok().map(|v| v.to_str().to_string()).as_deref() {
                            Some("paused") => "Media paused",
                            Some("play") => "Playback requested",
                            _ => "No playable media on this page",
                        };
                        set_status(&state.borrow(), msg);
                    });
                }
            }
            HostEffect::SetMark(name) => marks::set_mark(state, name),
            HostEffect::JumpMark(name) => marks::jump_mark(state, name),
            HostEffect::DeleteMarks(names) => marks::delete_marks(state, &names),
            HostEffect::JumpBack => jumplist::jump_back(state),
            HostEffect::JumpForward => jumplist::jump_forward(state),
            HostEffect::ListJumps => jumplist::list_jumps(state),
            HostEffect::ImportFirefox(path) => handle_import_firefox(state, path),
            HostEffect::Session(action) => handle_session_action(state, action),
            HostEffect::Hibernate => hibernation::run(state, Duration::ZERO),
            HostEffect::TogglePin => {
                let mut st = state.borrow_mut();
                let active = st.active_index;
                if active >= st.tabs.len() { continue; }
                let mut tab = st.tabs.remove(active);
                tab.pinned = !tab.pinned;
                let index = st.tabs.partition_point(|t| t.pinned);
                st.tabs.insert(index, tab);
                st.active_index = index;
                rebuild_tab_strip(state, &st);
                drop(st);
                persist_session(state);
            }
            HostEffect::ToggleDevTools => {
                enum DevToolsOp {
                    Open(webkit6::WebInspector),
                    Close {
                        inspector: Option<webkit6::WebInspector>,
                        settings: Option<webkit6::Settings>,
                        handler_id: glib::SignalHandlerId,
                    },
                }
                let op = {
                    let mut st = state.borrow_mut();
                    let target = st
                        .tabs
                        .get(st.active_index)
                        .and_then(Tab::with_view).map(|(tab, view)| (tab.id, view));
                    target.and_then(|(tab_id, web_view)| {
                        let settings = WebViewExt::settings(&web_view);
                        if let Some(handler_id) = st.inspector_open.remove(&tab_id) {
                            return Some(DevToolsOp::Close {
                                inspector: web_view.inspector(),
                                settings,
                                handler_id,
                            });
                        }
                        let Some(settings) = settings else {
                            set_status(&st, "DevTools unavailable");
                            return None;
                        };
                        settings.set_enable_developer_extras(true);
                        let Some(inspector) = web_view.inspector() else {
                            settings.set_enable_developer_extras(false);
                            set_status(&st, "DevTools unavailable");
                            return None;
                        };
                        let state_ref = Rc::clone(state);
                        let handler_id = inspector.connect_closed(move |insp| {
                            let removed = if let Ok(mut st) = state_ref.try_borrow_mut() {
                                let handler_id = st.inspector_open.remove(&tab_id);
                                if let Some(tab) = st.tabs.iter().find(|t| t.id == tab_id)
                                    && let Some(settings) = tab.view().and_then(|view| WebViewExt::settings(&view))
                                {
                                    settings.set_enable_developer_extras(false);
                                }
                                handler_id
                            } else {
                                None
                            };
                            if let Some(handler_id) = removed {
                                insp.disconnect(handler_id);
                            }
                        });
                        st.inspector_open.insert(tab_id, handler_id);
                        Some(DevToolsOp::Open(inspector))
                    })
                };
                match op {
                    Some(DevToolsOp::Close {
                        inspector,
                        settings,
                        handler_id,
                    }) => {
                        if let Some(inspector) = inspector {
                            inspector.disconnect(handler_id);
                            inspector.close();
                        }
                        if let Some(settings) = settings {
                            settings.set_enable_developer_extras(false);
                        }
                    }
                    Some(DevToolsOp::Open(inspector)) => inspector.show(),
                    None => {}
                }
            }
            HostEffect::ViewSource => {
                let target = {
                    let st = state.borrow();
                    st.tabs
                        .get(st.active_index)
                        .and_then(Tab::with_view).map(|(t, view)| (st.window.clone(), view, t.url.clone()))
                };
                if let Some((win, wv, url)) = target {
                    if let Some(resource) = wv.main_resource() {
                        let state_ref = Rc::clone(state);
                        resource.data(None::<&gio::Cancellable>, move |res| match res {
                            Ok(bytes) => {
                                let text = truncate_view_source(&bytes);
                                let title = if url.is_empty() {
                                    "Source".to_string()
                                } else {
                                    format!("Source ({url})")
                                };
                                show_text_window(&win, &title, &text);
                            }
                            Err(err) => {
                                if let Ok(st) = state_ref.try_borrow() {
                                    set_status(&st, &format!("View source failed: {err}"));
                                }
                            }
                        });
                    } else {
                        set_status(&state.borrow(), "No page source available");
                    }
                } else {
                    set_status(&state.borrow(), "No active tab");
                }
            }
            HostEffect::ToggleReader => {
                cancel_hints_if_active(state);
                let target = {
                    let st = state.borrow();
                    st.active_view().map(|view| {
                        let js_on = WebViewExt::settings(&view)
                            .map(|s| s.enables_javascript())
                            .unwrap_or(true);
                        (view, js_on)
                    })
                };
                let Some((wv, js_on)) = target else {
                    set_status(&state.borrow(), "No active tab");
                    continue;
                };
                if !js_on {
                    set_status(&state.borrow(), "Reader mode requires JavaScript on this tab");
                    continue;
                }
                let state_ref = Rc::clone(state);
                eval_isolated_js(&wv, reader::TOGGLE_READER_JS, move |res| {
                        if let Ok(st) = state_ref.try_borrow() {
                            match res.ok().map(|v| v.to_str().to_string()).as_deref() {
                                Some("on") => set_status(&st, "Reader mode on"),
                                Some("off") => set_status(&st, "Reader mode off"),
                                Some("empty") => set_status(&st, "No article text found"),
                                _ => set_status(&st, "Reader mode failed"),
                            }
                        }
                    },
                );
            }
            HostEffect::ToggleSidebar(kind) => toggle_sidebar(state, kind),
            HostEffect::BookmarkPage => {
                let bookmarked = {
                    let st = state.borrow();
                    if let Some(tab) = st.tabs.get(st.active_index) {
                        if tab.private || st.window_private {
                            set_status(&st, "Skipped bookmarking private tab");
                            false
                        } else if tab.url.trim().is_empty() {
                            set_status(&st, "Nothing to bookmark");
                            false
                        } else {
                            match st.history.add_bookmark(&tab.url, &tab.title) {
                                Ok(()) => {
                                    set_status(
                                        &st,
                                        &format!("Bookmarked {}", sanitize_display_text(&tab.url)),
                                    );
                                    true
                                }
                                Err(e) => {
                                    set_status(&st, &format!("Bookmark failed: {e}"));
                                    false
                                }
                            }
                        }
                    } else {
                        false
                    }
                };
                if bookmarked {
                    refresh_page_sidebars(state, SidebarKind::Bookmarks);
                }
            }
            HostEffect::BookmarkAllTabs => {
                let count = {
                    let st = state.borrow();
                    let mut count = 0usize;
                    let mut skipped_private = 0usize;
                    let mut failed = 0usize;
                    for tab in &st.tabs {
                        if tab.private || st.window_private {
                            skipped_private += 1;
                            continue;
                        }
                        if tab.url.trim().is_empty() {
                            continue;
                        }
                        match st.history.add_bookmark(&tab.url, &tab.title) {
                            Ok(()) => count += 1,
                            Err(_) => failed += 1,
                        }
                    }
                    if failed > 0 {
                        set_status(
                            &st,
                            &format!("Bookmarked {count} tabs ({failed} failed, {skipped_private} private skipped)"),
                        );
                    } else if skipped_private > 0 {
                        set_status(
                            &st,
                            &format!("Bookmarked {count} tabs (skipped {skipped_private} private)"),
                        );
                    } else {
                        set_status(&st, &format!("Bookmarked {count} tabs"));
                    }
                    count
                };
                if count > 0 {
                    refresh_page_sidebars(state, SidebarKind::Bookmarks);
                }
            }
            HostEffect::OpenPicker(source) => open_picker(state, source),
            HostEffect::ToggleShield(arg) => toggle_shield(state, arg),
            HostEffect::UpdateFilters => update_filters_async(state),
            HostEffect::StartHints(mode) => start_hints(state, mode),
            HostEffect::ClearData(target) => handle_clear_data(state, target),
            HostEffect::SavePage => save_active_page(state),
            HostEffect::PrintPage => {
                let target = {
                    let st = state.borrow();
                    st.tabs
                        .get(st.active_index)
                        .and_then(Tab::view).map(|view| (st.window.clone(), view))
                };
                if let Some((win, wv)) = target {
                    let op = PrintOperation::new(&wv);
                    let _ = op.run_dialog(Some(&win));
                }
            }
            HostEffect::Password(mode) => handle_password_command(state, mode),
            HostEffect::FindOpen { links_only } => {
                let (picker, entry, clear_wv) = {
                    let mut st = state.borrow_mut();
                    let prev_links = st.find_links_only;
                    st.find_links_only = links_only;
                    st.find_prefix.set_text(if links_only { "'" } else { "/" });
                    st.find_entry.set_placeholder_text(Some(if links_only {
                        "Find link"
                    } else {
                        "Find in page"
                    }));
                    st.find_count_label.set_text("");
                    set_mode(&mut st, Mode::Find);
                    st.find_bar.set_visible(true);
                    let clear_wv = if prev_links && !links_only {
                        st.active_view()
                    } else {
                        None
                    };
                    (Rc::clone(&st.picker), st.find_entry.clone(), clear_wv)
                };
                if let Some(wv) = clear_wv {
                    clear_link_find_on_webview(&wv);
                }
                picker.close();
                entry.grab_focus();
                entry.select_region(0, -1);
            }
            HostEffect::FindQuery(query) => run_find_query(state, query, true),
            HostEffect::FindNext => step_find(state, 1),
            HostEffect::FindPrev => step_find(state, -1),
            HostEffect::FindClose => {
                close_find_bar(state, false);
            }
            HostEffect::ZoomIn => adjust_zoom(state, ZOOM_STEP),
            HostEffect::ZoomOut => adjust_zoom(state, -ZOOM_STEP),
            HostEffect::ZoomReset => save_and_apply_zoom(state, 1.0),
            HostEffect::ZoomSet(level) => save_and_apply_zoom(state, level),
            HostEffect::ScrollLine(delta) => {
                run_scroll(
                    state,
                    &reader::scroll_by_js(&format!("{}", delta.saturating_mul(64))),
                );
            }
            HostEffect::ScrollPage(delta) => {
                run_scroll(
                    state,
                    &reader::scroll_by_js(&format!(
                        "Math.round(window.innerHeight * 0.85 * {delta})"
                    )),
                );
            }
            HostEffect::ScrollTop => {
                run_scroll(state, &reader::scroll_to_js(false));
            }
            HostEffect::ScrollBottom => {
                run_scroll(state, &reader::scroll_to_js(true));
            }
            HostEffect::SetMode(mode) => {
                let mut st = state.borrow_mut();
                set_mode(&mut st, mode);
            }
            HostEffect::EnterCommand(prefill) => {
                open_command_bar(state, &prefill, None);
            }
            HostEffect::ReloadConfig => {
                let (rt, prev_block, prev_strip, prev_js) = {
                    let st = state.borrow();
                    (
                        Rc::clone(&st.runtime),
                        st.last_block_enabled,
                        st.last_strip_referer,
                        st.last_js_enabled,
                    )
                };
                match rt.reload() {
                    Ok(extra) => {
                        let opts = rt.options();
                        if let Some(context) = webkit6::WebContext::default() {
                            crate::configure_spellcheck(&context, opts.spellcheck);
                        }
                        state.borrow().session_coord.schedule_hibernation(opts.hibernate_after_secs);
                        let hls = rt.highlights();
                        theme::apply_highlights(&hls);
                        let next_block = opts.block_enabled;
                        let next_strip = opts.strip_cross_origin_referer;
                        let next_js = opts.js_enabled;
                        {
                            let mut st = state.borrow_mut();
                            st.last_block_enabled = next_block;
                            st.last_strip_referer = next_strip;
                            st.last_js_enabled = next_js;
                            for session in st.sessions.values() {
                                configure_network_session(session, &opts);
                            }
                            if let Some(ephemeral) = st.ephemeral_session.as_ref() {
                                configure_network_session(ephemeral, &opts);
                            }
                            let is_window_private = st.window_private;
                            let tabs_to_update: Vec<_> = st
                                .tabs
                                .iter()
                                .filter_map(Tab::with_view)
                                .map(|(tab, view)| {
                                    let js_enabled = if next_js != prev_js {
                                        js_enabled_for_url(
                                            &opts,
                                            &st.history,
                                            &st.private_permissions,
                                            tab.private || is_window_private,
                                            &tab.url,
                                        )
                                    } else {
                                        WebViewExt::settings(&view)
                                            .is_none_or(|s| s.enables_javascript())
                                    };
                                    let developer_extras = st.inspector_open.contains_key(&tab.id);
                                    (view, js_enabled, developer_extras)
                                })
                                .collect();
                            for (wv, js_enabled, developer_extras) in tabs_to_update {
                                configure_webview_settings(&wv, &opts, js_enabled, developer_extras);
                            }
                            set_status(&st, "Reloaded config");
                        }
                        if next_block != prev_block || next_strip != prev_strip {
                            sync_adblock_config_file(&rt.paths(), next_block, next_strip);
                        }
                        if next_block != prev_block {
                            sync_all_shields(state);
                        }
                        drain_effects(state, extra);
                    }
                    Err(err) => {
                        set_status(&state.borrow(), &format!("Config reload failed: {err}"));
                    }
                }
            }
            HostEffect::Notify(msg) => set_status(&state.borrow(), &msg),
            HostEffect::ClipboardSet(text) => {
                let win = state.borrow().window.clone();
                set_clipboard_text(&win.clipboard(), &text);
                set_status(&state.borrow(), "Copied to clipboard");
            }
            HostEffect::SwitchContainer(cid) => {
                let mut st = state.borrow_mut();
                if st.window_private {
                    set_status(&st, "Private windows stay ephemeral");
                } else {
                    st.active_container = cid.clone();
                    st.container_label.set_text(cid.as_str());
                    set_status(
                        &st,
                        &format!("Container set to {} (new tabs use {})", cid, cid),
                    );
                }
            }
            HostEffect::SetTabJs { tab_id, enabled } => {
                let st = state.borrow();
                let target = tab_id
                    .and_then(|id| st.tabs.iter().find(|t| t.id == id))
                    .or_else(|| st.tabs.get(st.active_index));
                if let Some(tab) = target
                    && let Some(settings) = tab.view().and_then(|view| WebViewExt::settings(&view))
                {
                    set_js_enabled_on_settings(&settings, enabled);
                    set_status(
                        &st,
                        &format!("JavaScript {} for tab {}", if enabled { "enabled" } else { "disabled" }, tab.id),
                    );
                }
            }
            HostEffect::PermissionCommand(action) => handle_permission_command(state, action),
            HostEffect::ToggleWhichKey => toggle_which_key(state),
        }
    }
}

fn close_active_tab(state: &Rc<RefCell<BrowserState>>) {
    let tab_id = {
        let st = state.borrow();
        st.tabs.get(st.active_index).map(|t| t.id)
    };
    if let Some(tab_id) = tab_id {
        close_tab_by_id(state, tab_id);
    }
}

fn close_tab_by_id(state: &Rc<RefCell<BrowserState>>, tab_id: u64) {
    let is_active = state
        .try_borrow()
        .ok()
        .is_some_and(|st| is_active_tab(&st, tab_id));
    if is_active {
        cancel_hints_if_active(state);
        clear_link_find_if_active(state);
    }
    let outcome = {
        let Ok(mut st) = state.try_borrow_mut() else {
            return;
        };
        let Some(idx) = st.tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };
        if st.tabs[idx].pinned {
            set_status(&st, "Tab pinned. Use :pin to unpin before closing");
            return;
        }
        let removed = st.tabs.remove(idx);
        if !removed.private && !removed.url.is_empty() {
            st.closed_tabs.push((removed.url, removed.container));
        }
        let removed_inspector_handler = st.inspector_open.remove(&removed.id);
        st.redirect_rewrites.remove(&removed.id);
        st.popup_counts.remove(&removed.id);
        if st.popup_tabs.remove(&removed.id) {
            st.global_popups = st.global_popups.saturating_sub(1);
        }
        if removed.private && !st.window_private && !st.tabs.iter().any(|t| t.private) {
            st.ephemeral_session = None;
            st.private_permissions.clear();
            st.private_zoom.clear();
            st.private_command_history.clear();
            st.private_marks.clear();
            st.private_previous_mark = None;
            st.private_jumplist.clear();
            st.last_blocked_permission = None;
        }
        let stack = st.stack.clone();
        let close_window = if st.tabs.is_empty() {
            Some(st.window.clone())
        } else {
            if idx < st.active_index {
                st.active_index -= 1;
            } else if st.active_index >= st.tabs.len() {
                st.active_index = st.tabs.len() - 1;
            }
            None
        };
        (stack, removed.page, removed_inspector_handler, close_window)
    };
    let (stack, removed_page, removed_inspector_handler, close_window) = outcome;
    if let Some(page) = removed_page {
        let removed_wv = page.view;
        if let Some(handler_id) = removed_inspector_handler {
            if let Some(inspector) = removed_wv.inspector() {
                inspector.disconnect(handler_id);
                inspector.close();
            }
            if let Some(settings) = WebViewExt::settings(&removed_wv) {
                settings.set_enable_developer_extras(false);
            }
        }
        stack.remove(&removed_wv);
    }
    if let Some(win) = close_window {
        persist_session(state);
        win.close();
    } else {
        show_selected_tab(state);
    }
}

fn rebuild_tab_strip(state: &Rc<RefCell<BrowserState>>, st: &BrowserState) {
    while let Some(child) = st.tab_strip.first_child() {
        st.tab_strip.remove(&child);
    }

    for (idx, tab) in st.tabs.iter().enumerate() {
        let label = format_tab_label(idx, &tab.title, &tab.url, &tab.container, tab.private);
        let label = if tab.pinned { format!("[pin] {label}") } else { label };
        let label = match &tab.page {
            None => format!("[zzz] {label}"),
            Some(_) if tab.muted => format!("[muted] {label}"),
            Some(page) if page.view.is_playing_audio() => format!("[audio] {label}"),
            _ => label,
        };
        let btn = Button::with_label(&label);
        btn.add_css_class("ws-tab");
        if idx == st.active_index {
            btn.add_css_class("ws-tab-active");
        }
        if tab.private {
            btn.add_css_class("ws-tab-private");
        } else if tab.container.as_str() != "default" {
            btn.add_css_class("ws-tab-container");
        }
        let tip = if tab.url.is_empty() {
            tab.title.clone()
        } else {
            format!("{}\n{}", tab.title, tab.url)
        };
        btn.set_tooltip_text(Some(&tip));
        let state_ref = Rc::clone(state);
        btn.connect_clicked(move |_| {
            switch_to_tab_index(&state_ref, idx);
        });
        st.tab_strip.append(&btn);
    }
}

fn shield_enabled_for_url(runtime: &BrowserRuntime, history: &HistoryStore, url: &str) -> bool {
    if !runtime.options().block_enabled {
        return false;
    }
    match host_from_url(url) {
        Some(host) => !history.is_shield_disabled(&host).unwrap_or(false),
        None => true,
    }
}

fn sync_all_shields(state: &Rc<RefCell<BrowserState>>) {
    let (filters, targets) = {
        let mut st = state.borrow_mut();
        let filters = Rc::clone(&st.filters);
        let filter_gen = filters.generation();
        let rt = Rc::clone(&st.runtime);
        let history = Rc::clone(&st.history);
        let mut targets = Vec::new();
        for tab in st.tabs.iter_mut().filter(|tab| tab.page.is_some()) {
            let enabled = shield_enabled_for_url(&rt, &history, &tab.url);
            if let Some(ucm) = tab.update_shield(enabled, filter_gen) {
                targets.push((ucm, enabled));
            }
        }
        sync_shield_pill(&st);
        (filters, targets)
    };
    for (ucm, enabled) in targets {
        filters.apply_to_ucm(&ucm, enabled);
    }
}

fn sync_shield_pill(st: &BrowserState) {
    if !st.filters.extension_active() {
        st.shield_label.set_text("ext off");
        st.shield_label.set_tooltip_text(Some(
            "Adblock extension inactive: Tier-2 adblock, threat engine, GPC/DNT, Referer stripping, and ping blocking are OFF",
        ));
        st.shield_label.set_visible(true);
        return;
    }
    let enabled = st
        .tabs
        .get(st.active_index)
        .is_none_or(|tab| shield_enabled_for_url(&st.runtime, &st.history, &tab.url));
    st.shield_label.set_text("shield off");
    st.shield_label
        .set_tooltip_text(Some("Adblock shield is disabled (:shield on)"));
    st.shield_label.set_visible(!enabled);
}

fn toggle_shield(state: &Rc<RefCell<BrowserState>>, arg: ShieldArg) {
    let (history, shield_disabled_file, url, is_private, global_enabled, active_wv) = {
        let st = state.borrow();
        let tab = st.tabs.get(st.active_index);
        let url = tab.map(|t| t.url.clone()).unwrap_or_default();
        let is_private = tab.is_some_and(|t| t.private) || st.window_private;
        let wv = tab.and_then(Tab::view);
        let shield_disabled_file = st.runtime.paths().shield_disabled_file;
        (
            Rc::clone(&st.history),
            shield_disabled_file,
            url,
            is_private,
            st.runtime.options().block_enabled,
            wv,
        )
    };

    if is_private {
        set_status(
            &state.borrow(),
            "Skipped persisting shield override for private tab",
        );
        return;
    }

    let Some(host) = host_from_url(&url) else {
        set_status(&state.borrow(), "Shield override requires an http(s) page");
        return;
    };

    let currently_disabled = history.is_shield_disabled(&host).unwrap_or(false);
    let next_disabled = match arg {
        ShieldArg::On => false,
        ShieldArg::Off => true,
        ShieldArg::Toggle => !currently_disabled,
    };

    if let Err(err) = history.set_shield_disabled(&host, next_disabled) {
        set_status(&state.borrow(), &format!("Shield update failed: {err}"));
        return;
    }

    sync_shield_disabled_file(&history, &shield_disabled_file);
    sync_all_shields(state);

    let status = if !global_enabled {
        format!(
            "Saved shield {} for {host} (global block_enabled is off)",
            if next_disabled { "off" } else { "on" }
        )
    } else {
        format!("Shield {} for {host}", if next_disabled { "off" } else { "on" })
    };
    set_status(&state.borrow(), &status);

    if global_enabled && let Some(wv) = active_wv {
        wv.reload();
    }
}

fn open_picker(state: &Rc<RefCell<BrowserState>>, source: PickerSource) {
    match source {
        PickerSource::Bookmarks => {
            toggle_sidebar(state, SidebarKind::Bookmarks);
            return;
        }
        PickerSource::History => {
            toggle_sidebar(state, SidebarKind::History);
            return;
        }
        PickerSource::All => {}
    }
    cancel_hints_if_active(state);
    clear_link_find_if_active(state);
    let (picker, history, mut items) = {
        let mut st = state.borrow_mut();
        st.find_bar.set_visible(false);
        set_mode(&mut st, Mode::Insert);
        let tab_items: Vec<PickerItem> = st
            .tabs
            .iter()
            .map(|tab| PickerItem {
                kind: PickerKind::Tab,
                title: tab.title.clone(),
                url: tab.url.clone(),
                tab_id: Some(tab.id),
            })
            .collect();
        (Rc::clone(&st.picker), Rc::clone(&st.history), tab_items)
    };

    append_saved_pages(&history, &mut items);
    picker.open(items);
}

fn append_saved_pages(history: &HistoryStore, items: &mut Vec<PickerItem>) {
    if let Ok(bookmarks) = history.list_bookmarks() {
        items.extend(bookmarks.into_iter().map(|b| PickerItem {
            kind: PickerKind::Bookmark,
            title: b.title,
            url: b.url,
            tab_id: None,
        }));
    }
    if let Ok(entries) = history.deduped_history(PICKER_HISTORY_LIMIT) {
        items.extend(entries.into_iter().map(|h| PickerItem {
            kind: PickerKind::History,
            title: h.title,
            url: h.url,
            tab_id: None,
        }));
    }
}

fn activate_picker(state: &Rc<RefCell<BrowserState>>, new_tab: bool) {
    let (picker, template, bangs) = {
        let st = state.borrow();
        let opts = st.runtime.options();
        (Rc::clone(&st.picker), opts.search_url_template, opts.search_bangs)
    };
    let query = picker.entry.text().to_string();
    let target = picker.selected_target(&query, &template, &bangs);
    picker.close();

    {
        let mut st = state.borrow_mut();
        set_mode(&mut st, Mode::Normal);
    }

    match target {
        Some(PickerTarget::Account(request, account)) => {
            focus_active_webview(state);
            start_lookup(state, request, Some(account));
        }
        Some(PickerTarget::Jump(idx)) => {
            focus_active_webview(state);
            jumplist::jump_to_index(state, idx);
        }
        Some(PickerTarget::OpenTab(tab_id)) => {
            let idx = state
                .borrow()
                .tabs
                .iter()
                .position(|t| t.id == tab_id);
            if let Some(idx) = idx {
                switch_to_tab_index(state, idx);
            }
        }
        Some(PickerTarget::Url(url)) => {
            let (sanitized, tab_private) = {
                let st = state.borrow();
                let active = st.tabs.get(st.active_index);
                let priv_flag = st.window_private || active.is_some_and(|t| t.private);
                (sanitize_for_runtime(&st.runtime, &url), priv_flag)
            };
            if should_block_navigation(&sanitized) {
                set_status(
                    &state.borrow(),
                    &format!(
                        "Blocked navigation to unsafe scheme: {}",
                        sanitize_display_text(&sanitized)
                    ),
                );
                return;
            }
            if new_tab {
                add_tab(state, Some(sanitized), None, tab_private);
            } else if let Some(wv) = active_webview(state) {
                wv.load_uri(&sanitized);
                wv.grab_focus();
            }
        }
        None => focus_active_webview(state),
    }
}

fn reset_hint_state(st: &mut BrowserState) {
    st.hint_input.clear();
    st.hint_gen = st.hint_gen.wrapping_add(1);
    st.hints_dirty = false;
    st.hints_show_ready = false;
    st.hints_in_flight = false;
}

fn dispatch_hint_filter(state: &Rc<RefCell<BrowserState>>) {
    let target = {
        let mut st = state.borrow_mut();
        if st.mode != Mode::Hint || !st.hints_show_ready || st.hints_in_flight {
            return;
        }
        let prefix = st.hint_input.clone();
        let hint_gen = st.hint_gen;
        let Some(tab) = st.tabs.get(st.active_index) else {
            return;
        };
        let tab_id = tab.id;
        let Some(wv) = tab.view() else { return; };
        st.hints_in_flight = true;
        (tab_id, wv, prefix, hint_gen)
    };
    let (tab_id, wv, prefix, hint_gen) = target;
    let sent_prefix = prefix.clone();
    let script = hints::filter_hints_js(&prefix);
    let state_ref = Rc::clone(state);
    eval_isolated_js(&wv, &script, move |res| {
            let outcome = res
                .map(|val| val.to_str().to_string())
                .map_err(|err| err.to_string());
            handle_hint_filter_result(&state_ref, tab_id, hint_gen, &sent_prefix, outcome);
        },
    );
}

fn hint_status_prefix(mode: HintMode) -> &'static str {
    match mode {
        HintMode::Click | HintMode::NewTab => "Hint: ",
        HintMode::YankText => "Yank: ",
        HintMode::YankLink => "Yank link: ",
    }
}

fn hint_empty_message(mode: HintMode) -> &'static str {
    match mode {
        HintMode::Click | HintMode::NewTab => "No clickable elements in view",
        HintMode::YankText => "No copyable text in view",
        HintMode::YankLink => "No links in view",
    }
}

fn format_yanked_status(text: &str) -> String {
    let char_count = text.chars().count();
    let single_line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let preview = truncate_chars(&single_line, 48);
    format!("Yanked {char_count} chars: {preview}")
}

fn start_hints(state: &Rc<RefCell<BrowserState>>, mode: HintMode) {
    let target = {
        let st = state.borrow();
        st.tabs.get(st.active_index).and_then(Tab::with_view).map(|(tab, view)| {
            let js_on = WebViewExt::settings(&view)
                .map(|s| s.enables_javascript())
                .unwrap_or(true);
            let live_uri = view.uri().map(|u| u.to_string()).unwrap_or_default();
            (tab.id, view, js_on, tab.url.clone(), live_uri)
        })
    };
    let Some((tab_id, wv, js_on, tab_url, live_uri)) = target else {
        return;
    };
    if !js_on {
        set_status(&state.borrow(), "Hints require JavaScript on this tab");
        return;
    }
    let effective_url = if !live_uri.is_empty() {
        live_uri.as_str()
    } else {
        tab_url.as_str()
    };
    if effective_url.is_empty() || effective_url == "about:blank" {
        set_status(&state.borrow(), hint_empty_message(mode));
        return;
    }

    let (picker, hint_gen) = {
        let mut st = state.borrow_mut();
        st.find_bar.set_visible(false);
        st.hint_input.clear();
        st.hint_mode = mode;
        st.hint_gen = st.hint_gen.wrapping_add(1);
        st.hints_dirty = true;
        st.hints_show_ready = false;
        st.hints_in_flight = false;
        set_mode(&mut st, Mode::Hint);
        set_status(&st, hint_status_prefix(mode));
        (Rc::clone(&st.picker), st.hint_gen)
    };
    clear_link_find_if_active(state);
    picker.close();

    let hls = state.borrow().runtime.highlights();
    let script = hints::show_hints_js(mode, &hls);
    let state_ref = Rc::clone(state);
    let wv_cb = wv.clone();
    eval_isolated_js(&wv, &script, move |res| {
            let (need_clear, flush_pending) = {
                let Ok(mut st) = state_ref.try_borrow_mut() else {
                    return;
                };
                if st.hint_gen != hint_gen || st.mode != Mode::Hint || !is_active_tab(&st, tab_id) {
                    return;
                }
                match res {
                    Ok(val) => {
                        let raw = val.to_str();
                        if raw.starts_with("ok:") {
                            st.hints_show_ready = true;
                            (false, !st.hint_input.is_empty())
                        } else if let Some(msg) = raw.strip_prefix("err:") {
                            let url = st
                                .tabs
                                .iter()
                                .find(|t| t.id == tab_id)
                                .map(|t| t.url.as_str())
                                .unwrap_or("");
                            eprintln!(
                                "[hints] show JS error on {}: {}",
                                sanitize_display_text(url),
                                sanitize_display_text(msg)
                            );
                            reset_hint_state(&mut st);
                            set_mode(&mut st, Mode::Normal);
                            set_status(&st, &format!("Hint failed: {}", sanitize_display_text(msg)));
                            (true, false)
                        } else {
                            let empty_msg = hint_empty_message(st.hint_mode);
                            reset_hint_state(&mut st);
                            set_mode(&mut st, Mode::Normal);
                            set_status(&st, empty_msg);
                            (true, false)
                        }
                    }
                    Err(err) => {
                        let url = wv_cb
                            .uri()
                            .map(|u| u.to_string())
                            .filter(|u| !u.is_empty())
                            .or_else(|| st.tabs.iter().find(|t| t.id == tab_id).map(|t| t.url.clone()))
                            .unwrap_or_default();
                        let safe_err = sanitize_display_text(&err.to_string());
                        eprintln!(
                            "[hints] show evaluate_javascript failed on {}: {safe_err}",
                            sanitize_display_text(&url)
                        );
                        reset_hint_state(&mut st);
                        set_mode(&mut st, Mode::Normal);
                        set_status(&st, &format!("Hint failed: {safe_err}"));
                        (true, false)
                    }
                }
            };
            if need_clear {
                clear_hints_on_webview(&wv_cb);
            } else if flush_pending {
                dispatch_hint_filter(&state_ref);
            }
        },
    );
}

fn handle_hint_filter_result(
    state: &Rc<RefCell<BrowserState>>,
    tab_id: u64,
    hint_gen: u64,
    sent_prefix: &str,
    outcome: Result<String, String>,
) {
    let (open_new_tab, yank_payload, clear_wv, focus_wv, flush_pending) = {
        let Ok(mut st) = state.try_borrow_mut() else {
            return;
        };
        if st.hint_gen != hint_gen || st.mode != Mode::Hint || !is_active_tab(&st, tab_id) {
            return;
        }
        st.hints_in_flight = false;
        let active_wv = st.active_view();
        match outcome.as_deref() {
            Ok("click") => {
                reset_hint_state(&mut st);
                set_mode(&mut st, Mode::Normal);
                set_status(&st, "Ready");
                (None, None, None, active_wv, false)
            }
            Ok("input") => {
                reset_hint_state(&mut st);
                set_mode(&mut st, Mode::Insert);
                set_status(&st, "Insert");
                (None, None, None, None, false)
            }
            Ok(s) if s.starts_with("yank:") => {
                let text = s.strip_prefix("yank:").unwrap_or_default().to_string();
                let win = st.window.clone();
                let status = format_yanked_status(&text);
                reset_hint_state(&mut st);
                set_mode(&mut st, Mode::Normal);
                set_status(&st, &status);
                (None, Some((win, text)), None, active_wv, false)
            }
            Ok(s) if s.starts_with("new_tab:") => {
                let url = s.strip_prefix("new_tab:").unwrap_or_default().to_string();
                if !is_http_or_https(&url) {
                    reset_hint_state(&mut st);
                    set_mode(&mut st, Mode::Normal);
                    set_status(&st, "Blocked non-http(s) hint URL");
                    (None, None, active_wv.clone(), active_wv, false)
                } else {
                    let tab_meta = st
                        .tabs
                        .iter()
                        .find(|t| t.id == tab_id)
                        .map(|t| (t.container.clone(), t.private));
                    reset_hint_state(&mut st);
                    set_mode(&mut st, Mode::Normal);
                    set_status(&st, "Ready");
                    (
                        tab_meta.map(|(container, private)| (url, container, private)),
                        None,
                        None,
                        None,
                        false,
                    )
                }
            }
            Ok("miss") => {
                reset_hint_state(&mut st);
                set_mode(&mut st, Mode::Normal);
                set_status(&st, "No matching hint");
                (None, None, active_wv.clone(), active_wv, false)
            }
            Ok("pending") => {
                let status = format!("{}{}", hint_status_prefix(st.hint_mode), st.hint_input);
                set_status(&st, &status);
                let dirty_prefix = st.hint_input != sent_prefix;
                (None, None, None, None, dirty_prefix)
            }
            Ok(s) if s.starts_with("err:") => {
                let msg = sanitize_display_text(s.strip_prefix("err:").unwrap_or_default());
                let url = active_wv
                    .as_ref()
                    .and_then(WebViewExt::uri)
                    .map(|u| u.to_string())
                    .filter(|u| !u.is_empty())
                    .or_else(|| st.tabs.iter().find(|t| t.id == tab_id).map(|t| t.url.clone()))
                    .unwrap_or_default();
                eprintln!("[hints] filter JS error on {}: {msg}", sanitize_display_text(&url));
                reset_hint_state(&mut st);
                set_mode(&mut st, Mode::Normal);
                set_status(&st, &format!("Hint failed: {msg}"));
                (None, None, active_wv.clone(), active_wv, false)
            }
            Ok(_) => {
                reset_hint_state(&mut st);
                set_mode(&mut st, Mode::Normal);
                set_status(&st, "Hint cancelled");
                (None, None, active_wv.clone(), active_wv, false)
            }
            Err(err) => {
                let url = active_wv
                    .as_ref()
                    .and_then(WebViewExt::uri)
                    .map(|u| u.to_string())
                    .filter(|u| !u.is_empty())
                    .or_else(|| st.tabs.iter().find(|t| t.id == tab_id).map(|t| t.url.clone()))
                    .unwrap_or_default();
                eprintln!("[hints] filter evaluate_javascript failed on {url}: {err}");
                reset_hint_state(&mut st);
                set_mode(&mut st, Mode::Normal);
                set_status(&st, &format!("Hint failed: {err}"));
                (None, None, active_wv.clone(), active_wv, false)
            }
        }
    };
    if let Some((win, text)) = yank_payload {
        set_clipboard_text(&win.clipboard(), &sanitize_display_text(&text));
    }
    if let Some(wv) = clear_wv {
        clear_hints_on_webview(&wv);
    }
    if let Some(wv) = focus_wv {
        wv.grab_focus();
    }
    if let Some((url, container, private)) = open_new_tab {
        add_tab(state, Some(url), Some(container), private);
    } else if flush_pending {
        dispatch_hint_filter(state);
    }
}

fn clear_hints_on_webview(wv: &WebView) {
    eval_isolated_js(wv, hints::CLEAR_HINTS_JS, |_| {});
}

fn cancel_hints_if_active(state: &Rc<RefCell<BrowserState>>) -> Option<WebView> {
    let wv = {
        let mut st = state.borrow_mut();
        if st.mode != Mode::Hint && !st.hints_dirty {
            return None;
        }
        reset_hint_state(&mut st);
        if st.mode == Mode::Hint {
            set_mode(&mut st, Mode::Normal);
        }
        st.active_view()
    };
    if let Some(wv) = wv.as_ref() {
        clear_hints_on_webview(wv);
    }
    wv
}

fn travel(state: &Rc<RefCell<BrowserState>>, direction: Direction) {
    let forward = matches!(direction, Direction::Forward);
    let (view, target) = {
        let mut st = state.borrow_mut();
        let index = st.active_index;
        let runtime = Rc::clone(&st.runtime);
        let Some(tab) = st.tabs.get_mut(index) else { return; };
        let nav = &mut tab.navigation;
        let next = if forward { nav.forward.last() } else { nav.back.last() };
        let target = if nav.restored {
            let Some(url) = next else { return; };
            let url = sanitize_for_runtime(&runtime, url);
            if !session_url(&url) { return; }
            Some(url)
        } else {
            None
        };
        if next.is_some() { nav.pending = Some(direction); }
        let Some(view) = tab.view() else { return; };
        (view, target)
    };
    let native = view.back_forward_list().and_then(|list| {
        if forward { list.forward_item() } else { list.back_item() }
    });
    if let Some(url) = target
        && native.as_ref().and_then(|item| item.uri()).as_deref() != Some(&url)
    {
        view.load_uri(&url);
    } else if forward {
        view.go_forward();
    } else {
        view.go_back();
    }
}

fn collect_session_tabs(st: &BrowserState) -> Vec<SessionTab> {
    st.tabs
        .iter()
        .enumerate()
        .filter(|(_, tab)| !tab.private)
        .map(|(idx, tab)| SessionTab {
            url: tab.url.clone(),
            title: tab.title.clone(),
            container: tab.container.clone(),
            active: idx == st.active_index,
            pinned: tab.pinned,
            back: tab.navigation.back.clone(),
            forward: tab.navigation.forward.clone(),
            scroll_y: tab.navigation.scroll_y,
        })
        .collect()
}

fn persist_session(state: &Rc<RefCell<BrowserState>>) {
    let (history, window_id, tabs) = {
        let st = state.borrow();
        if st.window_private || st.restoring_session || !st.runtime.options().restore_session {
            return;
        }
        (Rc::clone(&st.history), st.window_id, collect_session_tabs(&st))
    };
    let _ = history.save_window_session(window_id, &tabs);
}

fn invalidate_password_lookup(st: &mut BrowserState) {
    st.password_generation = st.password_generation.wrapping_add(1);
    if st.picker.choosing_account() {
        st.picker.close();
        set_mode(st, Mode::Normal);
    }
}

fn sync_active_tab_ui(st: &mut BrowserState) {
    for (idx, tab) in st.tabs.iter_mut().enumerate() {
        if idx == st.active_index {
            tab.background_since = None;
        } else {
            tab.background_since.get_or_insert_with(Instant::now);
        }
    }
    st.command_menu.clear();
    invalidate_password_lookup(st);
    st.find_count_label.set_text("");
    if let Some(tab) = st.tabs.get(st.active_index) {
        st.stack.set_visible_child_name(&format!("tab-{}", tab.id));
        set_status_buffer(st, &tab.title, &tab.url);
        if !st.window_private {
            st.container_label.set_text(tab.container.as_str());
        }
    }
    sync_shield_pill(st);
    sync_runtime_tab(st);
}

fn sanitize_for_runtime(runtime: &BrowserRuntime, url: &str) -> String {
    let opts = runtime.options();
    sanitize_navigation_url(url, opts.strip_tracking, opts.https_only)
}

fn sync_runtime_tab(st: &BrowserState) {
    if let Some(tab) = st.tabs.get(st.active_index) {
        st.runtime
            .sync_active_tab(Some(tab.id), tab.url.clone(), tab.title.clone());
    } else {
        st.runtime
            .sync_active_tab(None, "about:blank".to_string(), String::new());
    }
}

fn is_active_tab(st: &BrowserState, tab_id: u64) -> bool {
    st.tabs
        .get(st.active_index)
        .is_some_and(|t| t.id == tab_id)
}

impl BrowserState {
    fn active_view(&self) -> Option<WebView> {
        self.tabs.get(self.active_index).and_then(Tab::view)
    }
}

fn active_webview(state: &Rc<RefCell<BrowserState>>) -> Option<WebView> {
    state.borrow().active_view()
}

fn save_active_page(state: &Rc<RefCell<BrowserState>>) {
    let target = {
        let st = state.borrow();
        let downloads_dir = st.runtime.paths().downloads_dir;
        st.tabs
            .get(st.active_index)
            .and_then(Tab::with_view).map(|(t, view)| (view, t.url.clone(), t.title.clone(), downloads_dir))
    };
    let Some((wv, url, title, downloads_dir)) = target else {
        set_status(&state.borrow(), "No active tab");
        return;
    };
    let Some(resource) = wv.main_resource() else {
        set_status(&state.borrow(), "No page source available to save");
        return;
    };
    let state_ref = Rc::clone(state);
    resource.data(None::<&gio::Cancellable>, move |res| {
        let bytes = match res {
            Ok(bytes) => bytes,
            Err(err) => {
                if let Ok(st) = state_ref.try_borrow() {
                    set_status(&st, &format!("Save page failed: {err}"));
                }
                return;
            }
        };
        if let Err(err) = fs::create_dir_all(&downloads_dir) {
            if let Ok(st) = state_ref.try_borrow() {
                set_status(&st, &format!("Save page failed: {err}"));
            }
            return;
        }
        let suggested = suggest_save_filename(&title, &url);
        let dest = unique_download_path(&downloads_dir, &suggested);
        match write_new_private_file(&dest, &bytes) {
            Ok(()) => {
                let filename = dest
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("page.html");
                if let Ok(st) = state_ref.try_borrow() {
                    set_status(&st, &format!("Saved {filename}"));
                }
            }
            Err(err) => {
                if let Ok(st) = state_ref.try_borrow() {
                    set_status(&st, &format!("Save page failed: {err}"));
                }
            }
        }
    });
}

fn reset_link_find_state(st: &mut BrowserState) {
    st.find_links_only = false;
    st.find_prefix.set_text("/");
    st.find_entry.set_placeholder_text(Some("Find in page"));
    st.find_count_label.set_text("");
}

fn clear_link_find_if_active(state: &Rc<RefCell<BrowserState>>) {
    let wv = {
        let Ok(mut st) = state.try_borrow_mut() else {
            return;
        };
        if !st.find_links_only {
            return;
        }
        let wv = st.active_view();
        reset_link_find_state(&mut st);
        if st.mode == Mode::Find {
            st.find_bar.set_visible(false);
            set_mode(&mut st, Mode::Normal);
        }
        wv
    };
    if let Some(wv) = wv {
        clear_link_find_on_webview(&wv);
    }
}

fn clear_link_find_on_webview(wv: &WebView) {
    eval_isolated_js(wv, link_find::CLEAR_LINK_FIND_JS, |_| {});
}

fn run_find_query(state: &Rc<RefCell<BrowserState>>, query: String, force_full_page: bool) {
    let target = {
        let mut st = state.borrow_mut();
        st.find_query = query.clone();
        let prev_links = st.find_links_only;
        if force_full_page && prev_links {
            reset_link_find_state(&mut st);
        }
        let links_only = st.find_links_only;
        if query.is_empty() {
            st.find_count_label.set_text("");
        }
        let tab_info = st.tabs.get(st.active_index).and_then(Tab::with_view).map(|(tab, view)| {
            let js_on = WebViewExt::settings(&view)
                .map(|s| s.enables_javascript())
                .unwrap_or(true);
            (tab.id, view.clone(), view.find_controller(), js_on)
        });
        (links_only, prev_links && force_full_page, tab_info)
    };

    let (links_only, cleared_prev_links, Some((tab_id, wv, fc, js_on))) = target else {
        return;
    };
    if cleared_prev_links {
        clear_link_find_on_webview(&wv);
    }

    if links_only {
        if !js_on {
            if let Ok(st) = state.try_borrow() {
                set_status(&st, "Link find requires JavaScript on this tab");
            }
            return;
        }
        if query.is_empty() {
            clear_link_find_on_webview(&wv);
            return;
        }
        let hls = state.borrow().runtime.highlights();
        let script = link_find::find_links_js(&query, &hls);
        let state_ref = Rc::clone(state);
        eval_isolated_js(&wv, &script, move |res| {
            let Ok(st) = state_ref.try_borrow() else {
                return;
            };
            if !st.find_links_only || !is_active_tab(&st, tab_id) {
                return;
            }
            let count = res
                .ok()
                .and_then(|val| val.to_str().strip_prefix("count:").and_then(|s| s.parse::<usize>().ok()))
                .unwrap_or(0);
            let label = match count {
                1 => "1 match".to_string(),
                n => format!("{n} matches"),
            };
            st.find_count_label.set_text(&label);
        });
    } else if let Some(fc) = fc {
        if query.is_empty() {
            fc.search_finish();
        } else {
            let flags = FindOptions::CASE_INSENSITIVE.bits();
            fc.search(&query, flags, MAX_FIND_MATCHES);
            fc.count_matches(&query, flags, MAX_FIND_MATCHES);
        }
    }
}

fn step_find(state: &Rc<RefCell<BrowserState>>, delta: i32) {
    let target = {
        let st = state.borrow();
        st.tabs
            .get(st.active_index)
            .and_then(Tab::view).map(|view| (st.find_links_only, view.clone(), view.find_controller()))
    };
    let Some((links_only, wv, fc)) = target else {
        return;
    };
    if links_only {
        let hls = state.borrow().runtime.highlights();
        let script = link_find::step_link_find_js(delta, &hls);
        eval_isolated_js(&wv, &script, |_| {});
    } else if let Some(fc) = fc {
        if delta >= 0 {
            fc.search_next();
        } else {
            fc.search_previous();
        }
    }
}

fn handle_password_command(state: &Rc<RefCell<BrowserState>>, mode: PasswordMode) {
    invalidate_password_lookup(&mut state.borrow_mut());
    if mode == PasswordMode::List {
        toggle_sidebar(state, SidebarKind::Passwords);
        return;
    }

    if let PasswordMode::Generate(len_opt) = mode {
        let len = len_opt.unwrap_or(DEFAULT_PASSWORD_LEN);
        let generated = match generate_password(len) {
            Ok(pw) => pw,
            Err(err) => {
                set_status(&state.borrow(), &format!("Password generation failed: {err}"));
                return;
            }
        };
        let (win, tab_info) = {
            let st = state.borrow();
            let tab_info = st.tabs.get(st.active_index).and_then(Tab::with_view).map(|(t, view)| {
                let js_on = WebViewExt::settings(&view)
                    .map(|s| s.enables_javascript())
                    .unwrap_or(true);
                let live_url = view
                    .uri()
                    .map(|u| u.to_string())
                    .unwrap_or_else(|| t.url.clone());
                let secure = is_secure_for_autofill(&live_url);
                let expected_origin = origin_from_url(&live_url);
                (view, js_on, secure, expected_origin)
            });
            (st.window.clone(), tab_info)
        };
        let clipboard = win.clipboard();
        if let Some((wv, true, true, Some(expected_origin))) = tab_info {
            let script = passwords::fill_generated_password_js(&generated, &expected_origin);
            let state_ref = Rc::clone(state);
            eval_isolated_js(&wv, &script, move |res| {
                let result = res.ok().map(|v| v.to_str().to_string());
                if let Some(range) = result.as_deref().and_then(|s| s.strip_prefix("length:")) {
                    set_status(
                        &state_ref.borrow(),
                        &format!(
                            "Password length outside site limits (min:max {range}). Use :pw gen <length>"
                        ),
                    );
                    return;
                }
                if result.as_deref() == Some("pattern") {
                    set_status(
                        &state_ref.borrow(),
                        "Generated password does not match the site's pattern",
                    );
                    return;
                }
                if matches!(
                    result.as_deref(),
                    Some("cross_origin_form" | "origin_changed")
                ) {
                    if let Ok(st) = state_ref.try_borrow() {
                        let msg = if result.as_deref() == Some("origin_changed") {
                            "Blocked generated password fill: page origin changed"
                        } else {
                            "Blocked generated password fill on cross-origin form action"
                        };
                        set_status(&st, msg);
                    }
                    return;
                }
                let copied = copy_secret_with_auto_clear(clipboard, generated);
                if let Ok(st) = state_ref.try_borrow() {
                    if !copied {
                        set_status(
                            &st,
                            if result.as_deref() == Some("filled") {
                                "Generated password filled (clipboard copy failed)"
                            } else {
                                "Generated password clipboard copy failed"
                            },
                        );
                    } else if result.as_deref() == Some("filled") {
                        set_status(&st, "Generated password filled and copied (clears in 30s)");
                    } else {
                        set_status(&st, "Generated password copied (clears in 30s)");
                    }
                }
            });
        } else {
            let copied = copy_secret_with_auto_clear(clipboard, generated);
            if let Ok(st) = state.try_borrow() {
                if !copied {
                    set_status(&st, "Generated password clipboard copy failed");
                } else if matches!(tab_info, Some((_, _, false, _))) {
                    set_status(
                        &st,
                        "Generated password copied (skipped fill on non-HTTPS page)",
                    );
                } else {
                    set_status(&st, "Generated password copied (clears in 30s)");
                }
            }
        }
        return;
    }

    let (runtime, tab_id, url) = {
        let st = state.borrow();
        let Some(tab) = st.tabs.get(st.active_index) else {
            set_status(&st, "No active tab");
            return;
        };
        (Rc::clone(&st.runtime), tab.id, tab.url.clone())
    };

    let Some(parsed_origin) = parse_origin(&url).filter(|o| matches!(o.scheme.as_str(), "http" | "https")) else {
        set_status(&state.borrow(), "Password lookup requires an http(s) page");
        return;
    };
    let expected_origin = parsed_origin.as_key();
    let host = password_lookup_key(&parsed_origin);
    if !matches!(mode, PasswordMode::Copy) && !is_secure_for_autofill(&url) {
        set_status(
            &state.borrow(),
            "Refusing password autofill on non-HTTPS page (use :pw copy if needed)",
        );
        return;
    }

    let opts = runtime.options();
    let Some(provider) = passwords::resolve_provider(&opts.password_provider) else {
        let msg = if opts.password_provider.trim().eq_ignore_ascii_case("auto") {
            "No password CLI found (install rbw, pass, keepassxc-cli, secret-tool, or bw; export Firefox about:logins CSV into it)".to_string()
        } else {
            format!(
                "Unknown password_provider '{}' (expected auto, rbw, bw, pass, keepassxc, secret-tool, or custom)",
                opts.password_provider
            )
        };
        set_status(&state.borrow(), &msg);
        return;
    };

    let generation = state.borrow().password_generation;
    start_lookup(
        state,
        passwords::Lookup {
            tab_id,
            generation,
            host,
            origin: expected_origin,
            mode,
            provider,
            db: opts.password_db,
            command: opts.password_command,
        },
        None,
    );
}

fn lookup_target(st: &BrowserState, request: &passwords::Lookup) -> Option<WebView> {
    let tab = st.tabs.get(st.active_index)?;
    let view = tab.view()?;
    let live = view.uri()?;
    if tab.id != request.tab_id
        || st.password_generation != request.generation
        || origin_from_url(&tab.url).as_deref() != Some(&request.origin)
        || origin_from_url(&live).as_deref() != Some(&request.origin)
    {
        return None;
    }
    Some(view)
}

fn confirm_login_save(
    state: &Rc<RefCell<BrowserState>>,
    view: &WebView,
    request: passwords::Lookup,
) {
    let st = state.borrow();
    if request.provider != browser_core::PasswordProvider::Pass {
        set_status(&st, "Saving logins requires pass");
        return;
    }
    if st.window_private || st.tabs[st.active_index].private {
        set_status(&st, "Private tabs cannot save logins");
        return;
    }
    if !WebViewExt::settings(view).is_some_and(|s| s.enables_javascript()) {
        set_status(&st, "Saving logins requires JavaScript");
        return;
    }
    let weak = Rc::downgrade(state);
    eval_isolated_js(view, &passwords::capture_js(&request.origin), move |res| {
        let Some(state) = weak.upgrade() else {
            return;
        };
        if lookup_target(&state.borrow(), &request).is_none() {
            return;
        }
        let Some((username, password)) = res
            .ok()
            .and_then(|v| serde_json::from_str::<(String, String)>(&v.to_str()).ok())
        else {
            set_status(
                &state.borrow(),
                "Expected one visible login form with a username and password",
            );
            return;
        };
        let update = request.mode == PasswordMode::Update;
        let verb = if update { "Update" } else { "Save" };
        let dialog = gtk4::AlertDialog::builder()
            .modal(true)
            .message(format!("{verb} login in pass for {}?", request.host))
            .detail(format!("Account: {}", sanitize_display_text(&username)))
            .buttons(["Cancel", verb])
            .cancel_button(0)
            .default_button(0)
            .build();
        let parent = state.borrow().window.clone();
        glib::spawn_future_local(async move {
            if dialog.choose_future(Some(&parent)).await != Ok(1)
                || lookup_target(&state.borrow(), &request).is_none()
            {
                return;
            }
            let entry = browser_core::PasswordEntry { username, password };
            let result =
                gio::spawn_blocking(move || passwords::save_pass(&request.host, entry, update))
                    .await;
            let msg = match &result {
                Ok(Ok(())) => "Login saved in pass",
                Ok(Err(err)) => err,
                Err(_) => "Password save interrupted",
            };
            set_status(&state.borrow(), msg);
        });
    });
}

fn start_lookup(
    state: &Rc<RefCell<BrowserState>>,
    request: passwords::Lookup,
    account: Option<String>,
) {
    let Some(view) = lookup_target(&state.borrow(), &request) else {
        return;
    };
    if matches!(request.mode, PasswordMode::Save | PasswordMode::Update) {
        confirm_login_save(state, &view, request);
        return;
    }
    set_status(
        &state.borrow(),
        &format!("Looking up credentials for {}...", request.host),
    );
    let weak = Rc::downgrade(state);
    glib::spawn_future_local(async move {
        let (request, reply) = match gio::spawn_blocking(move || {
            let reply = passwords::lookup(&request, account.as_deref());
            (request, reply)
        })
        .await
        {
            Ok(result) => result,
            Err(_) => return,
        };
        let Some(state_ref) = weak.upgrade() else {
            return;
        };
        let Some(wv) = lookup_target(&state_ref.borrow(), &request) else {
            return;
        };
        let entry = match reply {
            Err(err) => {
                set_status(&state_ref.borrow(), &err);
                return;
            }
            Ok(passwords::Reply::Accounts(accounts)) => {
                let picker = {
                    let mut st = state_ref.borrow_mut();
                    if st.mode != Mode::Normal || st.picker.is_visible() {
                        return;
                    }
                    set_mode(&mut st, Mode::Insert);
                    Rc::clone(&st.picker)
                };
                picker.open_accounts(request, accounts);
                return;
            }
            Ok(passwords::Reply::Otp(code)) => {
                if request.mode == PasswordMode::OtpCopy {
                    let st = state_ref.borrow();
                    let copied = copy_secret_with_auto_clear(st.window.clipboard(), code);
                    set_status(
                        &st,
                        if copied {
                            "Copied one-time code (clears in 30s)"
                        } else {
                            "Clipboard copy failed"
                        },
                    );
                } else if WebViewExt::settings(&wv).is_some_and(|s| s.enables_javascript()) {
                    eval_isolated_js(
                        &wv,
                        &passwords::otp_js(&code, &request.origin),
                        move |res| {
                            let filled = res.is_ok_and(|value| value.to_boolean());
                            set_status(
                                &state_ref.borrow(),
                                if filled {
                                    "Filled one-time code"
                                } else {
                                    "No safe one-time code field found"
                                },
                            );
                        },
                    );
                } else {
                    set_status(
                        &state_ref.borrow(),
                        "One-time code fill requires JavaScript",
                    );
                }
                return;
            }
            Ok(passwords::Reply::Login(entry)) => entry,
        };
        let passwords::Lookup {
            mode,
            host,
            origin: expected_origin,
            ..
        } = request;
        let win = state_ref.borrow().window.clone();
        let js_on = WebViewExt::settings(&wv).is_some_and(|s| s.enables_javascript());
        match mode {
            PasswordMode::Copy => {
                let copied = copy_secret_with_auto_clear(win.clipboard(), entry.password);
                if let Ok(st) = state_ref.try_borrow() {
                    if copied {
                        set_status(&st, &format!("Copied password for {host} (clears in 30s)"));
                    } else {
                        set_status(&st, &format!("Failed to copy password for {host}"));
                    }
                }
            }
            PasswordMode::User if entry.username.is_empty() => {
                if let Ok(st) = state_ref.try_borrow() {
                    set_status(&st, &format!("No username found for {host}"));
                }
            }
            PasswordMode::Fill | PasswordMode::User => {
                if !js_on {
                    if let Ok(st) = state_ref.try_borrow() {
                        set_status(&st, "Password autofill requires JavaScript on this tab");
                    }
                    return;
                }
                let script = passwords::autofill_js(&entry, mode, &expected_origin);
                let cb_state = Rc::clone(&state_ref);
                let cb_host = host.clone();
                eval_isolated_js(&wv, &script, move |res| {
                    if let Ok(st) = cb_state.try_borrow() {
                        match res.ok().map(|v| v.to_str().to_string()).as_deref() {
                            Some("filled") if mode == PasswordMode::User => {
                                set_status(&st, &format!("Filled username for {cb_host}"));
                            }
                            Some("filled") => {
                                set_status(&st, &format!("Filled login for {cb_host}"));
                            }
                            Some("origin_changed") => {
                                set_status(
                                    &st,
                                    &format!("Blocked autofill for {cb_host}: page origin changed"),
                                );
                            }
                            Some("cross_origin_form") => {
                                set_status(
                                    &st,
                                    &format!(
                                        "Blocked autofill for {cb_host}: cross-origin form action"
                                    ),
                                );
                            }
                            Some("no_form") => {
                                set_status(&st, "No login field found");
                            }
                            _ => {
                                set_status(&st, "Password fill failed");
                            }
                        }
                    }
                });
            }
            PasswordMode::Save
            | PasswordMode::Update
            | PasswordMode::Otp
            | PasswordMode::OtpCopy
            | PasswordMode::Generate(_)
            | PasswordMode::List => {}
        }
    });
}

fn set_clipboard_text(clipboard: &gtk4::gdk::Clipboard, text: &str) {
    clipboard.set_text(text);
}

fn copy_secret_with_auto_clear(clipboard: gtk4::gdk::Clipboard, secret: String) -> bool {
    let secret_bytes = glib::Bytes::from_owned(secret.into_bytes());
    let utf8_provider =
        gtk4::gdk::ContentProvider::for_bytes("text/plain;charset=utf-8", &secret_bytes);
    let plain_provider = gtk4::gdk::ContentProvider::for_bytes("text/plain", &secret_bytes);
    let hint_provider = gtk4::gdk::ContentProvider::for_bytes(
        "x-kde-passwordManagerHint",
        &glib::Bytes::from_static(b"secret"),
    );
    let provider =
        gtk4::gdk::ContentProvider::new_union(&[utf8_provider, plain_provider, hint_provider]);
    let weak_provider = provider.downgrade();
    if clipboard.set_content(Some(&provider)).is_err() {
        return false;
    }
    glib::timeout_add_local_once(Duration::from_secs(30), move || {
        if clipboard.is_local()
            && let Some(orig) = weak_provider.upgrade()
            && clipboard.content().as_ref() == Some(&orig)
        {
            let _ = clipboard.set_content(None::<&gtk4::gdk::ContentProvider>);
        }
    });
    true
}

fn is_typing_key(chord: &browser_core::KeyChord) -> bool {
    if chord.mods.ctrl || chord.mods.alt || chord.mods.super_key {
        return false;
    }
    matches!(
        chord.key,
        Key::Char(_) | Key::Space | Key::Backspace | Key::Delete
    )
}

fn entry_focused_by(entry: &Entry, focus: Option<&gtk4::Widget>) -> bool {
    focus.is_some_and(|widget| widget == entry || widget.is_ancestor(entry))
}

fn sync_entry_editability(entry: &Entry, editable: bool) {
    entry.set_editable(editable);
    if editable {
        entry.remove_css_class("entry-locked");
    } else {
        entry.add_css_class("entry-locked");
    }
}

fn set_mode(st: &mut BrowserState, mode: Mode) {
    if st.mode == Mode::Command && mode != Mode::Command {
        st.command_menu.clear();
    }
    st.mode = mode;
    st.mode_label.set_text(mode.short_label());
    for cls in theme::MODE_CLASSES {
        st.mode_label.remove_css_class(cls);
    }
    st.mode_label.add_css_class(theme::mode_css_class(mode));
    let insert = mode == Mode::Insert;
    let cmd = mode == Mode::Command;
    let find = mode == Mode::Find;
    sync_entry_editability(&st.picker.entry, insert);
    sync_entry_editability(&st.command_entry, insert || cmd);
    sync_entry_editability(&st.find_entry, insert || find);
    sync_entry_editability(&st.sidebar.search_entry, insert || find);
    st.runtime.set_mode(mode);
}

const TAB_TITLE_MAX_CHARS: usize = 20;

fn format_tab_label(
    index: usize,
    title: &str,
    url: &str,
    container: &ContainerId,
    private: bool,
) -> String {
    let num = index + 1;
    let trimmed_title = title.trim();
    let raw_name = if !trimmed_title.is_empty() && trimmed_title != "New Tab" {
        trimmed_title.to_string()
    } else if let Some(host) = host_from_url(url) {
        host
    } else if !url.trim().is_empty() && url.trim() != "about:blank" {
        url.trim().to_string()
    } else {
        "[No Name]".to_string()
    };
    let name = truncate_chars(&raw_name, TAB_TITLE_MAX_CHARS);
    if private {
        format!("{num} {name} [P]")
    } else if container.as_str() != "default" {
        format!("{num} {name} [{}]", container.as_str())
    } else {
        format!("{num} {name}")
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

fn format_status_buffer(title: &str, url: &str) -> (String, String) {
    let trimmed_url = url.trim();
    let clean_url = if trimmed_url.is_empty() || trimmed_url == "about:blank" {
        "[No Name]"
    } else {
        trimmed_url
    };
    let clean_title = title.trim();
    let tip = if clean_title.is_empty() || clean_title == clean_url {
        clean_url.to_string()
    } else {
        format!("{clean_title}\n{clean_url}")
    };
    (clean_url.to_string(), tip)
}

fn set_status_buffer(st: &BrowserState, title: &str, url: &str) {
    let (text, tip) = format_status_buffer(title, url);
    st.status_buffer_label.set_text(&text);
    st.status_buffer_label.set_tooltip_text(Some(&tip));
}

fn set_status(st: &BrowserState, message: &str) {
    st.status_label.set_text(message);
}

fn focus_active_webview(state: &Rc<RefCell<BrowserState>>) {
    if let Some(wv) = active_webview(state) {
        wv.grab_focus();
    }
}

fn adjust_zoom(state: &Rc<RefCell<BrowserState>>, delta: f64) {
    let next = active_webview(state).map(|wv| (wv.zoom_level() + delta).clamp(MIN_ZOOM, MAX_ZOOM));
    if let Some(next) = next {
        save_and_apply_zoom(state, next);
    }
}

fn eval_isolated_js<F>(wv: &WebView, script: &str, callback: F)
where
    F: FnOnce(Result<webkit6::javascriptcore::Value, webkit6::glib::Error>) + 'static,
{
    wv.evaluate_javascript(
        script,
        Some(ISOLATED_JS_WORLD),
        None,
        None::<&gio::Cancellable>,
        callback,
    );
}

fn run_scroll(state: &Rc<RefCell<BrowserState>>, script: &str) {
    if let Some(wv) = active_webview(state) {
        let script = format!("{script} window.webkit.messageHandlers.scrollPosition.postMessage(Math.round(window.scrollY));");
        eval_isolated_js(&wv, &script, |_| {});
    }
}

fn switch_to_tab_index(state: &Rc<RefCell<BrowserState>>, idx: usize) {
    switch_to_tab_with(state, |_, _| idx);
}

fn switch_to_tab_with(
    state: &Rc<RefCell<BrowserState>>,
    target_idx: impl FnOnce(usize, usize) -> usize,
) {
    cancel_hints_if_active(state);
    clear_link_find_if_active(state);
    {
        let mut st = state.borrow_mut();
        if st.tabs.is_empty() { return; }
        let idx = target_idx(st.active_index, st.tabs.len());
        if idx >= st.tabs.len() { return; }
        st.active_index = idx;
    }
    show_selected_tab(state);
}

fn show_selected_tab(state: &Rc<RefCell<BrowserState>>) {
    let wake = {
        let mut st = state.borrow_mut();
        let wake = hibernation::wake_selected(&mut st);
        rebuild_tab_strip(state, &st);
        sync_active_tab_ui(&mut st);
        wake
    };
    if let Some((id, view, url)) = wake {
        wire_tab_signals(state, id, &view);
        view.load_uri(&url);
    }
    focus_active_webview(state);
    refresh_sidebar_if_open(state);
    persist_session(state);
}

fn spawn_browser_window(state: &Rc<RefCell<BrowserState>>, private: bool) {
    let (app, rt, hist, filters, downloads, session_coord, cid) = {
        let st = state.borrow();
        (
            st.app.clone(),
            Rc::clone(&st.runtime),
            Rc::clone(&st.history),
            Rc::clone(&st.filters),
            Rc::clone(&st.downloads),
            Rc::clone(&st.session_coord),
            st.active_container.clone(),
        )
    };
    let window_id = if private {
        0
    } else {
        session_coord.alloc_window_id()
    };
    open_window(
        &app,
        rt,
        hist,
        filters,
        downloads,
        session_coord,
        window_id,
        cid,
        private,
        None,
        None,
    );
}

fn open_command_bar(state: &Rc<RefCell<BrowserState>>, prefill: &str, select_from: Option<i32>) {
    let (picker, entry) = {
        let mut st = state.borrow_mut();
        set_mode(&mut st, Mode::Command);
        st.find_bar.set_visible(false);
        st.command_bar.set_visible(true);
        st.command_menu.clear();
        st.command_entry.set_text(prefill);
        if select_from.is_none() {
            command_menu::refresh(&mut st);
        }
        (Rc::clone(&st.picker), st.command_entry.clone())
    };
    picker.close();
    entry.grab_focus();
    if let Some(start) = select_from {
        entry.select_region(start, -1);
    } else {
        entry.set_position(-1);
    }
}

fn close_find_bar(state: &Rc<RefCell<BrowserState>>, clear_command_if_focused: bool) {
    let (fc, was_links_only, wv) = {
        let mut st = state.borrow_mut();
        let wv = st.active_view();
        let focus = GtkWindowExt::focus(&st.window);
        let (fc, was_links_only) = if !clear_command_if_focused || entry_focused_by(&st.find_entry, focus.as_ref()) {
            let was_links = st.find_links_only;
            reset_link_find_state(&mut st);
            let fc = if was_links {
                None
            } else {
                wv.as_ref().and_then(WebViewExt::find_controller)
            };
            (fc, was_links)
        } else {
            (None, false)
        };
        if clear_command_if_focused && entry_focused_by(&st.command_entry, focus.as_ref()) {
            st.command_entry.set_text("");
        }
        st.find_bar.set_visible(false);
        set_mode(&mut st, Mode::Normal);
        (fc, was_links_only, wv)
    };
    if was_links_only {
        if let Some(wv) = wv.as_ref() {
            clear_link_find_on_webview(wv);
        }
    } else if let Some(fc) = fc {
        fc.search_finish();
    }
    if let Some(wv) = wv {
        wv.grab_focus();
    }
}

fn navigate_active_tab_checked(
    state: &Rc<RefCell<BrowserState>>,
    target: &str,
    focus_wv: bool,
) {
    let wv = {
        let st = state.borrow();
        st.tabs.get(st.active_index).and_then(Tab::view)
    };
    if should_block_navigation(target) {
        set_status(
            &state.borrow(),
            &format!(
                "Blocked navigation to unsafe scheme: {}",
                sanitize_display_text(target)
            ),
        );
    } else if let Some(wv) = wv {
        wv.load_uri(target);
        if focus_wv {
            wv.grab_focus();
        }
    }
}

fn classify_permission_request(req: &PermissionRequest) -> Option<PermissionKind> {
    if req.is::<NotificationPermissionRequest>() {
        Some(PermissionKind::Notifications)
    } else if req.is::<GeolocationPermissionRequest>() {
        Some(PermissionKind::Geolocation)
    } else if req.is::<UserMediaPermissionRequest>() {
        Some(PermissionKind::Media)
    } else if req.is::<ClipboardPermissionRequest>() {
        Some(PermissionKind::Clipboard)
    } else if req.is::<DeviceInfoPermissionRequest>() {
        Some(PermissionKind::DeviceInfo)
    } else if req.is::<PointerLockPermissionRequest>() {
        Some(PermissionKind::PointerLock)
    } else {
        None
    }
}

fn classify_permission_query_name(name: &str) -> Option<PermissionKind> {
    match name.trim().to_ascii_lowercase().as_str() {
        "geolocation" => Some(PermissionKind::Geolocation),
        "notifications" => Some(PermissionKind::Notifications),
        "microphone" | "camera" | "display-capture" => Some(PermissionKind::Media),
        "clipboard-read" | "clipboard-write" => Some(PermissionKind::Clipboard),
        "pointer-lock" => Some(PermissionKind::PointerLock),
        _ => None,
    }
}

fn permission_request_origin(wv: &WebView, _req: &PermissionRequest) -> Option<String> {
    wv.uri().and_then(|uri| origin_from_url(&uri))
}

fn password_lookup_key(origin: &browser_core::UrlOrigin) -> String {
    match (origin.scheme.as_str(), origin.port) {
        ("https", 443) | ("http", 80) => origin.host.clone(),
        _ => format!("{}:{}", origin.host, origin.port),
    }
}

fn handle_permission_command(state: &Rc<RefCell<BrowserState>>, action: PermAction) {
    let (win, history, url, is_private, last_blocked) = {
        let st = state.borrow();
        let tab = st.tabs.get(st.active_index);
        let url = tab.map(|t| t.url.clone()).unwrap_or_default();
        let is_private = tab.is_some_and(|t| t.private) || st.window_private;
        (
            st.window.clone(),
            Rc::clone(&st.history),
            url,
            is_private,
            st.last_blocked_permission.clone(),
        )
    };

    let Some(host) = origin_from_url(&url) else {
        set_status(&state.borrow(), "Permissions require an http(s) page");
        return;
    };

    match action {
        PermAction::List if is_private => {
            let kinds: Vec<String> = state
                .borrow()
                .private_permissions
                .iter()
                .filter(|(o, _)| o == &host)
                .map(|(_, k)| k.clone())
                .collect();
            if kinds.is_empty() {
                set_status(
                    &state.borrow(),
                    &format!("No temporary allowed permissions for {host}"),
                );
            } else {
                let text = format!(
                    "Temporary allowed permissions for {host} (private):\n\n{}",
                    kinds.join("\n")
                );
                show_text_window(&win, &format!("Permissions ({host})"), &text);
            }
        }
        PermAction::List => match history.list_permissions_for_host(&host) {
            Ok(kinds) if kinds.is_empty() => {
                set_status(&state.borrow(), &format!("No allowed permissions for {host}"));
            }
            Ok(kinds) => {
                let text = format!("Allowed permissions for {host}:\n\n{}", kinds.join("\n"));
                show_text_window(&win, &format!("Permissions ({host})"), &text);
            }
            Err(err) => {
                set_status(&state.borrow(), &format!("Permission list failed: {err}"));
            }
        },
        PermAction::Allow(kind_opt) | PermAction::Deny(kind_opt) => {
            let allowed = matches!(action, PermAction::Allow(_));
            let verb = if allowed { "allow" } else { "deny" };
            let kind = kind_opt.or_else(|| {
                last_blocked
                    .filter(|(blocked_host, _)| blocked_host == &host)
                    .map(|(_, kind)| kind)
            });
            let Some(kind) = kind else {
                set_status(
                    &state.borrow(),
                    &format!("No recently blocked permission for {host} (use :perm {verb} <kind>)"),
                );
                return;
            };
            if is_private {
                {
                    let mut st = state.borrow_mut();
                    let key = (host.clone(), kind.as_str().to_string());
                    if allowed {
                        st.private_permissions.insert(key);
                    } else {
                        st.private_permissions.remove(&key);
                    }
                }
                if kind == PermissionKind::JavaScript
                    && let Some(wv) = active_webview(state)
                    && let Some(settings) = WebViewExt::settings(&wv)
                {
                    set_js_enabled_on_settings(&settings, allowed);
                }
                set_status(
                    &state.borrow(),
                    &format!(
                        "{} {kind} for {host} (private, not persisted)",
                        if allowed { "Allowed" } else { "Denied" }
                    ),
                );
                return;
            }
            match history.set_permission_allowed(&host, kind.as_str(), allowed) {
                Ok(()) if allowed => {
                    if kind == PermissionKind::JavaScript
                        && let Some(wv) = active_webview(state)
                        && let Some(settings) = WebViewExt::settings(&wv)
                    {
                        set_js_enabled_on_settings(&settings, true);
                    }
                    set_status(
                        &state.borrow(),
                        &format!("Allowed {kind} for {host} (reload if needed)"),
                    );
                }
                Ok(()) => {
                    if kind == PermissionKind::JavaScript
                        && let Some(wv) = active_webview(state)
                        && let Some(settings) = WebViewExt::settings(&wv)
                    {
                        set_js_enabled_on_settings(&settings, false);
                    }
                    set_status(&state.borrow(), &format!("Denied {kind} for {host}"));
                }
                Err(err) => {
                    set_status(&state.borrow(), &format!("Permission update failed: {err}"));
                }
            }
        }
    }
}

fn toggle_which_key(state: &Rc<RefCell<BrowserState>>) {
    let (closing, wk, picker, rt, mode) = {
        let st = state.borrow();
        let closing = st.which_key.is_visible() && !st.which_key.is_auto_pending();
        (
            closing,
            Rc::clone(&st.which_key),
            Rc::clone(&st.picker),
            Rc::clone(&st.runtime),
            st.mode,
        )
    };
    if closing {
        wk.close();
        return;
    }
    if picker.is_visible() {
        picker.close();
    }
    let km = rt.keymap();
    let bindings = km.list(mode);
    wk.show(mode, &[], &bindings, false);
}

fn show_text_window(parent: &ApplicationWindow, title: &str, text: &str) {
    let win = ApplicationWindow::builder()
        .transient_for(parent)
        .title(title)
        .default_width(680)
        .default_height(480)
        .build();
    win.add_css_class("nvim-dialog");

    let text_view = TextView::builder()
        .editable(false)
        .monospace(true)
        .build();
    text_view.add_css_class("nvim-textview");
    text_view.buffer().set_text(text);

    let scroll = ScrolledWindow::builder().child(&text_view).build();
    scroll.add_css_class("nvim-scroll");
    win.set_child(Some(&scroll));

    let ctrl = EventControllerKey::new();
    let win_ref = win.clone();
    ctrl.connect_key_pressed(move |_, keyval, _, _| {
        if keyval == gtk4::gdk::Key::Escape {
            win_ref.close();
            return Propagation::Stop;
        }
        Propagation::Proceed
    });
    win.add_controller(ctrl);
    win.present();
}

fn active_tab_is_private(st: &BrowserState) -> bool {
    st.window_private || st.tabs.get(st.active_index).is_some_and(|t| t.private)
}

fn activate_sidebar_row(state: &Rc<RefCell<BrowserState>>, idx: usize) {
    let (entry, active_kind) = {
        let st = state.borrow();
        (st.sidebar.entry_at(idx), st.sidebar.active_kind())
    };
    let Some(entry) = entry else {
        return;
    };
    match entry {
        SidebarEntry::Group { key } => {
            let sidebar = Rc::clone(&state.borrow().sidebar);
            sidebar.toggle_group(&key);
            if let Some(kind) = active_kind {
                render_sidebar(state, kind, false);
                sidebar.select_row_at(idx);
            }
        }
        SidebarEntry::Bookmark(browser_core::BookmarkEntry { url, .. }) | SidebarEntry::History(url) => {
            let sanitized = {
                let st = state.borrow();
                sanitize_for_runtime(&st.runtime, &url)
            };
            navigate_active_tab_checked(state, &sanitized, true);
        }
        SidebarEntry::Mark { name, .. } => marks::jump_mark(state, name),
        SidebarEntry::DownloadDir(dir) => open_download_folder(state, &dir),
        SidebarEntry::Download {
            id,
            dest,
            state: dl_state,
            can_retry,
        } => open_or_retry_download(state, id, &dest, &dl_state, can_retry),
        SidebarEntry::PasswordAction(mode) => {
            handle_password_command(state, mode);
        }
        SidebarEntry::Static => {}
    }
}

fn handle_download_key_action(state: &Rc<RefCell<BrowserState>>, action: DownloadKeyAction) {
    let selected = state.borrow().sidebar.selected_entry();
    let Some((idx, entry)) = selected else {
        return;
    };
    match action {
        DownloadKeyAction::OpenOrRetry => activate_sidebar_row(state, idx),
        DownloadKeyAction::OpenFolder => match entry {
            SidebarEntry::DownloadDir(dir) => open_download_folder(state, &dir),
            SidebarEntry::Download { dest, .. } => {
                let fallback = state.borrow().downloads.downloads_dir();
                let target = if fs::symlink_metadata(&dest)
                    .is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
                {
                    dest
                } else {
                    dest.parent()
                        .map(Path::to_path_buf)
                        .unwrap_or(fallback)
                };
                open_download_folder(state, &target);
            }
            _ => {}
        },
        DownloadKeyAction::Cancel => {
            if let SidebarEntry::Download { id, .. } = entry {
                cancel_download(state, id);
            }
        }
        DownloadKeyAction::Retry => {
            if let SidebarEntry::Download { id, .. } = entry {
                retry_download(state, id);
            }
        }
        DownloadKeyAction::CopyPath => match entry {
            SidebarEntry::DownloadDir(path) | SidebarEntry::Download { dest: path, .. } => {
                copy_download_path(state, &path);
            }
            _ => {}
        },
    }
}

fn open_or_retry_download(
    state: &Rc<RefCell<BrowserState>>,
    id: u64,
    dest: &Path,
    dl_state: &DownloadState,
    can_retry: bool,
) {
    match dl_state {
        DownloadState::Finished => open_download_file(state, dest),
        DownloadState::Active(_) => {
            set_status(&state.borrow(), "Download in progress (press c to cancel)");
        }
        DownloadState::Failed(_) | DownloadState::Cancelled => {
            if can_retry {
                retry_download(state, id);
            } else {
                set_status(
                    &state.borrow(),
                    "Cannot retry this download (no safe http(s) URL)",
                );
            }
        }
    }
}

fn open_download_file(state: &Rc<RefCell<BrowserState>>, path: &Path) {
    let Some(file_name) = path.file_name() else {
        set_status(&state.borrow(), "Refusing to open invalid download path");
        return;
    };
    let file_name_lossy = file_name.to_string_lossy();
    if is_potentially_dangerous_filename(&file_name_lossy) {
        set_status(
            &state.borrow(),
            &format!(
                "Refusing to open executable/script ({}): use O to reveal folder",
                sanitize_display_text(&file_name_lossy)
            ),
        );
        return;
    }
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) => {
            set_status(
                &state.borrow(),
                &format!(
                    "Cannot open download ({}): {err}",
                    sanitize_display_text(&file_name_lossy)
                ),
            );
            return;
        }
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        set_status(
            &state.borrow(),
            "Refusing to open symlink or non-regular file: use O to reveal folder",
        );
        return;
    }
    let win = {
        let st = state.borrow();
        set_status(
            &st,
            &format!("Opening {}", sanitize_display_text(&file_name_lossy)),
        );
        st.window.clone()
    };
    let launcher = FileLauncher::new(Some(&gio::File::for_path(path)));
    let weak_state = Rc::downgrade(state);
    launcher.launch(Some(&win), gio::Cancellable::NONE, move |res| {
        if let Err(err) = res
            && let Some(state_rc) = weak_state.upgrade()
            && let Ok(st) = state_rc.try_borrow()
        {
            set_status(
                &st,
                &format!("Failed to open file: {}", sanitize_display_text(err.message())),
            );
        }
    });
}

fn open_download_folder(state: &Rc<RefCell<BrowserState>>, dir: &Path) {
    let dir_display = sanitize_display_text(&dir.to_string_lossy());
    let meta = match fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(err) => {
            set_status(
                &state.borrow(),
                &format!("Cannot open folder ({dir_display}): {err}"),
            );
            return;
        }
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        set_status(
            &state.borrow(),
            "Refusing to open symlink or non-directory folder path",
        );
        return;
    }
    let win = {
        let st = state.borrow();
        set_status(&st, &format!("Opening folder {dir_display}"));
        st.window.clone()
    };
    let launcher = FileLauncher::new(Some(&gio::File::for_path(dir)));
    let weak_state = Rc::downgrade(state);
    launcher.launch(Some(&win), gio::Cancellable::NONE, move |res| {
        if let Err(err) = res
            && let Some(state_rc) = weak_state.upgrade()
            && let Ok(st) = state_rc.try_borrow()
        {
            set_status(
                &st,
                &format!("Failed to open folder: {}", sanitize_display_text(err.message())),
            );
        }
    });
}

fn cancel_download(state: &Rc<RefCell<BrowserState>>, id: u64) {
    let (tracker, private_only) = {
        let st = state.borrow();
        (Rc::clone(&st.downloads), active_tab_is_private(&st))
    };
    if !tracker.cancel(id, private_only) {
        set_status(&state.borrow(), "Only active downloads can be cancelled");
    }
}

fn retry_download(state: &Rc<RefCell<BrowserState>>, id: u64) {
    let outcome = {
        let mut st = state.borrow_mut();
        let private_only = active_tab_is_private(&st);
        let opts = st.runtime.options();
        let tracker = Rc::clone(&st.downloads);
        let Some((raw_url, dl_private, container)) = tracker.retry_info(id, private_only) else {
            set_status(&st, "Cannot retry this download");
            return;
        };
        let Some(checked_url) = is_safe_http_retry_url(&raw_url) else {
            set_status(&st, "Refusing to retry unsafe download URL");
            return;
        };
        let sanitized = sanitize_navigation_url(&checked_url, opts.strip_tracking, opts.https_only);
        if is_safe_http_retry_url(&sanitized).is_none() {
            set_status(&st, "Refusing to retry blocked download URL");
            return;
        }
        if dl_private {
            let Some(ephemeral) = st.ephemeral_session.clone() else {
                set_status(
                    &st,
                    "Cannot retry private download: no active ephemeral session",
                );
                return;
            };
            (tracker, ephemeral, false, None, sanitized)
        } else {
            let target_container = container.unwrap_or(opts.default_container);
            let (session, is_new_session) = session_for(&mut st, &target_container, false);
            (
                tracker,
                session,
                is_new_session,
                Some(target_container),
                sanitized,
            )
        }
    };
    let (tracker, session, is_new_session, target_container, sanitized) = outcome;
    if is_new_session {
        tracker.hook_session(&session, false, target_container);
    }
    if session.download_uri(&sanitized).is_some() {
        set_status(
            &state.borrow(),
            &format!("Retrying download: {}", sanitize_display_text(&sanitized)),
        );
    } else {
        set_status(&state.borrow(), "Failed to start retry download");
    }
}

fn copy_download_path(state: &Rc<RefCell<BrowserState>>, path: &Path) {
    let text = path.to_string_lossy().into_owned();
    let win = state.borrow().window.clone();
    set_clipboard_text(&win.clipboard(), &text);
    set_status(
        &state.borrow(),
        &format!("Copied {}", sanitize_display_text(&text)),
    );
}

fn set_chrome_fullscreen(state: &Rc<RefCell<BrowserState>>, fullscreen: bool) {
    let close_overlays = {
        let Ok(mut st) = state.try_borrow_mut() else {
            return;
        };
        if st.chrome_fullscreen == fullscreen {
            return;
        }
        st.chrome_fullscreen = fullscreen;
        if fullscreen {
            st.sidebar_was_open = st.sidebar.is_visible();
            let active_url = st
                .tabs
                .get(st.active_index)
                .map(|t| t.url.as_str())
                .unwrap_or("");
            st.fullscreen_banner
                .set_text(&fullscreen_banner_text(active_url));
            st.fullscreen_banner.set_visible(true);
            st.top_bar.set_visible(false);
            st.bottom_bar.set_visible(false);
            st.sidebar.container.set_visible(false);
            Some((Rc::clone(&st.picker), Rc::clone(&st.which_key)))
        } else {
            st.fullscreen_banner.set_visible(false);
            st.top_bar.set_visible(true);
            st.bottom_bar.set_visible(true);
            if st.sidebar_was_open {
                st.sidebar.container.set_visible(true);
                st.sidebar_was_open = false;
            }
            None
        }
    };
    if let Some((picker, which_key)) = close_overlays {
        picker.close();
        which_key.close();
    }
}

fn toggle_sidebar(state: &Rc<RefCell<BrowserState>>, kind: SidebarKind) {
    let (closing, sidebar, wv) = {
        let st = state.borrow();
        let closing = st.sidebar.is_visible() && st.sidebar.active_kind() == Some(kind);
        let wv = st.active_view();
        (closing, Rc::clone(&st.sidebar), wv)
    };
    if closing {
        sidebar.close();
        if let Some(wv) = wv {
            wv.grab_focus();
        }
        return;
    }
    render_sidebar(state, kind, true);
    sidebar.list_box.grab_focus();
}

fn refresh_page_sidebars(state: &Rc<RefCell<BrowserState>>, kind: SidebarKind) {
    let coord = Rc::clone(&state.borrow().session_coord);
    for (_, weak) in coord.windows.borrow().iter() {
        if let Some(window) = weak.upgrade() {
            command_menu::invalidate_pages(&mut window.borrow_mut());
            if window.borrow().sidebar.active_kind() == Some(kind) {
                render_sidebar(&window, kind, false);
            }
        }
    }
}

fn refresh_sidebar_if_open(state: &Rc<RefCell<BrowserState>>) {
    let kind = {
        let st = state.borrow();
        if st.sidebar.is_visible() {
            st.sidebar.active_kind()
        } else {
            None
        }
    };
    if let Some(kind) = kind {
        render_sidebar(state, kind, false);
    }
}

fn render_sidebar(state: &Rc<RefCell<BrowserState>>, kind: SidebarKind, show: bool) {
    let (sidebar, history, downloads, runtime, active_url, include_private_downloads, mark_items) = {
        let st = state.borrow();
        let active = st.tabs.get(st.active_index);
        let url = active.map(|t| t.url.clone()).unwrap_or_default();
        let is_private = active_tab_is_private(&st);
        let mark_items = if kind == SidebarKind::Marks {
            marks::sidebar_items(&st)
        } else {
            Vec::new()
        };
        (
            Rc::clone(&st.sidebar),
            Rc::clone(&st.history),
            Rc::clone(&st.downloads),
            Rc::clone(&st.runtime),
            url,
            is_private,
            mark_items,
        )
    };
    let data = load_sidebar_data(
        &history,
        &downloads,
        &runtime,
        &active_url,
        include_private_downloads,
        mark_items,
        kind,
    );
    if show {
        sidebar.show(kind, data);
    } else {
        sidebar.render(data);
    }
}

fn load_sidebar_data(
    history: &HistoryStore,
    downloads: &DownloadTracker,
    runtime: &BrowserRuntime,
    active_url: &str,
    include_private_downloads: bool,
    mark_items: Vec<MarkSidebarItem>,
    kind: SidebarKind,
) -> SidebarData {
    match kind {
        SidebarKind::Bookmarks => {
            SidebarData::Bookmarks(history.list_bookmarks().unwrap_or_default())
        }
        SidebarKind::History => {
            SidebarData::History(history.deduped_history(SIDEBAR_HISTORY_LIMIT).unwrap_or_default())
        }
        SidebarKind::Marks => SidebarData::Marks(mark_items),
        SidebarKind::Passwords => {
            let opts = runtime.options();
            let resolved_provider =
                passwords::resolve_provider(&opts.password_provider).map(|p| p.as_str());
            SidebarData::Passwords(PasswordSidebarMeta {
                configured_provider: opts.password_provider,
                resolved_provider,
                active_host: parse_origin(active_url)
                    .filter(|o| matches!(o.scheme.as_str(), "http" | "https"))
                    .map(|o| password_lookup_key(&o)),
                db_path: opts.password_db,
                custom_cmd_set: opts
                    .password_command
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty()),
            })
        }
        SidebarKind::Downloads => SidebarData::Downloads {
            dir: downloads.downloads_dir(),
            items: downloads.snapshot(include_private_downloads),
        },
    }
}

fn update_filters_async(state: &Rc<RefCell<BrowserState>>) {
    if FILTERS_UPDATING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        set_status(&state.borrow(), "Filter update already in progress");
        return;
    }
    let (paths, filters) = {
        let st = state.borrow();
        set_status(&st, "Updating adblock filter lists...");
        (st.runtime.paths(), Rc::clone(&st.filters))
    };
    let filters_dir = paths.filters_dir.clone();
    let cache_dir = paths.adblock_cache_dir.clone();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let report = crate::blocking::update_filter_lists(&filters_dir, &cache_dir);
        let _ = tx.send(report);
    });
    let state_ref = Rc::clone(state);
    let reload_dir = paths.filters_dir;
    glib::timeout_add_local(Duration::from_millis(100), move || match rx.try_recv() {
        Ok(report) => {
            FILTERS_UPDATING.store(false, Ordering::Release);
            if report.updated > 0 {
                filters.reload_threat_ws_filters(&reload_dir);
            }
            if let Ok(st) = state_ref.try_borrow() {
                if report.errors.is_empty() {
                    set_status(
                        &st,
                        &format!(
                            "Updated {}/{} filter lists — reload tab to apply",
                            report.updated, report.total
                        ),
                    );
                } else {
                    set_status(
                        &st,
                        &format!(
                            "Updated {}/{} filter lists ({})",
                            report.updated,
                            report.total,
                            report.errors.join("; ")
                        ),
                    );
                }
            }
            glib::ControlFlow::Break
        }
        Err(TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(TryRecvError::Disconnected) => {
            FILTERS_UPDATING.store(false, Ordering::Release);
            glib::ControlFlow::Break
        }
    });
}

fn sanitize_display_text(input: &str) -> String {
    input
        .chars()
        .filter(|ch| !ch.is_control() || *ch == ' ')
        .collect()
}

const MAX_REDIRECT_REWRITES_PER_TAB: usize = 8;
const REDIRECT_LOOP_WINDOW: Duration = Duration::from_secs(5);

fn is_redirect_loop(
    map: &HashMap<u64, VecDeque<(String, Instant)>>,
    tab_id: u64,
    incoming_url: &str,
    now: Instant,
) -> bool {
    map.get(&tab_id).is_some_and(|ring| {
        ring.iter().any(|(prev_incoming, at)| {
            prev_incoming == incoming_url && now.duration_since(*at) < REDIRECT_LOOP_WINDOW
        })
    })
}

fn record_redirect_rewrite(
    map: &mut HashMap<u64, VecDeque<(String, Instant)>>,
    tab_id: u64,
    incoming_url: String,
    now: Instant,
) {
    let ring = map.entry(tab_id).or_default();
    ring.retain(|(_, at)| now.duration_since(*at) < REDIRECT_LOOP_WINDOW);
    while ring.len() >= MAX_REDIRECT_REWRITES_PER_TAB {
        ring.pop_front();
    }
    ring.push_back((incoming_url, now));
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PolicyDecisionOutcome {
    Allow,
    BlockUnsafeScheme,
    BlockPlaintextPost,
    BlockDowngradeLoop,
    OpenSanitizedNewTab(String),
    Rewrite(String),
}

#[allow(clippy::too_many_arguments)]
fn decide_policy_outcome(
    target_url: &str,
    sanitized_url: &str,
    is_new_window: bool,
    has_frame_name: bool,
    nav_type: NavigationType,
    is_post: bool,
    https_only: bool,
    loop_detected: bool,
) -> PolicyDecisionOutcome {
    if should_block_navigation(target_url) {
        return PolicyDecisionOutcome::BlockUnsafeScheme;
    }
    if matches!(
        nav_type,
        NavigationType::FormSubmitted | NavigationType::FormResubmitted
    ) && is_post
    {
        if https_only
            && target_url
                .trim_start()
                .as_bytes()
                .get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"http://"))
            && sanitized_url
                .as_bytes()
                .get(..8)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"https://"))
        {
            return PolicyDecisionOutcome::BlockPlaintextPost;
        }
        return PolicyDecisionOutcome::Allow;
    }
    if is_new_window {
        return if sanitized_url == target_url {
            PolicyDecisionOutcome::Allow
        } else {
            PolicyDecisionOutcome::OpenSanitizedNewTab(sanitized_url.to_string())
        };
    }
    if has_frame_name {
        return PolicyDecisionOutcome::Allow;
    }
    let intercept = matches!(
        nav_type,
        NavigationType::LinkClicked | NavigationType::Other | NavigationType::FormSubmitted
    );
    if !intercept || sanitized_url == target_url {
        return PolicyDecisionOutcome::Allow;
    }
    if loop_detected {
        return PolicyDecisionOutcome::BlockDowngradeLoop;
    }
    PolicyDecisionOutcome::Rewrite(sanitized_url.to_string())
}

fn write_new_private_file(dest: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(dest)?;
    file.write_all(bytes)?;
    Ok(())
}

fn truncate_view_source(bytes: &[u8]) -> String {
    let truncated = bytes.len() > MAX_VIEW_SOURCE_BYTES;
    let slice = if truncated {
        let mut end = MAX_VIEW_SOURCE_BYTES;
        while end > 0 && (bytes[end] & 0xC0) == 0x80 {
            end -= 1;
        }
        &bytes[..end]
    } else {
        bytes
    };
    let mut text = String::from_utf8_lossy(slice).into_owned();
    if truncated {
        text.push_str("\n\n[Truncated at 2 MiB]\n");
    }
    text
}

fn fullscreen_banner_text(url: &str) -> String {
    let origin_label = origin_from_url(url).unwrap_or_else(|| "this page".to_string());
    format!(
        "{} is fullscreen (press Esc or F11 to exit)",
        sanitize_display_text(&origin_label)
    )
}

fn should_block_navigation(target_url: &str) -> bool {
    if target_url.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return true;
    }
    let trimmed = target_url.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.eq_ignore_ascii_case("about:blank") {
        return false;
    }
    !is_http_or_https(trimmed)
}

fn is_http_or_https(url: &str) -> bool {
    origin_from_url(url).is_some()
}

fn is_secure_for_autofill(url: &str) -> bool {
    let Some(origin) = browser_core::parse_origin(url) else {
        return false;
    };
    if origin.scheme == "https" {
        return true;
    }
    origin.scheme == "http"
        && matches!(origin.host.as_str(), "localhost" | "127.0.0.1" | "[::1]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_navigation_branches_and_limits_persisted_urls() {
        let mut nav = Navigation::default();
        nav.commit("https://a.example/");
        nav.commit("https://b.example/");
        nav.pending = Some(Direction::Back);
        nav.commit("https://a.example/");
        assert_eq!(nav.forward, ["https://b.example/"]);
        nav.commit("https://c.example/");
        assert!(nav.forward.is_empty());
        assert_eq!(nav.back, ["https://a.example/"]);
        for i in 0..80 {
            nav.commit(&format!("https://example.com/{i}"));
        }
        assert_eq!(nav.back.len(), 50);
        for url in ["file:///private", "data:text/html,x", "https://user:pass@host/"] {
            assert!(!session_url(url));
        }
    }

    #[test]
    fn enforces_http_scheme_for_hints_and_https_for_autofill() {
        assert!(is_http_or_https("https://example.com/"));
        assert!(is_http_or_https("HTTP://example.com/"));
        assert!(!is_http_or_https("javascript:alert(1)"));
        assert!(!is_http_or_https("file:///etc/passwd"));
        assert!(!is_http_or_https("data:text/html,<script>"));
        assert!(!is_http_or_https("about:blank"));

        assert!(is_secure_for_autofill("https://example.com/login"));
        assert!(is_secure_for_autofill("http://localhost:8080/login"));
        assert!(is_secure_for_autofill("http://127.0.0.1:3000/"));
        assert!(is_secure_for_autofill("http://[::1]:8080/login"));
        assert!(!is_secure_for_autofill("http://evil.example\\@localhost/login"));
        assert!(!is_secure_for_autofill("http://example.com/login"));
        assert!(!is_secure_for_autofill("javascript:alert(1)"));
        assert!(!is_secure_for_autofill("file:///tmp/login.html"));

        assert!(should_block_navigation("javascript:alert(1)"));
        assert!(should_block_navigation("data:text/html,<script>"));
        assert!(should_block_navigation("blob:https://example.com/1"));
        assert!(should_block_navigation("view-source:https://example.com/"));
        assert!(should_block_navigation("ftp://example.com/"));
        assert!(should_block_navigation("file:///etc/passwd"));
        assert!(should_block_navigation("file:///etc/hostname"));
        assert!(should_block_navigation("file:///home/user/doc.html"));
        assert!(should_block_navigation("mailto:test@example.com"));
        assert!(should_block_navigation("tel:5551234"));
        assert!(should_block_navigation("ws://example.com/"));
        assert!(should_block_navigation("https://example.com/\n"));
        assert!(should_block_navigation(""));
        assert!(!should_block_navigation("about:blank"));
        assert!(!should_block_navigation("ABOUT:BLANK"));
        assert!(!should_block_navigation("https://other.example/"));
    }

    #[test]
    fn enforces_policy_rewrites_post_block_loop_guard_and_origin_keys() {
        assert_eq!(
            decide_policy_outcome(
                "file:///etc/hostname",
                "file:///etc/hostname",
                false,
                false,
                NavigationType::Other,
                false,
                true,
                false
            ),
            PolicyDecisionOutcome::BlockUnsafeScheme
        );
        assert_eq!(
            decide_policy_outcome(
                "http://other.example/?utm_source=x",
                "https://other.example/",
                true,
                false,
                NavigationType::LinkClicked,
                false,
                true,
                false
            ),
            PolicyDecisionOutcome::OpenSanitizedNewTab("https://other.example/".to_string())
        );
        assert_eq!(
            decide_policy_outcome(
                "http://other.example/?utm_source=x",
                "https://other.example/",
                false,
                false,
                NavigationType::Other,
                false,
                true,
                false
            ),
            PolicyDecisionOutcome::Rewrite("https://other.example/".to_string())
        );
        assert_eq!(
            decide_policy_outcome(
                "http://other.example/login",
                "https://other.example/login",
                false,
                false,
                NavigationType::FormSubmitted,
                true,
                true,
                false
            ),
            PolicyDecisionOutcome::BlockPlaintextPost
        );
        assert_eq!(
            decide_policy_outcome(
                "http://127.0.0.1:8080/login",
                "http://127.0.0.1:8080/login",
                false,
                false,
                NavigationType::FormSubmitted,
                true,
                true,
                false
            ),
            PolicyDecisionOutcome::Allow
        );
        assert_eq!(
            decide_policy_outcome(
                " http://other.example/login",
                "https://other.example/login",
                false,
                false,
                NavigationType::FormSubmitted,
                true,
                true,
                false
            ),
            PolicyDecisionOutcome::BlockPlaintextPost
        );
        assert_eq!(
            decide_policy_outcome(
                "http://other.example/login",
                "https://other.example/login",
                true,
                false,
                NavigationType::FormSubmitted,
                true,
                true,
                false
            ),
            PolicyDecisionOutcome::BlockPlaintextPost
        );
        assert_eq!(
            decide_policy_outcome(
                "http://localhost/submit?utm_source=x",
                "http://localhost/submit",
                false,
                false,
                NavigationType::FormSubmitted,
                true,
                true,
                false
            ),
            PolicyDecisionOutcome::Allow
        );
        assert_eq!(
            decide_policy_outcome(
                "http://other.example/",
                "https://other.example/",
                false,
                false,
                NavigationType::Other,
                false,
                true,
                true
            ),
            PolicyDecisionOutcome::BlockDowngradeLoop
        );

        assert_eq!(
            decide_policy_outcome(
                "http://other.example/login",
                "https://other.example/login",
                false,
                true,
                NavigationType::FormResubmitted,
                true,
                true,
                false
            ),
            PolicyDecisionOutcome::BlockPlaintextPost
        );
        let mut ring_map: HashMap<u64, VecDeque<(String, Instant)>> = HashMap::new();
        let t0 = Instant::now();
        for i in 0..8 {
            record_redirect_rewrite(
                &mut ring_map,
                1,
                format!("http://hop{i}.example/"),
                t0,
            );
        }
        assert!(is_redirect_loop(
            &ring_map,
            1,
            "http://hop0.example/",
            t0 + Duration::from_secs(1)
        ));
        record_redirect_rewrite(&mut ring_map, 1, "http://hop8.example/".to_string(), t0);
        assert!(!is_redirect_loop(
            &ring_map,
            1,
            "http://hop0.example/",
            t0 + Duration::from_secs(1)
        ));
        assert!(is_redirect_loop(
            &ring_map,
            1,
            "http://hop1.example/",
            t0 + Duration::from_secs(1)
        ));
        assert!(!is_redirect_loop(
            &ring_map,
            1,
            "http://hop1.example/",
            t0 + Duration::from_secs(6)
        ));

        assert_eq!(
            password_lookup_key(&parse_origin("https://example.com:443/").unwrap()),
            "example.com"
        );
        assert_eq!(
            password_lookup_key(&parse_origin("http://localhost:9999/").unwrap()),
            "localhost:9999"
        );
        assert_eq!(
            password_lookup_key(&parse_origin("https://example.com:8443/").unwrap()),
            "example.com:8443"
        );
        assert_eq!(
            password_lookup_key(&parse_origin("http://[::0001]:3000/").unwrap()),
            "[::1]:3000"
        );

        let banner = fullscreen_banner_text("https://evil.example:8443/video");
        assert!(banner.contains("https://evil.example:8443"));
        assert!(banner.contains("Esc"));
        assert!(fullscreen_banner_text("about:blank").contains("this page"));
    }

    #[test]
    fn enforces_save_page_create_new_view_source_cap_and_session_clear_flags() {
        let base = std::env::temp_dir().join(format!("browser-app-win-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let dest = base.join("page.html");
        write_new_private_file(&dest, b"<html>ok</html>").unwrap();
        assert!(write_new_private_file(&dest, b"overwrite").is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&dest).unwrap().permissions().mode() & 0o777, 0o600);
            let victim = base.join("victim.txt");
            fs::write(&victim, b"safe").unwrap();
            let link = base.join("link.html");
            std::os::unix::fs::symlink(&victim, &link).unwrap();
            assert!(write_new_private_file(&link, b"pwn").is_err());
            assert_eq!(fs::read_to_string(&victim).unwrap(), "safe");
        }
        let _ = fs::remove_dir_all(&base);

        let small = b"<html>hello</html>";
        assert_eq!(truncate_view_source(small), "<html>hello</html>");
        let huge = vec![b'a'; MAX_VIEW_SOURCE_BYTES + 128];
        let clipped = truncate_view_source(&huge);
        assert!(clipped.ends_with("[Truncated at 2 MiB]\n"));
        assert!(clipped.len() < huge.len());
        let mut utf8_edge = vec![b'a'; MAX_VIEW_SOURCE_BYTES - 1];
        utf8_edge.extend_from_slice("é".as_bytes());
        assert_eq!(utf8_edge.len(), MAX_VIEW_SOURCE_BYTES + 1);
        let utf8_clipped = truncate_view_source(&utf8_edge);
        assert!(!utf8_clipped.contains('\u{fffd}'));
        assert!(utf8_clipped.ends_with("[Truncated at 2 MiB]\n"));

        let coord = SessionCoordinator::new();
        coord.open_normal_windows.borrow_mut().insert(1);
        assert!(!coord.should_delete_on_close());
        assert!(coord.should_clear_data_on_close());
        coord.open_normal_windows.borrow_mut().insert(2);
        assert!(coord.should_delete_on_close());
        assert!(!coord.should_clear_data_on_close());
        coord.mark_quitting();
        assert!(!coord.should_delete_on_close());
        assert!(coord.should_clear_data_on_close());
    }

    #[test]
    fn formats_tab_labels_and_status_buffer_like_neovim() {
        let default = ContainerId::default();
        let work = ContainerId::new("work").unwrap();

        assert_eq!(
            format_tab_label(0, "New Tab", "about:blank", &default, false),
            "1 [No Name]"
        );
        assert_eq!(
            format_tab_label(1, "", "https://example.com/path", &default, false),
            "2 example.com"
        );
        assert_eq!(
            format_tab_label(2, "YouTube", "https://www.youtube.com/", &work, false),
            "3 YouTube [work]"
        );
        assert_eq!(
            format_tab_label(
                3,
                "A very long browser window title here",
                "https://example.com/",
                &default,
                true
            ),
            "4 A very long browser … [P]"
        );

        assert_eq!(
            format_status_buffer("New Tab", "about:blank"),
            ("[No Name]".to_string(), "New Tab\n[No Name]".to_string())
        );
        assert_eq!(
            format_status_buffer("Example", "https://example.com/"),
            (
                "https://example.com/".to_string(),
                "Example\nhttps://example.com/".to_string()
            )
        );
    }

    #[test]
    fn isolates_private_javascript_permissions_from_regular_db() {
        let opts = browser_core::Options {
            js_enabled: false,
            ..Default::default()
        };
        let history = HistoryStore::open_in_memory().unwrap();
        history
            .set_permission_allowed("https://regular.example:443", "javascript", true)
            .unwrap();
        let mut private_perms = HashSet::new();
        private_perms.insert(("https://private.example:443".to_string(), "javascript".to_string()));

        assert!(js_enabled_for_url(
            &opts,
            &history,
            &private_perms,
            false,
            "https://regular.example/page"
        ));
        assert!(!js_enabled_for_url(
            &opts,
            &history,
            &private_perms,
            true,
            "https://regular.example/page"
        ));
        assert!(js_enabled_for_url(
            &opts,
            &history,
            &private_perms,
            true,
            "https://private.example/page"
        ));
        assert!(!js_enabled_for_url(
            &opts,
            &history,
            &private_perms,
            false,
            "https://private.example/page"
        ));
    }

    #[test]
    fn isolates_private_and_normal_site_zoom() {
        let history = HistoryStore::open_in_memory().unwrap();
        history.set_site_zoom("regular.example", 1.3).unwrap();
        let mut private_zoom = HashMap::new();
        set_private_zoom(&mut private_zoom, "private.example", 1.7);

        assert_eq!(
            zoom_for_url(&history, &private_zoom, false, "https://regular.example/page"),
            1.3
        );
        assert_eq!(
            zoom_for_url(&history, &private_zoom, true, "https://regular.example/page"),
            1.0
        );
        assert_eq!(
            zoom_for_url(&history, &private_zoom, true, "https://private.example/page"),
            1.7
        );
        assert_eq!(
            zoom_for_url(&history, &private_zoom, false, "https://private.example/page"),
            1.0
        );
        assert_eq!(
            zoom_for_url(&history, &private_zoom, false, "https://unknown.example/"),
            1.0
        );
        assert_eq!(
            zoom_for_url(&history, &private_zoom, false, "about:blank"),
            1.0
        );
        assert_eq!(
            zoom_for_url(&history, &private_zoom, true, "file:///tmp/index.html"),
            1.0
        );

        // Private helper clamps, ignores non-finite values, and removes default entries.
        set_private_zoom(&mut private_zoom, "clamped.example", 99.0);
        assert_eq!(
            zoom_for_url(&history, &private_zoom, true, "https://clamped.example/"),
            MAX_ZOOM
        );
        set_private_zoom(&mut private_zoom, "clamped.example", f64::NAN);
        assert_eq!(
            zoom_for_url(&history, &private_zoom, true, "https://clamped.example/"),
            MAX_ZOOM
        );
        set_private_zoom(&mut private_zoom, "private.example", 1.0 + 1e-7);
        assert!(!private_zoom.contains_key("private.example"));
        assert_eq!(
            zoom_for_url(&history, &private_zoom, true, "https://private.example/"),
            1.0
        );

        // Non-finite values injected directly into the map are ignored gracefully.
        private_zoom.insert("bad.example".to_string(), f64::INFINITY);
        assert_eq!(
            zoom_for_url(&history, &private_zoom, true, "https://bad.example/"),
            1.0
        );
    }

    #[test]
    fn clear_unopened_container_dirs_respects_data_and_cache_flags() {
        let base = std::env::temp_dir().join(format!(
            "vim-browser-clear-containers-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let paths = browser_core::XdgPaths::from_base_dirs(
            base.join("config"),
            base.join("data"),
            base.join("cache"),
        );

        let opened_id = ContainerId::new("opened").unwrap();
        let closed_id = ContainerId::new("closed").unwrap();
        let cache_only_id = ContainerId::new("cacheonly").unwrap();
        let opened_dirs = paths.container_dirs(&opened_id);
        let closed_dirs = paths.container_dirs(&closed_id);
        let cache_only_dirs = paths.container_dirs(&cache_only_id);
        let invalid_dir = paths.data_dir.join("containers").join("BAD NAME");
        let symlink_target = base.join("outside");
        let symlink_path = paths.data_dir.join("containers").join("linked");

        for dir in [
            &opened_dirs.data_dir,
            &opened_dirs.cache_dir,
            &closed_dirs.data_dir,
            &closed_dirs.cache_dir,
            &cache_only_dirs.cache_dir,
            &invalid_dir,
            &symlink_target,
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&symlink_target, &symlink_path).unwrap();

        let opened = HashSet::from([opened_id]);

        // Cookies mode: deletes nothing, counts only valid unopened dirs in data_dir.
        assert_eq!(clear_unopened_container_dirs(&paths, &opened, false, false), 1);
        assert!(closed_dirs.data_dir.exists());
        assert!(closed_dirs.cache_dir.exists());
        assert!(cache_only_dirs.cache_dir.exists());
        assert!(opened_dirs.data_dir.exists());
        assert!(invalid_dir.exists());
        assert!(symlink_target.exists());

        // Cache mode: deletes only unopened cache dirs; leaves data dirs and opened cache intact.
        assert_eq!(clear_unopened_container_dirs(&paths, &opened, false, true), 0);
        assert!(closed_dirs.data_dir.exists());
        assert!(!closed_dirs.cache_dir.exists());
        assert!(!cache_only_dirs.cache_dir.exists());
        assert!(opened_dirs.cache_dir.exists());
        assert!(invalid_dir.exists());
        assert!(symlink_target.exists());

        // Recreate closed cache dir to verify All mode removes both unopened data and cache dirs.
        fs::create_dir_all(&closed_dirs.cache_dir).unwrap();
        assert_eq!(clear_unopened_container_dirs(&paths, &opened, true, true), 0);
        assert!(!closed_dirs.data_dir.exists());
        assert!(!closed_dirs.cache_dir.exists());
        assert!(opened_dirs.data_dir.exists());
        assert!(opened_dirs.cache_dir.exists());
        assert!(invalid_dir.exists());
        assert!(symlink_target.exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn formats_clear_status_honestly() {
        assert_eq!(
            format_clear_status("cookies", 2, 0, 2, &[], false),
            "Cleared cookies"
        );
        assert_eq!(
            format_clear_status(
                "cookies",
                1,
                0,
                1,
                &[
                    unopened_containers_note(1, "untouched"),
                    "private tabs untouched".to_string(),
                ],
                false,
            ),
            "Cleared cookies (1 unopened container untouched; private tabs untouched)"
        );
        assert_eq!(
            format_clear_status(
                "cookies",
                0,
                0,
                0,
                &[unopened_containers_note(2, "untouched")],
                false,
            ),
            "Cleared cookies (no active sessions; 2 unopened containers untouched)"
        );
        assert_eq!(
            format_clear_status("cookies", 1, 1, 2, &[], false),
            "Clear cookies incomplete (1/2 sessions cleared; 1 failed)"
        );
        assert_eq!(
            format_clear_status("cache", 0, 0, 1, &[], false),
            "Clear cache incomplete (0/1 sessions cleared; 1 timed out)"
        );
        assert_eq!(
            format_clear_status(
                "browsing data",
                1,
                0,
                1,
                &["DB clear failed: history".to_string()],
                true,
            ),
            "Clear browsing data incomplete (DB clear failed: history)"
        );
    }
}
