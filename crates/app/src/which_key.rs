use std::cell::Cell;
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
const MAX_PANEL_HEIGHT: i32 = 260;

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
        flow.set_max_children_per_line(6);
        flow.set_column_spacing(20);
        flow.set_row_spacing(4);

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
        let header = format_header_markup(mode, prefix, bindings.len());
        self.header_label.set_markup(&header);

        if bindings.is_empty() {
            let empty = Label::new(None);
            empty.set_markup(&format!(
                "<span foreground=\"{FG_COMMENT}\">-- no bindings</span>"
            ));
            empty.set_halign(Align::Start);
            self.flow.insert(&empty, -1);
        } else {
            for b in bindings {
                let label = Label::new(None);
                label.set_markup(&format_binding_markup(b));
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

fn format_header_markup(mode: Mode, prefix: &[browser_core::KeyChord], count: usize) -> String {
    let mode_name = markup_escape_text(mode.name());
    if prefix.is_empty() {
        format!(
            "<span foreground=\"{FG_COMMENT}\">-- which-key ({mode_name}, {count})</span>"
        )
    } else {
        let prefix_str = markup_escape_text(&KeySeq(prefix.to_vec()).to_string());
        format!(
            "<span foreground=\"{FG_COMMENT}\">-- which-key:</span> <span foreground=\"{AMBER}\" weight=\"bold\">{prefix_str}</span> <span foreground=\"{FG_COMMENT}\">({mode_name}, {count})</span>"
        )
    }
}

fn format_binding_markup(binding: &BindingInfo) -> String {
    let key = markup_escape_text(&binding.lhs);
    let desc = binding
        .desc
        .as_deref()
        .filter(|d| !d.trim().is_empty())
        .unwrap_or(binding.action.as_str());
    let desc_escaped = markup_escape_text(desc);
    format!(
        "<span foreground=\"{CYAN}\" weight=\"bold\">{key}</span> <span foreground=\"{FG_COMMENT}\">→</span> <span foreground=\"{FG}\">{desc_escaped}</span>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use browser_core::parse_key_seq;

    #[test]
    fn formats_which_key_header_and_binding_with_escaping() {
        let binding = BindingInfo {
            mode: Mode::Normal,
            lhs: "<C-t>".to_string(),
            action: "new_tab".to_string(),
            desc: Some("Open <new> & tab".to_string()),
        };
        let row = format_binding_markup(&binding);
        assert!(row.contains("&lt;C-t&gt;"));
        assert!(row.contains("Open &lt;new&gt; &amp; tab"));
        assert!(row.contains("→"));

        let prefix = parse_key_seq("<Space>", " ").unwrap().0;
        let hdr = format_header_markup(Mode::Normal, &prefix, 3);
        assert!(hdr.contains(">Space<"));
        assert!(hdr.contains("(normal, 3)"));

        let full_hdr = format_header_markup(Mode::Normal, &[], 12);
        assert!(full_hdr.contains("(normal, 12)"));
    }
}
