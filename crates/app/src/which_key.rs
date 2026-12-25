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
const FG_COMMENT: &str = "#545454";
const MAX_PANEL_HEIGHT: i32 = 280;

#[derive(Debug, Clone, PartialEq, Eq)]
struct DisplayBinding {
    keys: String,
    desc: String,
}

pub struct WhichKey {
    pub container: GtkBox,
    header_label: Label,
    flow: FlowBox,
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

        let flow = FlowBox::new();
        flow.add_css_class("which-key-grid");
        flow.set_orientation(Orientation::Horizontal);
        flow.set_selection_mode(SelectionMode::None);
        flow.set_homogeneous(false);
        flow.set_min_children_per_line(2);
        flow.set_max_children_per_line(4);
        flow.set_column_spacing(24);
        flow.set_row_spacing(6);

        let scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(MAX_PANEL_HEIGHT)
            .child(&flow)
            .build();
        scroll.add_css_class("nvim-scroll");

        container.append(&header_row);
        container.append(&scroll);

        Rc::new(Self {
            container,
            header_label,
            flow,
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
        let display = collapse_bindings(bindings, prefix.is_empty());
        let header = format_header_markup(mode, prefix, display.len());
        self.header_label.set_markup(&header);

        if display.is_empty() {
            let empty = Label::new(None);
            empty.set_markup(&format!(
                "<span foreground=\"{FG_COMMENT}\">-- no bindings</span>"
            ));
            empty.set_halign(Align::Start);
            self.flow.insert(&empty, -1);
        } else {
            for item in &display {
                let label = Label::new(None);
                label.set_markup(&format_display_markup(item));
                label.set_halign(Align::Start);
                label.set_ellipsize(EllipsizeMode::End);
                label.add_css_class("which-key-item");
                self.flow.insert(&label, -1);
            }
        }

        self.auto_pending.set(auto_pending);
        self.container.set_visible(true);
    }

    fn clear(&self) {
        while let Some(child) = self.flow.first_child() {
            self.flow.remove(&child);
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

fn collapse_bindings(bindings: &[BindingInfo], is_top_level: bool) -> Vec<DisplayBinding> {
    if !is_top_level {
        return bindings
            .iter()
            .map(|b| DisplayBinding {
                keys: shorten_lhs(&b.lhs),
                desc: binding_desc(b).to_string(),
            })
            .collect();
    }

    let mut alt_digits: Vec<u8> = Vec::new();
    for b in bindings {
        if let Some(d) = is_alt_tab_digit(b) {
            alt_digits.push(d);
        }
    }
    alt_digits.sort_unstable();
    alt_digits.dedup();
    let collapse_alt_digits = alt_digits.len() >= 3
        && alt_digits.windows(2).all(|w| w[1] == w[0] + 1);
    let min_digit = alt_digits.first().copied().unwrap_or(1);
    let max_digit = alt_digits.last().copied().unwrap_or(8);

    struct Group {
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
            DisplayBinding {
                keys: g.keys.join(" / "),
                desc: g.desc,
            }
        })
        .collect()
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
}
