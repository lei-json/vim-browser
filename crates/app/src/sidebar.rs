use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use browser_core::{
    BookmarkEntry, HistoryEntry, PasswordMode, SidebarKind, fuzzy_score, host_from_url,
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
const SIDEBAR_HISTORY_LIMIT: usize = 200;

const CYAN: &str = "#67d9f0";
const GREEN: &str = "#a6e32d";
const PURPLE: &str = "#c48dff";
const AMBER: &str = "#fc951e";
const PINK: &str = "#fa2573";
const FG_BRIGHT: &str = "#f2f2f2";
const FG_COMMENT: &str = "#545454";
const FG_PUNCT: &str = "#888888";

#[derive(Clone)]
pub enum SidebarEntry {
    Group { key: String },
    OpenUrl(String),
    CopyText(String),
    PasswordAction(PasswordMode),
    Static,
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
        close_btn.set_tooltip_text(Some("Close sidebar"));

        header_row.append(&header_label);
        header_row.append(&close_btn);

        let search_row = GtkBox::new(Orientation::Horizontal, 0);
        search_row.add_css_class("sidebar-search");
        let search_prefix = Label::new(Some("/"));
        search_prefix.add_css_class("sidebar-search-prefix");
        let search_entry = Entry::builder().hexpand(true).build();
        search_entry.set_has_frame(false);
        search_entry.set_tooltip_text(Some("Filter tree (press / or i)"));
        search_entry.add_css_class("nvim-cmdline");
        search_entry.set_editable(false);
        search_row.append(&search_prefix);
        search_row.append(&search_entry);

        let list_box = ListBox::new();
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

        container.append(&header_row);
        container.append(&search_row);
        container.append(&scroll);

        Rc::new(Self {
            container,
            header_label,
            close_btn,
            search_entry,
            list_box,
            active_kind: Cell::new(None),
            collapsed_groups: RefCell::new(HashSet::new()),
            entries: RefCell::new(Vec::new()),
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
        self.search_entry.set_text("");
        self.clear_rows();
        self.entries.borrow_mut().clear();
    }

    pub fn show(&self, kind: SidebarKind, data: SidebarData) {
        self.active_kind.set(Some(kind));
        self.render(kind, data);
        self.container.set_visible(true);
    }

    pub fn entry_at(&self, row_idx: usize) -> Option<SidebarEntry> {
        self.entries.borrow().get(row_idx).cloned()
    }

    pub fn toggle_group(&self, key: &str) {
        let mut collapsed = self.collapsed_groups.borrow_mut();
        if !collapsed.remove(key) {
            collapsed.insert(key.to_string());
        }
    }

    pub fn render(&self, kind: SidebarKind, data: SidebarData) {
        self.clear_rows();
        let mut entries = Vec::new();
        let collapsed = self.collapsed_groups.borrow();
        let raw_query = self.search_entry.text().to_string();
        let query = raw_query.trim();
        let _ = kind;

        match data {
            SidebarData::Bookmarks(items) => {
                let total = items.len();
                let filtered = filter_bookmarks(&items, query);
                let header = if query.is_empty() {
                    format!("-- bookmarks ({total})")
                } else {
                    format!("-- bookmarks ({}/{total})", filtered.len())
                };
                self.header_label.set_markup(&span(FG_COMMENT, false, &header));
                self.append_row(
                    &format!("{} {}", span(PURPLE, true, "bookmarks"), span(FG_PUNCT, false, "= {")),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                let groups = group_bookmarks_by_host(&filtered);
                if groups.is_empty() {
                    let msg = if query.is_empty() {
                        "-- empty (use :bookmark or <C-d>)"
                    } else {
                        "-- no matching bookmarks"
                    };
                    self.append_row(
                        &format!("  {}", span(FG_COMMENT, false, msg)),
                        SidebarEntry::Static,
                        &mut entries,
                        false,
                    );
                } else {
                    for (host, list) in groups {
                        let key = format!("b:{host}");
                        let is_collapsed = query.is_empty() && collapsed.contains(&key);
                        let glyph = if is_collapsed { "▸" } else { "▾" };
                        let group_markup = format!(
                            "  {} {} {}",
                            span(FG_PUNCT, false, glyph),
                            span(PURPLE, true, &host),
                            span(AMBER, false, &format!("({})", list.len())),
                        );
                        self.append_row(
                            &group_markup,
                            SidebarEntry::Group { key },
                            &mut entries,
                            true,
                        );
                        if !is_collapsed {
                            let last_idx = list.len().saturating_sub(1);
                            for (i, bm) in list.iter().enumerate() {
                                let branch = if i == last_idx { "└─" } else { "├─" };
                                let title = display_title(&bm.title, &bm.url);
                                let markup = format!(
                                    "    {} {}{}{}",
                                    span(FG_COMMENT, false, branch),
                                    span(FG_PUNCT, false, "\""),
                                    span(GREEN, false, title),
                                    span(FG_PUNCT, false, "\""),
                                );
                                self.append_row(
                                    &markup,
                                    SidebarEntry::OpenUrl(bm.url.clone()),
                                    &mut entries,
                                    true,
                                );
                            }
                        }
                    }
                }
                self.append_row(&span(FG_PUNCT, false, "}"), SidebarEntry::Static, &mut entries, false);
            }
            SidebarData::History(items) => {
                let total = items.len();
                let filtered = filter_history(&items, query);
                let header = if query.is_empty() {
                    format!("-- history ({total})")
                } else {
                    format!("-- history ({}/{total})", filtered.len())
                };
                self.header_label.set_markup(&span(FG_COMMENT, false, &header));
                self.append_row(
                    &format!("{} {}", span(PURPLE, true, "history"), span(FG_PUNCT, false, "= {")),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                let now = unix_now();
                let groups = group_history_by_recency(&filtered, now);
                if groups.is_empty() {
                    let msg = if query.is_empty() {
                        "-- no history yet"
                    } else {
                        "-- no matching history"
                    };
                    self.append_row(
                        &format!("  {}", span(FG_COMMENT, false, msg)),
                        SidebarEntry::Static,
                        &mut entries,
                        false,
                    );
                } else {
                    for (bucket, list) in groups {
                        let key = format!("h:{bucket}");
                        let is_collapsed = query.is_empty() && collapsed.contains(&key);
                        let glyph = if is_collapsed { "▸" } else { "▾" };
                        let group_markup = format!(
                            "  {} {} {}",
                            span(FG_PUNCT, false, glyph),
                            span(AMBER, true, bucket),
                            span(FG_COMMENT, false, &format!("({})", list.len())),
                        );
                        self.append_row(
                            &group_markup,
                            SidebarEntry::Group { key },
                            &mut entries,
                            true,
                        );
                        if !is_collapsed {
                            let last_idx = list.len().saturating_sub(1);
                            for (i, h) in list.iter().enumerate() {
                                let branch = if i == last_idx { "└─" } else { "├─" };
                                let title = display_title(&h.title, &h.url);
                                let host = host_from_url(&h.url).unwrap_or_default();
                                let markup = if host.is_empty() || title == host {
                                    format!(
                                        "    {} {}{}{}",
                                        span(FG_COMMENT, false, branch),
                                        span(FG_PUNCT, false, "\""),
                                        span(FG_BRIGHT, false, title),
                                        span(FG_PUNCT, false, "\""),
                                    )
                                } else {
                                    format!(
                                        "    {} {}{}{} {} {}",
                                        span(FG_COMMENT, false, branch),
                                        span(FG_PUNCT, false, "\""),
                                        span(FG_BRIGHT, false, title),
                                        span(FG_PUNCT, false, "\""),
                                        span(FG_COMMENT, false, "--"),
                                        span(CYAN, false, &host),
                                    )
                                };
                                self.append_row(
                                    &markup,
                                    SidebarEntry::OpenUrl(h.url.clone()),
                                    &mut entries,
                                    true,
                                );
                            }
                        }
                    }
                }
                self.append_row(&span(FG_PUNCT, false, "}"), SidebarEntry::Static, &mut entries, false);
            }
            SidebarData::Passwords(meta) => {
                self.header_label
                    .set_markup(&span(FG_COMMENT, false, "-- passwords (masked)"));
                let str_val = |v: &str| {
                    format!(
                        "{}{}{}",
                        span(FG_PUNCT, false, "\""),
                        span(GREEN, false, v),
                        span(FG_PUNCT, false, "\""),
                    )
                };
                self.append_row(
                    &format!(
                        "{} {} {} {}",
                        span(PINK, true, "local"),
                        span(PURPLE, true, "passwords"),
                        span(FG_PUNCT, false, "="),
                        span(FG_PUNCT, false, "{"),
                    ),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                let resolved = meta.resolved_provider.unwrap_or("none");
                let host = meta.active_host.as_deref().unwrap_or("none");
                let db_markup = match meta.db_path.as_deref() {
                    Some(db) => str_val(db),
                    None => span(PINK, true, "nil"),
                };
                let cmd_markup = if meta.custom_cmd_set {
                    str_val("<configured>")
                } else {
                    span(PINK, true, "nil")
                };
                self.append_row(
                    &format!(
                        "  {} {} {}{}",
                        span(CYAN, false, "provider"),
                        span(FG_PUNCT, false, "="),
                        str_val(&meta.configured_provider),
                        span(FG_PUNCT, false, ","),
                    ),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                self.append_row(
                    &format!(
                        "  {} {} {}{}",
                        span(CYAN, false, "resolved"),
                        span(FG_PUNCT, false, "="),
                        str_val(resolved),
                        span(FG_PUNCT, false, ","),
                    ),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                self.append_row(
                    &format!(
                        "  {} {} {}{}",
                        span(CYAN, false, "host"),
                        span(FG_PUNCT, false, "="),
                        str_val(host),
                        span(FG_PUNCT, false, ","),
                    ),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                self.append_row(
                    &format!(
                        "  {} {} {}{}",
                        span(CYAN, false, "db"),
                        span(FG_PUNCT, false, "="),
                        db_markup,
                        span(FG_PUNCT, false, ","),
                    ),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                self.append_row(
                    &format!(
                        "  {} {} {}{}",
                        span(CYAN, false, "custom_cmd"),
                        span(FG_PUNCT, false, "="),
                        cmd_markup,
                        span(FG_PUNCT, false, ","),
                    ),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                self.append_row(
                    &format!(
                        "  {} {} {}{} {}",
                        span(CYAN, false, "secret"),
                        span(FG_PUNCT, false, "="),
                        str_val("••••••••"),
                        span(FG_PUNCT, false, ","),
                        span(FG_COMMENT, false, "-- masked"),
                    ),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                self.append_row(
                    &format!(
                        "  {} {} {}",
                        span(PURPLE, true, "actions"),
                        span(FG_PUNCT, false, "="),
                        span(FG_PUNCT, false, "{"),
                    ),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                let actions = [
                    (":pw fill", "autofill login", PasswordMode::Fill),
                    (":pw user", "autofill username", PasswordMode::User),
                    (":pw copy", "copy (30s clear)", PasswordMode::Copy),
                    (":pw gen 16", "generate CSPRNG", PasswordMode::Generate(None)),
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
                        "    {} {} {} {}",
                        span(FG_COMMENT, false, branch),
                        str_val(cmd_label),
                        span(FG_COMMENT, false, "--"),
                        span(FG_COMMENT, false, desc),
                    );
                    self.append_row(
                        &markup,
                        SidebarEntry::PasswordAction(mode),
                        &mut entries,
                        true,
                    );
                }
                self.append_row(
                    &format!("  {}", span(FG_PUNCT, false, "}")),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                self.append_row(
                    &span(FG_PUNCT, false, "}"),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
            }
            SidebarData::Downloads { dir, items } => {
                let total = items.len();
                let filtered = filter_downloads(&items, query);
                let header = if query.is_empty() {
                    format!("-- downloads ({total})")
                } else {
                    format!("-- downloads ({}/{total})", filtered.len())
                };
                self.header_label.set_markup(&span(FG_COMMENT, false, &header));
                let dir_str = dir.to_string_lossy();
                self.append_row(
                    &format!("{} {}", span(PURPLE, true, "downloads"), span(FG_PUNCT, false, "= {")),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                self.append_row(
                    &format!(
                        "  {} {} {}{}{}{}",
                        span(CYAN, false, "dir"),
                        span(FG_PUNCT, false, "="),
                        span(FG_PUNCT, false, "\""),
                        span(GREEN, false, &dir_str),
                        span(FG_PUNCT, false, "\""),
                        span(FG_PUNCT, false, ","),
                    ),
                    SidebarEntry::CopyText(dir_str.into_owned()),
                    &mut entries,
                    true,
                );
                let groups = group_downloads_by_state(&filtered);
                if groups.is_empty() {
                    let msg = if query.is_empty() {
                        "-- no downloads yet"
                    } else {
                        "-- no matching downloads"
                    };
                    self.append_row(
                        &format!("  {}", span(FG_COMMENT, false, msg)),
                        SidebarEntry::Static,
                        &mut entries,
                        false,
                    );
                } else {
                    for (bucket, list) in groups {
                        let key = format!("d:{bucket}");
                        let is_collapsed = query.is_empty() && collapsed.contains(&key);
                        let glyph = if is_collapsed { "▸" } else { "▾" };
                        let bucket_color = match bucket {
                            "active" => AMBER,
                            "finished" => GREEN,
                            _ => PINK,
                        };
                        let group_markup = format!(
                            "  {} {} {}",
                            span(FG_PUNCT, false, glyph),
                            span(bucket_color, true, bucket),
                            span(FG_COMMENT, false, &format!("({})", list.len())),
                        );
                        self.append_row(
                            &group_markup,
                            SidebarEntry::Group { key },
                            &mut entries,
                            true,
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
                                    DownloadState::Failed(_) => span(PINK, true, "[fail]"),
                                };
                                let dest_str = item.dest.to_string_lossy().into_owned();
                                let extra = match &item.state {
                                    DownloadState::Failed(err) => {
                                        format!(" {} {}", span(FG_COMMENT, false, "--"), span(PINK, false, err))
                                    }
                                    _ => String::new(),
                                };
                                let markup = format!(
                                    "    {} {} {}{}{}{}",
                                    span(FG_COMMENT, false, branch),
                                    badge,
                                    span(FG_PUNCT, false, " \""),
                                    span(FG_BRIGHT, false, &item.filename),
                                    span(FG_PUNCT, false, "\""),
                                    extra,
                                );
                                self.append_row(
                                    &markup,
                                    SidebarEntry::CopyText(dest_str),
                                    &mut entries,
                                    true,
                                );
                            }
                        }
                    }
                }
                self.append_row(&span(FG_PUNCT, false, "}"), SidebarEntry::Static, &mut entries, false);
            }
        }

        drop(collapsed);
        *self.entries.borrow_mut() = entries;
    }

    pub fn history_limit() -> usize {
        SIDEBAR_HISTORY_LIMIT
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
            SidebarEntry::OpenUrl(url) => {
                row.add_css_class("sidebar-leaf");
                row.set_tooltip_text(Some(url));
            }
            SidebarEntry::CopyText(text) => {
                row.add_css_class("sidebar-leaf");
                row.set_tooltip_text(Some(&format!("Click to copy path:\n{text}")));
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

fn matches_query(query: &str, primary: &str, secondary: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    fuzzy_score(query, primary).is_some() || fuzzy_score(query, secondary).is_some()
}

fn filter_bookmarks<'a>(items: &'a [BookmarkEntry], query: &str) -> Vec<&'a BookmarkEntry> {
    items
        .iter()
        .filter(|b| matches_query(query, &b.title, &b.url))
        .collect()
}

fn filter_history<'a>(items: &'a [HistoryEntry], query: &str) -> Vec<&'a HistoryEntry> {
    items
        .iter()
        .filter(|h| matches_query(query, &h.title, &h.url))
        .collect()
}

fn filter_downloads<'a>(items: &'a [DownloadItem], query: &str) -> Vec<&'a DownloadItem> {
    items
        .iter()
        .filter(|d| matches_query(query, &d.filename, &d.dest.to_string_lossy()))
        .collect()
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
    for item in items {
        match item.state {
            DownloadState::Active(_) => active.push(*item),
            DownloadState::Finished => finished.push(*item),
            DownloadState::Failed(_) => failed.push(*item),
        }
    }
    let mut out = Vec::new();
    for (name, list) in [
        ("active", active),
        ("finished", finished),
        ("failed", failed),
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
        let bms = vec![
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
        let bm_filtered = filter_bookmarks(&bms, "rust");
        assert_eq!(bm_filtered.len(), 1);
        assert_eq!(bm_filtered[0].title, "Rust");

        let bm_refs: Vec<_> = bms.iter().collect();
        let grouped = group_bookmarks_by_host(&bm_refs);
        assert_eq!(grouped.get("example.com").map(Vec::len), Some(2));
        assert_eq!(grouped.get("rust-lang.org").map(Vec::len), Some(1));

        let now = 1_000_000;
        let hist = vec![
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
        assert_eq!(filter_history(&hist, "gam").len(), 1);

        let dls = vec![
            DownloadItem {
                filename: "clip.mp4".into(),
                dest: PathBuf::from("/tmp/clip.mp4"),
                state: DownloadState::Active(42),
            },
            DownloadItem {
                filename: "notes.pdf".into(),
                dest: PathBuf::from("/tmp/notes.pdf"),
                state: DownloadState::Finished,
            },
            DownloadItem {
                filename: "bad.zip".into(),
                dest: PathBuf::from("/tmp/bad.zip"),
                state: DownloadState::Failed("network error".into()),
            },
        ];
        let dl_filtered = filter_downloads(&dls, "pdf");
        assert_eq!(dl_filtered.len(), 1);
        assert_eq!(dl_filtered[0].filename, "notes.pdf");

        let dl_refs: Vec<_> = dls.iter().collect();
        let dl_groups = group_downloads_by_state(&dl_refs);
        let dl_names: Vec<_> = dl_groups.iter().map(|(n, _)| *n).collect();
        assert_eq!(dl_names, vec!["active", "finished", "failed"]);
    }
}
