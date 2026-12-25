use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use browser_core::{BindingInfo, KeySeq, Mode};
use gtk4::glib::markup_escape_text;
use gtk4::pango::EllipsizeMode;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, FlowBox, Label, Orientation, PolicyType, ScrolledWindow, SelectionMode,
};

const CYAN: &str = "#67d9f0";
const AMBER: &str = "#fc951e";
const FG: &str = "#bbbbbb";
const FG_DIM: &str = "#888888";
const FG_COMMENT: &str = "#545454";
const MAX_PANEL_HEIGHT: i32 = 420;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    TabsAndWindows,
    Navigation,
    Marks,
    ScrollingAndFind,
    HintsAndYank,
    SidebarsAndBookmarks,
    PageAndTools,
    PasswordsAndPrivacy,
    ModesAndHelp,
    Custom,
    Commands,
}

impl Section {
    const ALL: &[Self] = &[
        Self::TabsAndWindows,
        Self::Navigation,
        Self::Marks,
        Self::ScrollingAndFind,
        Self::HintsAndYank,
        Self::SidebarsAndBookmarks,
        Self::PageAndTools,
        Self::PasswordsAndPrivacy,
        Self::ModesAndHelp,
        Self::Custom,
        Self::Commands,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::TabsAndWindows => "Tabs & Windows",
            Self::Navigation => "Navigation & Jumps",
            Self::Marks => "Marks",
            Self::ScrollingAndFind => "Scrolling & Find",
            Self::HintsAndYank => "Hints, Yank & Paste",
            Self::SidebarsAndBookmarks => "Sidebars & Bookmarks",
            Self::PageAndTools => "Page & Tools",
            Self::PasswordsAndPrivacy => "Passwords & Privacy",
            Self::ModesAndHelp => "Modes & Help",
            Self::Custom => "Custom",
            Self::Commands => "Commands (unbound defaults)",
        }
    }
}

