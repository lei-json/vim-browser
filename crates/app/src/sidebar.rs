use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use browser_core::{BookmarkEntry, HistoryEntry, PasswordMode, SidebarKind, host_from_url};
use gtk4::glib::markup_escape_text;
use gtk4::pango::EllipsizeMode;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Label, ListBox, ListBoxRow, Orientation, ScrolledWindow,
    SelectionMode,
};

const SIDEBAR_WIDTH: i32 = 300;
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
}

pub struct Sidebar {
    pub container: GtkBox,
    header_label: Label,
    pub close_btn: Button,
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
        container.append(&scroll);

        Rc::new(Self {
            container,
            header_label,
            close_btn,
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

        match data {
            SidebarData::Bookmarks(items) => {
                self.header_label.set_markup(&span(
                    FG_COMMENT,
                    false,
                    &format!("-- bookmarks ({})", items.len()),
                ));
                self.append_row(
                    &format!("{} {}", span(PURPLE, true, "bookmarks"), span(FG_PUNCT, false, "= {")),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                let groups = group_bookmarks_by_host(&items);
                if groups.is_empty() {
                    self.append_row(
                        &format!("  {}", span(FG_COMMENT, false, "-- empty (use :bookmark or <C-d>)")),
                        SidebarEntry::Static,
                        &mut entries,
                        false,
                    );
                } else {
                    for (host, list) in groups {
                        let key = format!("b:{host}");
                        let is_collapsed = collapsed.contains(&key);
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
                self.header_label.set_markup(&span(
                    FG_COMMENT,
                    false,
                    &format!("-- history ({})", items.len()),
                ));
                self.append_row(
                    &format!("{} {}", span(PURPLE, true, "history"), span(FG_PUNCT, false, "= {")),
                    SidebarEntry::Static,
                    &mut entries,
                    false,
                );
                let now = unix_now();
                let groups = group_history_by_recency(&items, now);
                if groups.is_empty() {
                    self.append_row(
                        &format!("  {}", span(FG_COMMENT, false, "-- no history yet")),
                        SidebarEntry::Static,
                        &mut entries,
                        false,
                    );
                } else {
                    for (bucket, list) in groups {
                        let key = format!("h:{bucket}");
                        let is_collapsed = collapsed.contains(&key);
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
                let _ = kind;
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
                for (branch, cmd_label, desc, mode) in [
                    ("├─", ":pw fill", "autofill login", PasswordMode::Fill),
                    ("├─", ":pw user", "autofill username", PasswordMode::User),
                    ("├─", ":pw copy", "copy (30s clear)", PasswordMode::Copy),
                    ("└─", ":pw gen 16", "generate CSPRNG", PasswordMode::Generate(None)),
                ] {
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

fn group_bookmarks_by_host(items: &[BookmarkEntry]) -> BTreeMap<String, Vec<&BookmarkEntry>> {
    let mut map: BTreeMap<String, Vec<&BookmarkEntry>> = BTreeMap::new();
    for item in items {
        let host = host_from_url(&item.url).unwrap_or_else(|| "other".to_string());
        map.entry(host).or_default().push(item);
    }
    map
}

fn group_history_by_recency(items: &[HistoryEntry], now: i64) -> Vec<(&'static str, Vec<&HistoryEntry>)> {
    let mut last_hour = Vec::new();
    let mut today = Vec::new();
    let mut this_week = Vec::new();
    let mut older = Vec::new();

    for item in items {
        let age = now.saturating_sub(item.visited_at);
        if age < 3600 {
            last_hour.push(item);
        } else if age < 86_400 {
            today.push(item);
        } else if age < 7 * 86_400 {
            this_week.push(item);
        } else {
            older.push(item);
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
    fn groups_bookmarks_by_host_and_history_by_recency() {
        let bms = vec![
            BookmarkEntry {
                id: 1,
                url: "https://example.com/a".into(),
                title: "A".into(),
                created_at: 1,
            },
            BookmarkEntry {
                id: 2,
                url: "https://example.com/b".into(),
                title: "B".into(),
                created_at: 2,
            },
            BookmarkEntry {
                id: 3,
                url: "https://rust-lang.org/".into(),
                title: "Rust".into(),
                created_at: 3,
            },
        ];
        let grouped = group_bookmarks_by_host(&bms);
        assert_eq!(grouped.get("example.com").map(Vec::len), Some(2));
        assert_eq!(grouped.get("rust-lang.org").map(Vec::len), Some(1));

        let now = 1_000_000;
        let hist = vec![
            HistoryEntry {
                id: 1,
                url: "https://a.example".into(),
                title: "A".into(),
                visited_at: now - 120,
            },
            HistoryEntry {
                id: 2,
                url: "https://b.example".into(),
                title: "B".into(),
                visited_at: now - 5_000,
            },
            HistoryEntry {
                id: 3,
                url: "https://c.example".into(),
                title: "C".into(),
                visited_at: now - 90_000,
            },
            HistoryEntry {
                id: 4,
                url: "https://d.example".into(),
                title: "D".into(),
                visited_at: now - 900_000,
            },
        ];
        let buckets = group_history_by_recency(&hist, now);
        let names: Vec<_> = buckets.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, vec!["last_hour", "today", "this_week", "older"]);
    }
}
