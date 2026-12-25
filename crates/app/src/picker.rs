use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use browser_core::{
    PickerItem, PickerKind, PickerMatch, rank_picker_items, resolve_input_with_bangs,
};
use gtk4::pango::EllipsizeMode;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Entry, Label, ListBox, ListBoxRow, Orientation, SelectionMode};

use crate::passwords::Lookup;
use crate::theme::{format_picker_header, format_picker_row_markup};

const MAX_PICKER_ROWS: usize = 12;

pub enum PickerTarget {
    Account(Lookup, String),
    Mark(char),
    Jump(usize),
    OpenTab(u64),
    Url(String),
}

enum PickerMode {
    Pages,
    Accounts(Lookup),
    Marks,
    Jumps,
}

/// Inline fuzzy picker embedded above the bottom status bar.
pub struct Picker {
    pub container: GtkBox,
    header: Label,
    pub entry: Entry,
    pub list_box: ListBox,
    mode: RefCell<PickerMode>,
    items: RefCell<Vec<PickerItem>>,
    ranked: RefCell<Vec<PickerMatch>>,
}

impl Picker {
    pub fn new() -> Rc<Self> {
        let container = GtkBox::new(Orientation::Vertical, 4);
        container.add_css_class("picker-box");
        container.set_margin_start(6);
        container.set_margin_end(6);
        container.set_margin_top(4);
        container.set_margin_bottom(2);
        container.set_visible(false);

        let header = Label::new(None);
        header.add_css_class("picker-header");
        header.set_halign(Align::Start);

        let entry = Entry::builder()
            .placeholder_text("filter tabs, bookmarks, history, or enter URL")
            .hexpand(true)
            .build();
        entry.add_css_class("nvim-entry");

        let list_box = ListBox::new();
        list_box.add_css_class("picker-list");
        list_box.set_selection_mode(SelectionMode::Single);
        list_box.set_activate_on_single_click(true);

        container.append(&header);
        container.append(&entry);
        container.append(&list_box);

        Rc::new(Self {
            container,
            header,
            entry,
            list_box,
            mode: RefCell::new(PickerMode::Pages),
            items: RefCell::new(Vec::new()),
            ranked: RefCell::new(Vec::new()),
        })
    }

    pub fn is_visible(&self) -> bool {
        self.container.is_visible()
    }

    pub fn open(&self, items: Vec<PickerItem>) {
        self.mode.replace(PickerMode::Pages);
        self.entry
            .set_placeholder_text(Some("filter tabs, bookmarks, history, or enter URL"));
        self.header.set_text(&format_picker_header(items.len()));
        self.show_items(items);
    }

    pub fn open_marks(&self, items: Vec<PickerItem>) {
        self.mode.replace(PickerMode::Marks);
        self.entry.set_placeholder_text(Some("filter marks"));
        self.header.set_text(&format!("-- marks ({})", items.len()));
        self.show_items(items);
    }

    pub fn open_jumps(&self, items: Vec<PickerItem>) {
        self.mode.replace(PickerMode::Jumps);
        self.entry.set_placeholder_text(Some("filter jumps"));
        self.header.set_text(&format!("-- jumps ({})", items.len()));
        self.show_items(items);
    }

    pub fn open_accounts(&self, lookup: Lookup, accounts: Vec<String>) {
        self.header
            .set_text(&format!("-- accounts for {}", lookup.host));
        self.entry.set_placeholder_text(Some("filter accounts"));
        self.mode.replace(PickerMode::Accounts(lookup));
        self.show_items(
            accounts
                .into_iter()
                .map(|title| PickerItem {
                    kind: PickerKind::Account,
                    title,
                    url: String::new(),
                    tab_id: None,
                })
                .collect(),
        );
    }

    pub fn choosing_account(&self) -> bool {
        matches!(*self.mode.borrow(), PickerMode::Accounts(_))
    }

    fn show_items(&self, items: Vec<PickerItem>) {
        *self.items.borrow_mut() = items;
        self.entry.set_text("");
        self.refresh();
        self.container.set_visible(true);
        self.entry.grab_focus();
    }

    pub fn close(&self) {
        self.mode.replace(PickerMode::Pages);
        self.container.set_visible(false);
        self.items.borrow_mut().clear();
        self.ranked.borrow_mut().clear();
        self.clear_rows();
        self.entry.set_text("");
    }

