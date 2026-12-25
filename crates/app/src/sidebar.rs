use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use browser_core::{
    BookmarkEntry, HistoryEntry, Key, KeyChord, PasswordMode, SidebarKind, fuzzy_score,
    host_from_url,
};
use gtk4::glib::markup_escape_text;
use gtk4::pango::EllipsizeMode;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Entry, Label, ListBox, ListBoxRow, Orientation, ScrolledWindow,
    SelectionMode,
};

use crate::downloads::{DownloadItem, DownloadState};

const SIDEBAR_WIDTH: i32 = 340;
pub const SIDEBAR_HISTORY_LIMIT: usize = 200;

const CYAN: &str = "#67d9f0";
const GREEN: &str = "#a6e32d";
const PURPLE: &str = "#c48dff";
const AMBER: &str = "#fc951e";
const PINK: &str = "#fa2573";
const FG_BRIGHT: &str = "#f2f2f2";
const FG_COMMENT: &str = "#545454";
const FG_PUNCT: &str = "#888888";

const DOWNLOADS_HINT: &str = "o open  O folder  c cancel  r retry  y copy";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadKeyAction {
    OpenOrRetry,
    OpenFolder,
    Cancel,
    Retry,
    CopyPath,
}

/// Maps Vim-style Downloads sidebar keys when focus is on the list rows.
pub fn download_key_action(chord: &KeyChord) -> Option<DownloadKeyAction> {
    if chord.mods.ctrl || chord.mods.alt || chord.mods.super_key {
        return None;
    }
    match (chord.mods.shift, &chord.key) {
        (false, Key::Char('o')) => Some(DownloadKeyAction::OpenOrRetry),
        (true, Key::Char('o')) => Some(DownloadKeyAction::OpenFolder),
        (false, Key::Char('c') | Key::Char('x')) => Some(DownloadKeyAction::Cancel),
        (false, Key::Char('r')) => Some(DownloadKeyAction::Retry),
        (false, Key::Char('y')) => Some(DownloadKeyAction::CopyPath),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PageAction {
    Open,
    NewTab,
    Background,
    Yank,
    Delete,
    Rename,
    Undo,
    Pending(char),
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkSidebarItem {
    pub name: char,
    pub is_local: bool,
    pub url: String,
    pub container: String,
    pub scroll_y: i32,
    pub private: bool,
}

#[derive(Clone)]
pub enum SidebarEntry {
    Group { key: String },
    Bookmark(BookmarkEntry),
    History(String),
    Mark { name: char, url: String },
    DownloadDir(PathBuf),
    Download {
        id: u64,
        dest: PathBuf,
        state: DownloadState,
        can_retry: bool,
    },
    PasswordAction(PasswordMode),
    Static,
}

impl SidebarEntry {
    pub fn url(&self) -> Option<&str> {
        match self {
            Self::Bookmark(bookmark) => Some(&bookmark.url),
            Self::History(url) | Self::Mark { url, .. } => Some(url),
            _ => None,
        }
    }
}

pub struct PasswordSidebarMeta {
    pub configured_provider: String,
    pub resolved_provider: Option<&'static str>,
    pub active_host: Option<String>,
    pub db_path: Option<String>,
    pub custom_cmd_set: bool,
}

pub enum SidebarData {
    Bookmarks(Vec<BookmarkEntry>),
    History(Vec<HistoryEntry>),
    Marks(Vec<MarkSidebarItem>),
    Passwords(PasswordSidebarMeta),
    Downloads {
        dir: PathBuf,
        items: Vec<DownloadItem>,
    },
}

pub struct Sidebar {
    pub container: GtkBox,
    header_label: Label,
    pub close_btn: Button,
    pub search_entry: Entry,
    pub list_box: ListBox,
    pub rename_entry: Entry,
    pub rename_id: Cell<Option<i64>>,
    list_focus: gtk4::EventControllerFocus,
    pending: Cell<Option<(char, Instant)>>,
    footer_label: Label,
    active_kind: Cell<Option<SidebarKind>>,
    collapsed_groups: RefCell<HashSet<String>>,
    entries: RefCell<Vec<SidebarEntry>>,
}

impl Sidebar {
    pub fn new() -> Rc<Self> {
        let container = GtkBox::new(Orientation::Vertical, 0);
        container.add_css_class("sidebar");
        container.set_size_request(SIDEBAR_WIDTH, -1);
        container.set_visible(false);

        let header_row = GtkBox::new(Orientation::Horizontal, 6);
        header_row.add_css_class("sidebar-header");

        let header_label = Label::new(None);
        header_label.set_halign(Align::Start);
        header_label.set_hexpand(true);
        header_label.set_ellipsize(EllipsizeMode::End);

        let close_btn = Button::with_label("×");
        close_btn.add_css_class("sidebar-close");
        close_btn.set_has_frame(false);
        close_btn.set_tooltip_text(Some("Close sidebar (q / Esc)"));

        header_row.append(&header_label);
        header_row.append(&close_btn);

        let search_row = GtkBox::new(Orientation::Horizontal, 0);
        search_row.add_css_class("sidebar-search");
        let search_prefix = Label::new(Some("/"));
        search_prefix.add_css_class("sidebar-search-prefix");
        let search_entry = Entry::builder().hexpand(true).build();
        search_entry.set_has_frame(false);
        search_entry.set_tooltip_text(Some("Filter tree (press / to search, Enter to select)"));
        search_entry.add_css_class("nvim-cmdline");
        search_entry.set_editable(false);
        search_row.append(&search_prefix);
        search_row.append(&search_entry);

        let rename_entry = Entry::builder()
            .placeholder_text("Bookmark title")
            .max_length(browser_core::history::MAX_BOOKMARK_TITLE_LEN as i32)
            .visible(false)
            .build();
        rename_entry.add_css_class("nvim-cmdline");

        let list_box = ListBox::new();
        let list_focus = gtk4::EventControllerFocus::new();
        list_box.add_controller(list_focus.clone());
        list_box.set_focusable(true);
        list_box.add_css_class("sidebar-list");
        list_box.set_selection_mode(SelectionMode::Single);
        list_box.set_activate_on_single_click(true);

        let scroll = ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .vexpand(true)
            .child(&list_box)
            .build();
        scroll.add_css_class("nvim-scroll");

        let footer_label = Label::new(None);
        footer_label.add_css_class("sidebar-footer");
        footer_label.set_halign(Align::Start);
        footer_label.set_hexpand(true);
        footer_label.set_ellipsize(EllipsizeMode::End);
        footer_label.set_visible(false);

        container.append(&header_row);
        container.append(&search_row);
        container.append(&rename_entry);
        container.append(&scroll);
        container.append(&footer_label);

        let sidebar = Rc::new(Self {
            container,
            header_label,
            close_btn,
            search_entry,
            list_box,
            rename_entry,
            rename_id: Cell::new(None),
            list_focus,
            pending: Cell::new(None),
            footer_label,
            active_kind: Cell::new(None),
            collapsed_groups: RefCell::new(HashSet::new()),
            entries: RefCell::new(Vec::new()),
        });
        let weak = Rc::downgrade(&sidebar);
        sidebar.list_box.connect_row_selected(move |_, _| {
            if let Some(sidebar) = weak.upgrade() {
                sidebar.pending.set(None);
            }
        });
        let weak = Rc::downgrade(&sidebar);
        sidebar.list_focus.connect_leave(move |_| {
            if let Some(sidebar) = weak.upgrade() {
                sidebar.pending.set(None);
            }
        });
        sidebar
    }

    pub fn page_action(&self, chord: &KeyChord) -> Option<PageAction> {
        let pending = self
            .pending
            .take()
            .filter(|(_, at)| at.elapsed() < Duration::from_millis(1500));
        if !self.list_focus.contains_focus()
            || !chord.mods.is_empty()
            || !matches!(
                self.active_kind(),
                Some(SidebarKind::Bookmarks | SidebarKind::History | SidebarKind::Marks)
            )
        {
            return None;
        }
        Some(match chord.key {
            Key::Char('o') => PageAction::Open,
            Key::Char('t') => PageAction::NewTab,
            Key::Char('v') => PageAction::Background,
            Key::Char('r') => PageAction::Rename,
            Key::Char('u') => PageAction::Undo,
            Key::Char(key @ ('d' | 'y')) => {
                if pending.is_some_and(|(previous, _)| previous == key) {
                    if key == 'd' {
                        PageAction::Delete
                    } else {
                        PageAction::Yank
                    }
                } else {
                    self.pending.set(Some((key, Instant::now())));
                    PageAction::Pending(key)
                }
            }
            Key::Escape if pending.is_some() => PageAction::Cancel,
            _ => return None,
        })
    }

    pub fn active_kind(&self) -> Option<SidebarKind> {
        self.active_kind.get()
    }

    pub fn is_visible(&self) -> bool {
        self.container.is_visible()
    }

    pub fn close(&self) {
        self.active_kind.set(None);
        self.container.set_visible(false);
        self.footer_label.set_visible(false);
        self.search_entry.set_text("");
        self.clear_rows();
        self.entries.borrow_mut().clear();
    }

    pub fn show(&self, kind: SidebarKind, data: SidebarData) {
        self.active_kind.set(Some(kind));
        self.render(data);
        self.container.set_visible(true);
        self.select_first_activatable();
    }

    pub fn entry_at(&self, row_idx: usize) -> Option<SidebarEntry> {
        self.entries.borrow().get(row_idx).cloned()
    }

    pub fn selected_entry(&self) -> Option<(usize, SidebarEntry)> {
        let row = self.list_box.selected_row()?;
        let idx = usize::try_from(row.index()).ok()?;
        let entry = self.entry_at(idx)?;
        Some((idx, entry))
    }

    pub fn select_row_at(&self, idx: usize) {
        if let Ok(i) = i32::try_from(idx)
            && let Some(row) = self.list_box.row_at_index(i)
            && row.is_activatable()
        {
            self.list_box.select_row(Some(&row));
            row.grab_focus();
        }
    }

    pub fn select_url(&self, url: &str) {
        let index = self
            .entries
            .borrow()
            .iter()
            .position(|e| e.url() == Some(url));
        if let Some(index) = index {
            self.select_row_at(index);
        }
    }

    pub fn select_first_activatable(&self) {
        let entries = self.entries.borrow();
        if let Some(idx) = entries
            .iter()
            .position(|e| !matches!(e, SidebarEntry::Static))
            && let Ok(i) = i32::try_from(idx)
            && let Some(row) = self.list_box.row_at_index(i)
        {
            self.list_box.select_row(Some(&row));
        }
    }

    pub fn select_first_leaf(&self) {
        let idx = {
            let entries = self.entries.borrow();
            entries
                .iter()
                .position(|e| !matches!(e, SidebarEntry::Static | SidebarEntry::Group { .. }))
                .or_else(|| entries.iter().position(|e| !matches!(e, SidebarEntry::Static)))
        };
        if let Some(idx) = idx
            && let Ok(i) = i32::try_from(idx)
            && let Some(row) = self.list_box.row_at_index(i)
        {
            self.list_box.select_row(Some(&row));
        }
    }

    pub fn move_selection(&self, delta: i32, focus_row: bool) {
        let indices: Vec<i32> = self
            .entries
            .borrow()
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                if matches!(e, SidebarEntry::Static) {
                    None
                } else {
                    i32::try_from(i).ok()
                }
            })
            .collect();
        if indices.is_empty() {
            return;
        }
        let current = self.list_box.selected_row().map(|r| r.index());
        let next_pos = match current.and_then(|c| indices.iter().position(|&x| x == c)) {
            Some(pos) => {
                if delta >= 0 {
                    (pos + 1).min(indices.len() - 1)
                } else {
                    pos.saturating_sub(1)
                }
            }
            None => {
                if delta >= 0 {
                    0
                } else {
                    indices.len() - 1
                }
            }
        };
        if let Some(row) = self.list_box.row_at_index(indices[next_pos]) {
            self.list_box.select_row(Some(&row));
            if focus_row {
                row.grab_focus();
            }
        }
    }

    pub fn toggle_group(&self, key: &str) {
        let mut collapsed = self.collapsed_groups.borrow_mut();
        if !collapsed.remove(key) {
            collapsed.insert(key.to_string());
        }
    }

    pub fn collapse_group(&self, key: &str) -> bool {
        self.collapsed_groups.borrow_mut().insert(key.to_string())
    }

    pub fn render(&self, data: SidebarData) {
        self.pending.set(None);
        let had_focus = self.list_focus.contains_focus();
        let selected = self.selected_entry();
        let prev_mark = selected.as_ref().and_then(|(_, entry)| match entry {
            SidebarEntry::Mark { name, .. } => Some(*name),
            _ => None,
        });
        let prev_url = selected.as_ref().and_then(|(_, entry)| match entry {
            SidebarEntry::Mark { .. } => None,
            _ => entry.url(),
        });
        let prev_idx = selected.as_ref().map(|(idx, _)| *idx);
        self.clear_rows();
        let mut entries = Vec::new();
        let collapsed = self.collapsed_groups.borrow();
        let raw_query = self.search_entry.text().to_string();
        let query = raw_query.trim();

        let hint = match &data {
            SidebarData::Bookmarks(_) => {
                "o open  t tab  v background  yy copy\ndd delete  u undo  r rename"
            }
            SidebarData::History(_) => {
                "o open  t tab  v background  yy copy\ndd remove visits to this URL"
            }
            SidebarData::Marks(_) => "o / Enter jump  yy copy  dd delete  / filter",
            SidebarData::Downloads { .. } => DOWNLOADS_HINT,
            SidebarData::Passwords(_) => "",
        };
        self.footer_label.set_markup(&span(FG_COMMENT, false, hint));
        self.footer_label.set_visible(!hint.is_empty());
        match data {
            SidebarData::Bookmarks(items) => {
                let filtered: Vec<&BookmarkEntry> = items
                    .iter()
                    .filter(|b| matches_query(query, &b.title, &b.url))
                    .collect();
                let header = format_section_header("bookmarks", filtered.len(), items.len(), query);
                self.header_label.set_markup(&span(PURPLE, true, &header));
                let groups = group_bookmarks_by_host(&filtered);
                if groups.is_empty() {
                    self.append_empty_row(
                        &mut entries,
                        query,
                        "No bookmarks yet (press Ctrl+d)",
                        "No matching bookmarks",
                    );
                } else {
                    for (host, list) in groups {
                        let key = format!("b:{host}");
                        let is_collapsed = query.is_empty() && collapsed.contains(&key);
                        self.append_group_row(
                            &mut entries,
                            key,
                            is_collapsed,
                            &host,
                            PURPLE,
                            list.len(),
                            AMBER,
                        );
                        if !is_collapsed {
                            let last_idx = list.len().saturating_sub(1);
                            for (i, bm) in list.iter().enumerate() {
                                let branch = if i == last_idx { "└─" } else { "├─" };
                                let title = display_title(&bm.title, &bm.url);
                                let markup = format!(
                                    "  {} {}",
                                    span(FG_COMMENT, false, branch),
                                    span(GREEN, false, title),
                                );
                                self.append_row(
                                    &markup,
                                    SidebarEntry::Bookmark((*bm).clone()),
                                    &mut entries,
                                    true,
                                );
                            }
                        }
                    }
                }
            }
            SidebarData::History(items) => {
                let filtered: Vec<&HistoryEntry> = items
                    .iter()
                    .filter(|h| matches_query(query, &h.title, &h.url))
                    .collect();
                let header = format_section_header("history", filtered.len(), items.len(), query);
                self.header_label.set_markup(&span(PURPLE, true, &header));
                let now = unix_now();
                let groups = group_history_by_recency(&filtered, now);
                if groups.is_empty() {
                    self.append_empty_row(
                        &mut entries,
                        query,
                        "No history yet",
                        "No matching history",
                    );
                } else {
                    for (bucket, list) in groups {
                        let key = format!("h:{bucket}");
                        let is_collapsed = query.is_empty() && collapsed.contains(&key);
                        self.append_group_row(
                            &mut entries,
                            key,
                            is_collapsed,
                            bucket,
                            AMBER,
                            list.len(),
                            FG_COMMENT,
                        );
                        if !is_collapsed {
                            let last_idx = list.len().saturating_sub(1);
                            for (i, h) in list.iter().enumerate() {
                                let branch = if i == last_idx { "└─" } else { "├─" };
                                let title = display_title(&h.title, &h.url);
                                let host = host_from_url(&h.url).unwrap_or_default();
                                let markup = if host.is_empty() || title == host {
                                    format!(
                                        "  {} {}",
                                        span(FG_COMMENT, false, branch),
                                        span(FG_BRIGHT, false, title),
                                    )
                                } else {
                                    format!(
                                        "  {} {}  {}",
                                        span(FG_COMMENT, false, branch),
                                        span(FG_BRIGHT, false, title),
                                        span(CYAN, false, &host),
                                    )
                                };
                                self.append_row(
                                    &markup,
                                    SidebarEntry::History(h.url.clone()),
                                    &mut entries,
                                    true,
                                );
                            }
                        }
                    }
                }
            }
            SidebarData::Marks(items) => {
                let filtered: Vec<&MarkSidebarItem> = items
                    .iter()
                    .filter(|m| matches_mark_query(query, m))
                    .collect();
                let header = format_section_header("marks", filtered.len(), items.len(), query);
                self.header_label.set_markup(&span(PURPLE, true, &header));
                let local: Vec<&MarkSidebarItem> =
                    filtered.iter().copied().filter(|m| m.is_local).collect();
                let global: Vec<&MarkSidebarItem> =
                    filtered.iter().copied().filter(|m| !m.is_local).collect();
                if local.is_empty() && global.is_empty() {
                    self.append_empty_row(
                        &mut entries,
                        query,
                        "No marks set (use ma-z or mA-Z)",
                        "No matching marks",
                    );
                } else {
                    for (key, label, color, list) in [
                        ("m:local", "local", AMBER, local),
                        ("m:global", "global", PURPLE, global),
                    ] {
                        if list.is_empty() {
                            continue;
                        }
                        let is_collapsed = query.is_empty() && collapsed.contains(key);
                        self.append_group_row(
                            &mut entries,
                            key.to_string(),
                            is_collapsed,
                            label,
                            color,
                            list.len(),
                            FG_COMMENT,
                        );
                        if !is_collapsed {
                            let last_idx = list.len().saturating_sub(1);
                            for (i, mark) in list.iter().enumerate() {
                                let branch = if i == last_idx { "└─" } else { "├─" };
                                let meta = if mark.is_local {
                                    format!("y={}", mark.scroll_y)
                                } else if mark.private {
                                    format!("private [{}] y={}", mark.container, mark.scroll_y)
                                } else {
                                    format!("[{}] y={}", mark.container, mark.scroll_y)
                                };
                                let host = host_from_url(&mark.url)
                                    .unwrap_or_else(|| mark.url.clone());
                                let markup = format!(
                                    "  {} {}  {}  {}",
                                    span(FG_COMMENT, false, branch),
                                    span(CYAN, true, &format!("`{}", mark.name)),
                                    span(AMBER, false, &meta),
                                    span(FG_BRIGHT, false, &host),
                                );
                                self.append_row(
                                    &markup,
                                    SidebarEntry::Mark {
                                        name: mark.name,
                                        url: mark.url.clone(),
                                    },
                                    &mut entries,
                                    true,
                                );
                            }
                        }
                    }
                }
            }
            SidebarData::Passwords(meta) => {
                self.header_label
                    .set_markup(&span(PURPLE, true, "passwords (masked)"));
                self.append_row(
                    &format!("{} {}", span(FG_PUNCT, false, "▾"), span(AMBER, true, "status")),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                let resolved = meta.resolved_provider.unwrap_or("none");
                let host = meta.active_host.as_deref().unwrap_or("none");
                let db = meta.db_path.as_deref().unwrap_or("none");
                let custom = if meta.custom_cmd_set {
                    "configured"
                } else {
                    "none"
                };
                for (branch, key, value, val_color) in [
                    ("├─", "provider  ", meta.configured_provider.as_str(), GREEN),
                    ("├─", "resolved  ", resolved, GREEN),
                    ("├─", "host      ", host, CYAN),
                    ("├─", "db        ", db, FG_PUNCT),
                    ("├─", "custom    ", custom, FG_PUNCT),
                    ("└─", "secret    ", "•••••••• (masked)", FG_COMMENT),
                ] {
                    self.append_row(
                        &format!(
                            "  {} {} {}",
                            span(FG_COMMENT, false, branch),
                            span(CYAN, false, key),
                            span(val_color, false, value),
                        ),
                        SidebarEntry::Static,
                        &mut entries,
                        false,
                    );
                }

                self.append_row(
                    &format!("{} {}", span(FG_PUNCT, false, "▾"), span(PURPLE, true, "actions")),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                let actions = [
                    (":pw fill", "autofill login", PasswordMode::Fill),
                    (":pw user", "autofill username", PasswordMode::User),
                    (":pw copy", "copy (30s clear)", PasswordMode::Copy),
                    (":pw otp", "fill one-time code", PasswordMode::Otp),
                    (":pw otp copy", "copy one-time code", PasswordMode::OtpCopy),
                    (":pw save", "save new login in pass", PasswordMode::Save),
                    (":pw update", "update login in pass", PasswordMode::Update),
                    (":pw gen 16", "generate password", PasswordMode::Generate(None)),
                ];
                let matching: Vec<_> = actions
                    .into_iter()
                    .filter(|(cmd, desc, _)| {
                        query.is_empty()
                            || fuzzy_score(query, cmd).is_some()
                            || fuzzy_score(query, desc).is_some()
                    })
                    .collect();
                let last_idx = matching.len().saturating_sub(1);
                for (i, (cmd_label, desc, mode)) in matching.into_iter().enumerate() {
                    let branch = if i == last_idx { "└─" } else { "├─" };
                    let markup = format!(
                        "  {} {}  {}",
                        span(FG_COMMENT, false, branch),
                        span(GREEN, false, cmd_label),
                        span(FG_COMMENT, false, desc),
                    );
                    self.append_row(
                        &markup,
                        SidebarEntry::PasswordAction(mode),
                        &mut entries,
                        true,
                    );
                }
            }
            SidebarData::Downloads { dir, items } => {
                let filtered: Vec<&DownloadItem> = items
                    .iter()
                    .filter(|d| matches_query(query, &d.filename, &d.dest.to_string_lossy()))
                    .collect();
                let header = format_section_header("downloads", filtered.len(), items.len(), query);
                self.header_label.set_markup(&span(PURPLE, true, &header));
                let dir_str = dir.to_string_lossy();
                self.append_row(
                    &format!(
                        "{} {}",
                        span(CYAN, false, "dir"),
                        span(FG_PUNCT, false, &dir_str),
                    ),
                    SidebarEntry::DownloadDir(dir.clone()),
                    &mut entries,
                    true,
                );
                let groups = group_downloads_by_state(&filtered);
                if groups.is_empty() {
                    self.append_empty_row(
                        &mut entries,
                        query,
                        "No downloads yet",
                        "No matching downloads",
                    );
                } else {
                    for (bucket, list) in groups {
                        let key = format!("d:{bucket}");
                        let is_collapsed = query.is_empty() && collapsed.contains(&key);
                        let bucket_color = match bucket {
                            "active" => AMBER,
                            "finished" => GREEN,
                            "failed" => PINK,
                            _ => FG_PUNCT,
                        };
                        self.append_group_row(
                            &mut entries,
                            key,
                            is_collapsed,
                            bucket,
                            bucket_color,
                            list.len(),
                            FG_COMMENT,
                        );
                        if !is_collapsed {
                            let last_idx = list.len().saturating_sub(1);
                            for (i, item) in list.iter().enumerate() {
                                let branch = if i == last_idx { "└─" } else { "├─" };
                                let badge = match &item.state {
                                    DownloadState::Active(pct) => {
                                        span(AMBER, true, &format!("[{pct:>3}%]"))
                                    }
                                    DownloadState::Finished => span(GREEN, true, "[done]"),
                                    DownloadState::Cancelled => span(FG_PUNCT, true, "[canc]"),
                                    DownloadState::Failed(_) => span(PINK, true, "[fail]"),
                                };
                                let extra = match &item.state {
                                    DownloadState::Failed(err) => {
                                        format!("  {}", span(PINK, false, err))
                                    }
                                    _ => String::new(),
                                };
                                let markup = format!(
                                    "  {} {} {}{}",
                                    span(FG_COMMENT, false, branch),
                                    badge,
                                    span(FG_BRIGHT, false, &item.filename),
                                    extra,
                                );
                                self.append_row(
                                    &markup,
                                    SidebarEntry::Download {
                                        id: item.id,
                                        dest: item.dest.clone(),
                                        state: item.state.clone(),
                                        can_retry: item.can_retry,
                                    },
                                    &mut entries,
                                    true,
                                );
                            }
                        }
                    }
                }
            }
        }

        drop(collapsed);
        let prev_idx = prev_mark
            .and_then(|name| {
                entries
                    .iter()
                    .position(|e| matches!(e, SidebarEntry::Mark { name: n, .. } if *n == name))
            })
            .or_else(|| {
                prev_url.and_then(|url| entries.iter().position(|e| e.url() == Some(url)))
            })
            .or_else(|| prev_idx.map(|i| i.min(entries.len().saturating_sub(1))));
        *self.entries.borrow_mut() = entries;

        if let Some(idx) = prev_idx
            && self
                .entries
                .borrow()
                .get(idx)
                .is_some_and(|e| !matches!(e, SidebarEntry::Static))
            && let Ok(i) = i32::try_from(idx)
            && let Some(row) = self.list_box.row_at_index(i)
        {
            self.list_box.select_row(Some(&row));
        } else if !query.is_empty() {
            self.select_first_leaf();
        }
        if had_focus {
            self.focus_selection();
        }
    }

    pub fn focus_selection(&self) {
        if let Some(row) = self.list_box.selected_row() {
            row.grab_focus();
        } else {
            self.list_box.grab_focus();
        }
    }

    fn append_empty_row(
        &self,
        entries: &mut Vec<SidebarEntry>,
        query: &str,
        empty_msg: &str,
        no_match_msg: &str,
    ) {
        let msg = if query.is_empty() { empty_msg } else { no_match_msg };
        self.append_row(&span(FG_COMMENT, false, msg), SidebarEntry::Static, entries, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn append_group_row(
        &self,
        entries: &mut Vec<SidebarEntry>,
        key: String,
        is_collapsed: bool,
        label: &str,
        label_color: &str,
        count: usize,
        count_color: &str,
    ) {
        let glyph = if is_collapsed { "▸" } else { "▾" };
        let group_markup = format!(
            "{} {} {}",
            span(FG_PUNCT, false, glyph),
            span(label_color, true, label),
            span(count_color, false, &format!("({count})")),
        );
        self.append_row(&group_markup, SidebarEntry::Group { key }, entries, true);
    }

    fn append_row(
        &self,
        markup: &str,
        entry: SidebarEntry,
        entries: &mut Vec<SidebarEntry>,
        activatable: bool,
    ) {
        let label = Label::new(None);
        label.set_markup(markup);
        label.set_halign(Align::Start);
        label.set_hexpand(true);
        label.set_ellipsize(EllipsizeMode::End);
        label.set_margin_start(4);
        label.set_margin_end(4);
        label.set_margin_top(1);
        label.set_margin_bottom(1);

        let row = ListBoxRow::new();
        row.set_activatable(activatable);
        row.set_selectable(activatable);
        match &entry {
            SidebarEntry::Group { .. } => row.add_css_class("sidebar-group"),
            SidebarEntry::Bookmark(BookmarkEntry { url, .. })
            | SidebarEntry::History(url)
            | SidebarEntry::Mark { url, .. } => {
                row.add_css_class("sidebar-leaf");
                row.set_tooltip_text(Some(url));
            }
            SidebarEntry::DownloadDir(dir) => {
                row.add_css_class("sidebar-leaf");
                row.set_tooltip_text(Some(&format!(
                    "o/Enter/O open folder  y copy\n{}",
                    dir.display()
                )));
            }
            SidebarEntry::Download {
                dest,
                state,
                can_retry,
                ..
            } => {
                row.add_css_class("sidebar-leaf");
                let hint = match state {
                    DownloadState::Active(_) => "c/x cancel  O folder  y copy",
                    DownloadState::Finished => "o/Enter open  O folder  y copy",
                    DownloadState::Failed(_) | DownloadState::Cancelled if *can_retry => {
                        "o/r retry  O folder  y copy"
                    }
                    DownloadState::Failed(_) | DownloadState::Cancelled => "O folder  y copy",
                };
                row.set_tooltip_text(Some(&format!("{hint}\n{}", dest.display())));
            }
            SidebarEntry::PasswordAction(_) => row.add_css_class("sidebar-leaf"),
            SidebarEntry::Static => row.add_css_class("sidebar-static"),
        }
        row.set_child(Some(&label));
        self.list_box.append(&row);
        entries.push(entry);
    }

    fn clear_rows(&self) {
        while let Some(child) = self.list_box.first_child() {
            self.list_box.remove(&child);
        }
    }
}

fn span(color: &str, bold: bool, text: &str) -> String {
    let escaped = markup_escape_text(text);
    if bold {
        format!("<span foreground=\"{color}\" weight=\"bold\">{escaped}</span>")
    } else {
        format!("<span foreground=\"{color}\">{escaped}</span>")
    }
}

fn display_title<'a>(title: &'a str, url: &'a str) -> &'a str {
    let trimmed = title.trim();
    if trimmed.is_empty() { url } else { trimmed }
}

fn format_section_header(label: &str, filtered: usize, total: usize, query: &str) -> String {
    if query.is_empty() {
        format!("{label} ({total})")
    } else {
        format!("{label} ({filtered}/{total})")
    }
}

fn matches_query(query: &str, primary: &str, secondary: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    fuzzy_score(query, primary).is_some() || fuzzy_score(query, secondary).is_some()
}

fn matches_mark_query(query: &str, item: &MarkSidebarItem) -> bool {
    if query.is_empty() {
        return true;
    }
    if query.len() == 1 && query.as_bytes()[0].is_ascii_alphabetic() {
        return query.starts_with(item.name);
    }
    let meta = format!("`{} {} y={}", item.name, item.container, item.scroll_y);
    matches_query(query, &meta, &item.url)
}

fn group_bookmarks_by_host<'a>(
    items: &[&'a BookmarkEntry],
) -> BTreeMap<String, Vec<&'a BookmarkEntry>> {
    let mut map: BTreeMap<String, Vec<&'a BookmarkEntry>> = BTreeMap::new();
    for item in items {
        let host = host_from_url(&item.url).unwrap_or_else(|| "other".to_string());
        map.entry(host).or_default().push(item);
    }
    map
}

fn group_history_by_recency<'a>(
    items: &[&'a HistoryEntry],
    now: i64,
) -> Vec<(&'static str, Vec<&'a HistoryEntry>)> {
    let mut last_hour = Vec::new();
    let mut today = Vec::new();
    let mut this_week = Vec::new();
    let mut older = Vec::new();

    for item in items {
        let age = now.saturating_sub(item.visited_at);
        if age < 3600 {
            last_hour.push(*item);
        } else if age < 86_400 {
            today.push(*item);
        } else if age < 7 * 86_400 {
            this_week.push(*item);
        } else {
            older.push(*item);
        }
    }

    let mut out = Vec::new();
    for (name, list) in [
        ("last_hour", last_hour),
        ("today", today),
        ("this_week", this_week),
        ("older", older),
    ] {
        if !list.is_empty() {
            out.push((name, list));
        }
    }
    out
}

fn group_downloads_by_state<'a>(
    items: &[&'a DownloadItem],
) -> Vec<(&'static str, Vec<&'a DownloadItem>)> {
    let mut active = Vec::new();
    let mut finished = Vec::new();
    let mut failed = Vec::new();
    let mut cancelled = Vec::new();
    for item in items {
        match item.state {
            DownloadState::Active(_) => active.push(*item),
            DownloadState::Finished => finished.push(*item),
            DownloadState::Failed(_) => failed.push(*item),
            DownloadState::Cancelled => cancelled.push(*item),
        }
    }
    let mut out = Vec::new();
    for (name, list) in [
        ("active", active),
        ("finished", finished),
        ("failed", failed),
        ("cancelled", cancelled),
    ] {
        if !list.is_empty() {
            out.push((name, list));
        }
    }
    out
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
    fn groups_and_filters_bookmarks_history_and_downloads() {
        let bms = [
            BookmarkEntry {
                id: 1,
                url: "https://example.com/a".into(),
                title: "Alpha".into(),
                created_at: 1,
            },
            BookmarkEntry {
                id: 2,
                url: "https://example.com/b".into(),
                title: "Beta".into(),
                created_at: 2,
            },
            BookmarkEntry {
                id: 3,
                url: "https://rust-lang.org/".into(),
                title: "Rust".into(),
                created_at: 3,
            },
        ];
        let bm_filtered: Vec<_> = bms
            .iter()
            .filter(|b| matches_query("rust", &b.title, &b.url))
            .collect();
        assert_eq!(bm_filtered.len(), 1);
        assert_eq!(bm_filtered[0].title, "Rust");

        let bm_refs: Vec<_> = bms.iter().collect();
        let grouped = group_bookmarks_by_host(&bm_refs);
        assert_eq!(grouped.get("example.com").map(Vec::len), Some(2));
        assert_eq!(grouped.get("rust-lang.org").map(Vec::len), Some(1));

        let now = 1_000_000;
        let hist = [
            HistoryEntry {
                id: 1,
                url: "https://a.example".into(),
                title: "Alpha".into(),
                visited_at: now - 120,
            },
            HistoryEntry {
                id: 2,
                url: "https://b.example".into(),
                title: "Beta".into(),
                visited_at: now - 5_000,
            },
            HistoryEntry {
                id: 3,
                url: "https://c.example".into(),
                title: "Gamma".into(),
                visited_at: now - 90_000,
            },
            HistoryEntry {
                id: 4,
                url: "https://d.example".into(),
                title: "Delta".into(),
                visited_at: now - 900_000,
            },
        ];
        let hist_refs: Vec<_> = hist.iter().collect();
        let buckets = group_history_by_recency(&hist_refs, now);
        let names: Vec<_> = buckets.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, vec!["last_hour", "today", "this_week", "older"]);
        assert_eq!(
            hist.iter()
                .filter(|h| matches_query("gam", &h.title, &h.url))
                .count(),
            1
        );

        let dls = [
            DownloadItem {
                id: 1,
                filename: "clip.mp4".into(),
                dest: PathBuf::from("/tmp/clip.mp4"),
                state: DownloadState::Active(42),
                can_retry: false,
            },
            DownloadItem {
                id: 2,
                filename: "notes.pdf".into(),
                dest: PathBuf::from("/tmp/notes.pdf"),
                state: DownloadState::Finished,
                can_retry: false,
            },
            DownloadItem {
                id: 3,
                filename: "bad.zip".into(),
                dest: PathBuf::from("/tmp/bad.zip"),
                state: DownloadState::Failed("network error".into()),
                can_retry: true,
            },
            DownloadItem {
                id: 4,
                filename: "stopped.iso".into(),
                dest: PathBuf::from("/tmp/stopped.iso"),
                state: DownloadState::Cancelled,
                can_retry: true,
            },
        ];
        let dl_filtered: Vec<_> = dls
            .iter()
            .filter(|d| matches_query("pdf", &d.filename, &d.dest.to_string_lossy()))
            .collect();
        assert_eq!(dl_filtered.len(), 1);
        assert_eq!(dl_filtered[0].filename, "notes.pdf");

        let dl_refs: Vec<_> = dls.iter().collect();
        let dl_groups = group_downloads_by_state(&dl_refs);
        let dl_names: Vec<_> = dl_groups.iter().map(|(n, _)| *n).collect();
        assert_eq!(dl_names, vec!["active", "finished", "failed", "cancelled"]);
    }

    #[test]
    fn maps_vim_download_sidebar_keys() {
        use browser_core::Modifiers;
        assert_eq!(
            download_key_action(&KeyChord::plain(Key::Char('o'))),
            Some(DownloadKeyAction::OpenOrRetry)
        );
        assert_eq!(
            download_key_action(&KeyChord::plain(Key::Char('O'))),
            Some(DownloadKeyAction::OpenFolder)
        );
        assert_eq!(
            download_key_action(&KeyChord::plain(Key::Char('c'))),
            Some(DownloadKeyAction::Cancel)
        );
        assert_eq!(
            download_key_action(&KeyChord::plain(Key::Char('x'))),
            Some(DownloadKeyAction::Cancel)
        );
        assert_eq!(
            download_key_action(&KeyChord::plain(Key::Char('r'))),
            Some(DownloadKeyAction::Retry)
        );
        assert_eq!(
            download_key_action(&KeyChord::plain(Key::Char('y'))),
            Some(DownloadKeyAction::CopyPath)
        );
        assert_eq!(
            download_key_action(&KeyChord::new(
                Modifiers {
                    ctrl: true,
                    ..Modifiers::none()
                },
                Key::Char('r'),
            )),
            None
        );
        assert_eq!(
            download_key_action(&KeyChord::plain(Key::Char('j'))),
            None
        );
    }

    #[test]
    fn filters_marks_by_exact_case_letter_and_metadata() {
        let local_a = MarkSidebarItem {
            name: 'a',
            is_local: true,
            url: "https://a.example/page".into(),
            container: "default".into(),
            scroll_y: 420,
            private: false,
        };
        let global_a = MarkSidebarItem {
            name: 'A',
            is_local: false,
            url: "https://a.example/page".into(),
            container: "work".into(),
            scroll_y: 900,
            private: false,
        };
        assert!(matches_mark_query("", &local_a));
        assert!(matches_mark_query("A", &global_a));
        assert!(!matches_mark_query("A", &local_a));
        assert!(matches_mark_query("a", &local_a));
        assert!(!matches_mark_query("a", &global_a));
        assert!(matches_mark_query("work", &global_a));
        assert!(!matches_mark_query("work", &local_a));
    }
}