const COMMAND_REFERENCE: &[(&str, &str)] = &[
    (":marks / :delmarks", "Marks sidebar / delete marks"),
    (":jumps", "Browse jumplist"),
    (":session save|load|list|delete", "Manage named sessions"),
    (":import firefox [path]", "Import bookmarks & history"),
    (":hibernate / :pin", "Hibernate idle / pin tab"),
    (":mute / :play", "Mute tab / toggle media"),
    (":reader / :spell", "Reader mode / spellcheck"),
    (":pw fill|user|copy|otp|gen|list", "Passwords & OTP"),
    (":pick / :container <name>", "Fuzzy picker / container"),
    (":shield / :js / :perm", "Blocking & site permissions"),
    (":clear <target>", "Clear history/cookies/cache/all"),
    (":source", "Reload Lua config"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct DisplayBinding {
    keys: String,
    desc: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SectionGroup {
    section: Section,
    items: Vec<DisplayBinding>,
}

pub struct WhichKey {
    pub container: GtkBox,
    header_label: Label,
    sections_box: GtkBox,
    auto_pending: Cell<bool>,
}

impl WhichKey {
    pub fn new() -> Rc<Self> {
        let container = GtkBox::new(Orientation::Vertical, 0);
        container.add_css_class("which-key");
        container.set_visible(false);

        let header_row = GtkBox::new(Orientation::Horizontal, 8);
        header_row.add_css_class("which-key-header");

        let header_label = Label::new(None);
        header_label.set_halign(Align::Start);
        header_label.set_hexpand(true);
        header_label.set_ellipsize(EllipsizeMode::End);

        let hint_label = Label::new(Some("Esc / Space to close"));
        hint_label.add_css_class("which-key-hint");
        hint_label.set_halign(Align::End);

        header_row.append(&header_label);
        header_row.append(&hint_label);

        let sections_box = GtkBox::new(Orientation::Vertical, 4);
        sections_box.add_css_class("which-key-grid");

        let scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(MAX_PANEL_HEIGHT)
            .child(&sections_box)
            .build();
        scroll.add_css_class("nvim-scroll");

        container.append(&header_row);
        container.append(&scroll);

        Rc::new(Self {
            container,
            header_label,
            sections_box,
            auto_pending: Cell::new(false),
        })
    }

    pub fn is_visible(&self) -> bool {
        self.container.is_visible()
    }

    pub fn is_auto_pending(&self) -> bool {
        self.auto_pending.get()
    }

    pub fn close(&self) {
        self.auto_pending.set(false);
        self.container.set_visible(false);
        self.clear();
    }

    pub fn show(
        &self,
        mode: Mode,
        prefix: &[browser_core::KeyChord],
        bindings: &[BindingInfo],
        auto_pending: bool,
    ) {
        self.clear();
        let is_top_level = prefix.is_empty();
        let groups = group_bindings(mode, bindings, is_top_level);
        let binding_count: usize = groups
            .iter()
            .filter(|g| g.section != Section::Commands)
            .map(|g| g.items.len())
            .sum();
        let header = format_header_markup(mode, prefix, binding_count);
        self.header_label.set_markup(&header);

        if groups.is_empty() {
            let empty = Label::new(None);
            empty.set_markup(&format!(
                "<span foreground=\"{FG_COMMENT}\">-- no bindings</span>"
            ));
            empty.set_halign(Align::Start);
            self.sections_box.append(&empty);
        } else {
            for group in &groups {
                if is_top_level {
                    let title = Label::new(None);
                    title.set_markup(&format!(
                        "<span foreground=\"{AMBER}\" weight=\"bold\">{}</span>",
                        markup_escape_text(group.section.title())
                    ));
                    title.set_halign(Align::Start);
                    title.add_css_class("which-key-section");
                    self.sections_box.append(&title);
                }
                let is_cmd = group.section == Section::Commands;
                let flow = FlowBox::new();
                flow.set_orientation(Orientation::Horizontal);
                flow.set_selection_mode(SelectionMode::None);
                flow.set_homogeneous(false);
                flow.set_min_children_per_line(2);
                flow.set_max_children_per_line(if is_cmd { 2 } else { 4 });
                flow.set_column_spacing(24);
                flow.set_row_spacing(4);
                for item in &group.items {
                    let label = Label::new(None);
                    label.set_markup(&if is_cmd {
                        format_command_markup(item)
                    } else {
                        format_display_markup(item)
                    });
                    label.set_halign(Align::Start);
                    label.set_ellipsize(EllipsizeMode::End);
                    label.add_css_class("which-key-item");
                    flow.insert(&label, -1);
                }
                self.sections_box.append(&flow);
            }
        }

        self.auto_pending.set(auto_pending);
        self.container.set_visible(true);
    }

    fn clear(&self) {
        while let Some(child) = self.sections_box.first_child() {
            self.sections_box.remove(&child);
        }
    }
}

fn shorten_lhs(lhs: &str) -> String {
    lhs.replace("Ctrl+", "C-")
        .replace("Shift+", "S-")
        .replace("Alt+", "A-")
        .replace("Super+", "M-")
}

fn is_alt_tab_digit(b: &BindingInfo) -> Option<u8> {
    if !b.action.starts_with("goto_tab(") || !b.action.ends_with(')') {
        return None;
    }
    let short = shorten_lhs(&b.lhs);
    let digit = short.strip_prefix("A-")?;
    if digit.len() == 1 {
        digit.parse::<u8>().ok().filter(|n| (1..=8).contains(n))
    } else {
        None
    }
}

fn mark_action_group(b: &BindingInfo) -> Option<(&'static str, &'static str, &'static str)> {
    let (prefix, is_set) = if let Some(rest) = b.action.strip_prefix("set_mark(") {
        (rest, true)
    } else {
        (b.action.strip_prefix("jump_mark(")?, false)
    };
    let name = prefix.strip_suffix(')')?;
    if name.len() != 1 {
        return None;
    }
    let ch = name.chars().next()?;
    if ch.is_ascii_lowercase() {
        Some(if is_set {
            ("set_mark_local", "ma-z", "Set local mark")
        } else {
            ("jump_mark_local", "`a-z", "Jump to local mark")
        })
    } else if ch.is_ascii_uppercase() {
        Some(if is_set {
            ("set_mark_global", "mA-Z", "Set global mark")
        } else {
            ("jump_mark_global", "`A-Z", "Jump to global mark")
        })
    } else {
        None
    }
}

fn section_for_action(action: &str) -> Section {
    if action.starts_with("goto_tab(")
        || matches!(
            action,
            "new_tab"
                | "close_tab"
                | "reopen_closed_tab"
                | "next_tab"
                | "prev_tab"
                | "goto_last_tab"
                | "move_tab_left"
                | "move_tab_right"
                | "new_window"
                | "close_window"
                | "new_private_window"
                | "quit"
                | "hibernate"
                | "toggle_pin"
        )
    {
        Section::TabsAndWindows
    } else if matches!(
        action,
        "back"
            | "forward"
            | "reload"
            | "hard_reload"
            | "stop"
            | "go_home"
            | "jump_back"
            | "jump_forward"
            | "open_prompt"
            | "focus_address_bar"
            | "focus_search"
    ) || action.starts_with("open_prompt(")
    {
        Section::Navigation
    } else if action.starts_with("set_mark(") || action.starts_with("jump_mark(") {
        Section::Marks
    } else if action.starts_with("scroll_line(")
        || action.starts_with("scroll_page(")
        || matches!(
            action,
            "scroll_top"
                | "scroll_bottom"
                | "find_open"
                | "find_links"
                | "find_next"
                | "find_prev"
                | "find_close"
        )
    {
        Section::ScrollingAndFind
    } else if matches!(
        action,
        "start_hints"
            | "hints_new_tab"
            | "yank_url"
            | "yank_hint"
            | "yank_link_hint"
            | "paste_open"
            | "paste_open_new_tab"
    ) {
        Section::HintsAndYank
    } else if action.starts_with("toggle_sidebar(")
        || matches!(action, "bookmark_page" | "bookmark_all_tabs")
    {
        Section::SidebarsAndBookmarks
    } else if matches!(
        action,
        "zoom_in"
            | "zoom_out"
            | "zoom_reset"
            | "print_page"
            | "save_page"
            | "view_source"
            | "toggle_devtools"
            | "toggle_fullscreen"
            | "toggle_reader"
            | "toggle_spellcheck"
            | "toggle_mute"
            | "toggle_playback"
    ) {
        Section::PageAndTools
    } else if action.starts_with("pw_")
        || action.starts_with("clear_")
        || matches!(
            action,
            "shield_on" | "shield_off" | "toggle_shield" | "update_filters"
        )
    {
        Section::PasswordsAndPrivacy
    } else if action.starts_with("mode(")
        || action.starts_with("enter_command")
        || action.starts_with("open_picker")
        || matches!(action, "toggle_which_key" | "reload_config")
    {
        Section::ModesAndHelp
    } else {
        Section::Custom
    }
}

fn collapse_bindings_with_sections(
    bindings: &[BindingInfo],
    is_top_level: bool,
) -> Vec<(Section, DisplayBinding)> {
    if !is_top_level {
        let mut items: Vec<(Section, DisplayBinding)> = bindings
            .iter()
            .map(|b| {
                (
                    section_for_action(&b.action),
                    DisplayBinding {
                        keys: shorten_lhs(&b.lhs),
                        desc: binding_desc(b).to_string(),
                    },
                )
            })
            .collect();
        items.sort_by(|a, b| {
            key_sort_rank(&a.1.keys)
                .cmp(&key_sort_rank(&b.1.keys))
                .then_with(|| a.1.keys.cmp(&b.1.keys))
        });
        return items;
    }

    let mut alt_digits: Vec<u8> = Vec::new();
    for b in bindings {
        if let Some(d) = is_alt_tab_digit(b) {
            alt_digits.push(d);
        }
    }
    alt_digits.sort_unstable();
    alt_digits.dedup();
    let collapse_alt_digits =
        alt_digits.len() >= 3 && alt_digits.windows(2).all(|w| w[1] == w[0] + 1);
    let min_digit = alt_digits.first().copied().unwrap_or(1);
    let max_digit = alt_digits.last().copied().unwrap_or(8);

    struct Group {
        section: Section,
        keys: Vec<String>,
        desc: String,
    }

    let mut groups: Vec<Group> = Vec::new();
    let mut index_by_action: HashMap<String, usize> = HashMap::new();
    let mut inserted_alt_range = false;
    let mut inserted_mark_groups: Vec<&'static str> = Vec::new();

    for b in bindings {
        if collapse_alt_digits && is_alt_tab_digit(b).is_some() {
            if !inserted_alt_range {
                inserted_alt_range = true;
                groups.push(Group {
                    section: Section::TabsAndWindows,
                    keys: vec![format!("A-{min_digit}..{max_digit}")],
                    desc: format!("Switch to tab {min_digit}-{max_digit}"),
                });
            }
            continue;
        }
        if let Some((group_id, keys, desc)) = mark_action_group(b) {
            if !inserted_mark_groups.contains(&group_id) {
                inserted_mark_groups.push(group_id);
                groups.push(Group {
                    section: Section::Marks,
                    keys: vec![keys.to_string()],
                    desc: desc.to_string(),
                });
            }
            continue;
        }

        let short_key = shorten_lhs(&b.lhs);
        let desc = binding_desc(b);
        if let Some(&gi) = index_by_action.get(&b.action) {
            let group = &mut groups[gi];
            if !group.keys.iter().any(|k| k == &short_key) {
                group.keys.push(short_key);
            }
            // Prefer shorter/Vim-style binding description if current is empty/raw.
            if group.desc == b.action && desc != b.action {
                group.desc = desc.to_string();
            }
        } else {
            let gi = groups.len();
            index_by_action.insert(b.action.clone(), gi);
            groups.push(Group {
                section: section_for_action(&b.action),
                keys: vec![short_key],
                desc: desc.to_string(),
            });
        }
    }

    groups
        .into_iter()
        .map(|mut g| {
            // Put concise Vim keys before Ctrl/Alt/F-key aliases.
            g.keys.sort_by_key(|k| (key_sort_rank(k), k.len()));
            (
                g.section,
                DisplayBinding {
                    keys: g.keys.join(" / "),
                    desc: g.desc,
                },
            )
        })
        .collect()
}

#[cfg(test)]
fn collapse_bindings(bindings: &[BindingInfo], is_top_level: bool) -> Vec<DisplayBinding> {
    collapse_bindings_with_sections(bindings, is_top_level)
        .into_iter()
        .map(|(_, item)| item)
        .collect()
}

fn group_bindings(mode: Mode, bindings: &[BindingInfo], is_top_level: bool) -> Vec<SectionGroup> {
    let flat = collapse_bindings_with_sections(bindings, is_top_level);
    if !is_top_level {
        return if flat.is_empty() {
            Vec::new()
        } else {
            vec![SectionGroup {
                section: Section::Custom,
                items: flat.into_iter().map(|(_, item)| item).collect(),
            }]
        };
    }

    let mut out = Vec::new();
    for &section in Section::ALL {
        if section == Section::Commands {
            if mode == Mode::Normal {
                out.push(SectionGroup {
                    section,
                    items: COMMAND_REFERENCE
                        .iter()
                        .map(|(keys, desc)| DisplayBinding {
                            keys: (*keys).to_string(),
                            desc: (*desc).to_string(),
                        })
                        .collect(),
                });
            }
            continue;
        }
        let items: Vec<DisplayBinding> = flat
            .iter()
            .filter(|(sec, _)| *sec == section)
            .map(|(_, item)| item.clone())
            .collect();
        if !items.is_empty() {
            out.push(SectionGroup { section, items });
        }
    }
    out
}

fn is_function_key(key: &str) -> bool {
    key.strip_prefix('F')
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

fn key_sort_rank(key: &str) -> u8 {
    if key.contains("..") {
        3
    } else if is_function_key(key) || key == "Space" {
        2
    } else if key.contains('-') {
        1
    } else {
        0
    }
}

fn binding_desc(b: &BindingInfo) -> &str {
    b.desc
        .as_deref()
        .filter(|d| !d.trim().is_empty())
        .unwrap_or(b.action.as_str())
}

fn format_header_markup(mode: Mode, prefix: &[browser_core::KeyChord], count: usize) -> String {
    let mode_name = markup_escape_text(mode.name());
    if prefix.is_empty() {
        format!("<span foreground=\"{FG_COMMENT}\">-- which-key ({mode_name}, {count})</span>")
    } else {
        let prefix_str = markup_escape_text(&shorten_lhs(&KeySeq(prefix.to_vec()).to_string()));
        format!(
            "<span foreground=\"{FG_COMMENT}\">-- which-key:</span> <span foreground=\"{AMBER}\" weight=\"bold\">{prefix_str}</span> <span foreground=\"{FG_COMMENT}\">({mode_name}, {count})</span>"
        )
    }
}

fn format_display_markup(item: &DisplayBinding) -> String {
    let key = markup_escape_text(&item.keys);
    let desc_escaped = markup_escape_text(&item.desc);
    format!(
        "<span foreground=\"{CYAN}\" weight=\"bold\">{key}</span> <span foreground=\"{FG_COMMENT}\">→</span> <span foreground=\"{FG}\">{desc_escaped}</span>"
    )
}

fn format_command_markup(item: &DisplayBinding) -> String {
    let key = markup_escape_text(&item.keys);
    let desc_escaped = markup_escape_text(&item.desc);
    format!(
        "<span foreground=\"{FG_DIM}\">{key}</span> <span foreground=\"{FG_COMMENT}\">→</span> <span foreground=\"{FG_DIM}\">{desc_escaped}</span>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use browser_core::{Keymap, load_firefox_defaults, parse_key_seq};

    #[test]
    fn formats_which_key_header_and_binding_with_escaping() {
        let item = DisplayBinding {
            keys: shorten_lhs("Ctrl+t"),
            desc: "Open <new> & tab".to_string(),
        };
        let row = format_display_markup(&item);
        assert!(row.contains("C-t"));
        assert!(row.contains("Open &lt;new&gt; &amp; tab"));
        assert!(row.contains("→"));

        let prefix = parse_key_seq("<Space>", " ").unwrap().0;
        let hdr = format_header_markup(Mode::Normal, &prefix, 3);
        assert!(hdr.contains(">Space<"));
        assert!(hdr.contains("(normal, 3)"));

        let full_hdr = format_header_markup(Mode::Normal, &[], 12);
        assert!(full_hdr.contains("(normal, 12)"));
    }

    #[test]
    fn collapses_repeated_actions_and_alt_tab_digits() {
        let mut km = Keymap::new();
        load_firefox_defaults(&mut km, true);
        let raw = km.list(Mode::Normal);
        let collapsed = collapse_bindings(&raw, true);

        let actions: std::collections::HashSet<_> = raw.iter()
            .filter(|binding| is_alt_tab_digit(binding).is_none() && mark_action_group(binding).is_none())
            .map(|binding| &binding.action)
            .collect();
        assert_eq!(collapsed.len(), actions.len() + 1 + 4);
        assert!(collapsed.iter().any(|b| b.keys == "ma-z"));
        assert!(collapsed.iter().any(|b| b.keys == "mA-Z"));
        assert!(collapsed.iter().any(|b| b.keys == "`a-z"));
        assert!(collapsed.iter().any(|b| b.keys == "`A-Z"));
        assert!(collapsed.iter().any(|row| {
            row.desc == "Toggle bookmarks sidebar" && row.keys == "C-b / C-S-B / C-S-O"
        }));
        assert!(collapsed.iter().any(|b| b.keys == "A-1..8"));
        assert!(collapsed.iter().any(|b| b.keys == "r / C-r / F5"));
        assert!(collapsed.iter().any(|b| b.keys == "x / C-w / C-F4"));
        assert!(collapsed.iter().any(|b| b.keys == "t / C-t"));
        assert!(collapsed.iter().any(|b| b.keys == "g0"));
        assert!(collapsed.iter().any(|b| b.keys == "g$ / A-9"));
        assert!(collapsed.iter().any(|b| b.keys == "gt / C-Tab / C-PageDown"));
        assert!(!collapsed.iter().any(|b| b.keys == "A-3"));

        // Non-contiguous Alt digits must not collapse into a misleading range.
        let sparse = vec![
            BindingInfo { mode: Mode::Normal, lhs: "<A-1>".into(), action: "goto_tab(1)".into(), desc: Some("Switch to tab 1".into()) },
            BindingInfo { mode: Mode::Normal, lhs: "<A-2>".into(), action: "goto_tab(2)".into(), desc: Some("Switch to tab 2".into()) },
            BindingInfo { mode: Mode::Normal, lhs: "<A-8>".into(), action: "goto_tab(8)".into(), desc: Some("Switch to tab 8".into()) },
        ];
        let sparse_collapsed = collapse_bindings(&sparse, true);
        assert!(!sparse_collapsed.iter().any(|b| b.keys == "A-1..8"));
        assert_eq!(sparse_collapsed.len(), 3);
    }

    #[test]
    fn organizes_normal_mode_bindings_into_sections_and_lists_commands() {
        let mut km = Keymap::new();
        load_firefox_defaults(&mut km, true);
        let raw = km.list(Mode::Normal);
        let collapsed = collapse_bindings(&raw, true);
        let grouped = group_bindings(Mode::Normal, &raw, true);

        let keybind_total: usize = grouped
            .iter()
            .filter(|g| g.section != Section::Commands)
            .map(|g| g.items.len())
            .sum();
        assert_eq!(keybind_total, collapsed.len());
        assert!(!grouped.iter().any(|g| g.section == Section::Custom));

        let find_sec = |sec: Section| {
            grouped
                .iter()
                .find(|g| g.section == sec)
                .expect("expected section")
        };
        assert!(find_sec(Section::Marks).items.iter().any(|b| b.keys == "ma-z"));
        assert!(find_sec(Section::Marks).items.iter().any(|b| b.keys == "``"));
        assert!(find_sec(Section::Navigation).items.iter().any(|b| b.keys == "C-o"));
        assert!(find_sec(Section::Navigation).items.iter().any(|b| b.keys == "C-i"));
        assert!(find_sec(Section::PageAndTools).items.iter().any(|b| b.keys == "C-S-I / F12"));
        assert!(find_sec(Section::SidebarsAndBookmarks).items.iter().any(|b| b.keys == "C-j"));

        let cmds = find_sec(Section::Commands);
        for cmd in [":marks", ":jumps", ":session", ":import firefox", ":hibernate", ":pw"] {
            assert!(cmds.items.iter().any(|b| b.keys.contains(cmd)), "missing {cmd}");
        }

        // Insert mode and prefix views must not append the Normal-mode command reference.
        let insert_groups = group_bindings(Mode::Insert, &km.list(Mode::Insert), true);
        assert!(!insert_groups.iter().any(|g| g.section == Section::Commands));
        let prefix_groups = group_bindings(Mode::Normal, &raw, false);
        assert!(!prefix_groups.iter().any(|g| g.section == Section::Commands));

        // Optional bound actions route into their dedicated sections instead of Custom.
        let custom_rows = vec![
            BindingInfo { mode: Mode::Normal, lhs: "<Space>zh".into(), action: "hibernate".into(), desc: Some("Hibernate".into()) },
            BindingInfo { mode: Mode::Normal, lhs: "<Space>pf".into(), action: "pw_fill".into(), desc: Some("Fill".into()) },
            BindingInfo { mode: Mode::Normal, lhs: "<Space>m".into(), action: "toggle_mute".into(), desc: Some("Mute".into()) },
            BindingInfo { mode: Mode::Normal, lhs: "<Space>x".into(), action: "lua_fn(1)".into(), desc: Some("My fn".into()) },
        ];
        let custom_grouped = group_bindings(Mode::Normal, &custom_rows, true);
        assert!(custom_grouped.iter().any(|g| g.section == Section::TabsAndWindows));
        assert!(custom_grouped.iter().any(|g| g.section == Section::PasswordsAndPrivacy));
        assert!(custom_grouped.iter().any(|g| g.section == Section::PageAndTools));
        assert!(custom_grouped.iter().any(|g| g.section == Section::Custom));
    }
}