    pub fn refresh(&self) {
        let query = self.entry.text().to_string();
        let ranked = {
            let items = self.items.borrow();
            rank_picker_items(&query, &items)
        };

        self.clear_rows();

        {
            let items = self.items.borrow();
            for m in ranked.iter().take(MAX_PICKER_ROWS) {
                let Some(item) = items.get(m.index) else {
                    continue;
                };
                let row = build_row(item);
                self.list_box.append(&row);
            }
        }

        *self.ranked.borrow_mut() = ranked;

        if let Some(first) = self.list_box.row_at_index(0) {
            self.list_box.select_row(Some(&first));
        }
    }

    pub fn move_selection(&self, delta: i32) {
        let count = self.ranked.borrow().len().min(MAX_PICKER_ROWS) as i32;
        if count <= 0 {
            return;
        }
        let current = self
            .list_box
            .selected_row()
            .map(|r| r.index())
            .unwrap_or(0);
        let next = (current + delta).clamp(0, count - 1);
        if let Some(row) = self.list_box.row_at_index(next) {
            self.list_box.select_row(Some(&row));
        }
    }

    pub fn selected_target(
        &self,
        raw_query: &str,
        search_url_template: &str,
        search_bangs: &BTreeMap<String, String>,
    ) -> Option<PickerTarget> {
        let row_idx = self.list_box.selected_row().map(|r| r.index() as usize);
        match &*self.mode.borrow() {
            PickerMode::Accounts(lookup) => {
                let index = self.ranked.borrow().get(row_idx?)?.index;
                let account = self.items.borrow().get(index)?.title.clone();
                return Some(PickerTarget::Account(lookup.clone(), account));
            }
            PickerMode::Marks => {
                let index = self.ranked.borrow().get(row_idx?)?.index;
                return match self.items.borrow().get(index)?.kind {
                    PickerKind::Mark(name) => Some(PickerTarget::Mark(name)),
                    _ => None,
                };
            }
            PickerMode::Jumps => {
                let index = self.ranked.borrow().get(row_idx?)?.index;
                return match self.items.borrow().get(index)?.kind {
                    PickerKind::Jump(jump_idx) => Some(PickerTarget::Jump(jump_idx)),
                    _ => None,
                };
            }
            PickerMode::Pages => {}
        }
        if let Some(idx) = row_idx {
            let ranked = self.ranked.borrow();
            let items = self.items.borrow();
            if let Some(m) = ranked.get(idx)
                && let Some(item) = items.get(m.index)
            {
                if item.kind == PickerKind::Tab
                    && let Some(tab_id) = item.tab_id
                {
                    return Some(PickerTarget::OpenTab(tab_id));
                }
                if !item.url.is_empty() {
                    return Some(PickerTarget::Url(item.url.clone()));
                }
            }
        }

        if !raw_query.trim().is_empty() {
            Some(PickerTarget::Url(resolve_input_with_bangs(
                raw_query,
                search_url_template,
                search_bangs,
            )))
        } else {
            None
        }
    }

    fn clear_rows(&self) {
        while let Some(child) = self.list_box.first_child() {
            self.list_box.remove(&child);
        }
    }
}

fn build_row(item: &PickerItem) -> ListBoxRow {
    let (kind_markup, title_markup, url_markup) = format_picker_row_markup(item);

    let row_box = GtkBox::new(Orientation::Horizontal, 8);
    row_box.set_margin_start(4);
    row_box.set_margin_end(4);
    row_box.set_margin_top(2);
    row_box.set_margin_bottom(2);

    let kind = Label::new(None);
    kind.set_markup(&kind_markup);
    kind.set_width_chars(8);
    kind.set_halign(Align::Start);

    let title = Label::new(None);
    title.set_markup(&title_markup);
    title.set_halign(Align::Start);
    title.set_ellipsize(EllipsizeMode::End);
    title.set_max_width_chars(48);

    row_box.append(&kind);
    row_box.append(&title);

    if let Some(url_markup) = url_markup {
        let url = Label::new(None);
        url.set_markup(&url_markup);
        url.set_halign(Align::Start);
        url.set_hexpand(true);
        url.set_ellipsize(EllipsizeMode::End);
        row_box.append(&url);
    }

    let row = ListBoxRow::new();
    row.set_child(Some(&row_box));
    row
}
