use super::*;
use browser_core::KeyChord;
use browser_core::completion::{Completion, needs_pages};
use gtk4::{ListBox, ListBoxRow, SelectionMode, pango::EllipsizeMode};

const PAGE_SIZE: usize = 7;

pub(super) struct CommandMenu {
    pub(super) list: ListBox,
    typed: String,
    choices: Vec<Completion>,
    selected: Option<usize>,
    pages: Option<Vec<PickerItem>>,
}

impl CommandMenu {
    pub(super) fn new() -> Self {
        let list = ListBox::new();
        list.set_valign(Align::End);
        list.set_can_focus(false);
        list.set_selection_mode(SelectionMode::Single);
        list.set_activate_on_single_click(true);
        list.add_css_class("picker-list");
        list.set_visible(false);
        Self {
            list,
            typed: String::new(),
            choices: Vec::new(),
            selected: None,
            pages: None,
        }
    }

    pub(super) fn clear(&mut self) {
        self.typed.clear();
        self.choices.clear();
        self.selected = None;
        self.pages = None;
        self.render();
    }

    fn offset(&self) -> usize {
        self.selected.unwrap_or(0) / PAGE_SIZE * PAGE_SIZE
    }

    fn render(&self) {
        while let Some(row) = self.list.first_child() {
            self.list.remove(&row);
        }
        for (idx, item) in self
            .choices
            .iter()
            .enumerate()
            .skip(self.offset())
            .take(PAGE_SIZE)
        {
            let row = ListBoxRow::new();
            row.set_focusable(false);
            let line = GtkBox::new(Orientation::Horizontal, 12);
            let label = Label::new(Some(&sanitize_display_text(&item.label)));
            label.set_xalign(0.0);
            label.set_width_chars(18);
            label.set_ellipsize(EllipsizeMode::Middle);
            let detail = Label::new(Some(&sanitize_display_text(&item.detail)));
            detail.set_xalign(0.0);
            detail.set_hexpand(true);
            detail.set_ellipsize(EllipsizeMode::End);
            detail.add_css_class("dim-label");
            line.append(&label);
            line.append(&detail);
            row.set_child(Some(&line));
            self.list.append(&row);
            if self.selected == Some(idx) {
                self.list.select_row(Some(&row));
            }
        }
        self.list.set_visible(!self.choices.is_empty());
    }
}

pub(super) fn wire(state: &Rc<RefCell<BrowserState>>) {
    let st = state.borrow();
    let weak = Rc::downgrade(state);
    st.command_entry.connect_changed(move |_| {
        // Preview writes already hold the state borrow. Only user edits start a new match.
        if let Some(state) = weak.upgrade()
            && let Ok(mut st) = state.try_borrow_mut()
            && st.mode == Mode::Command
        {
            refresh(&mut st);
        }
    });
    let focus = gtk4::EventControllerFocus::new();
    let weak = Rc::downgrade(state);
    focus.connect_leave(move |_| {
        if let Some(state) = weak.upgrade()
            && let Ok(mut st) = state.try_borrow_mut()
        {
            dismiss(&mut st);
        }
    });
    st.command_entry.add_controller(focus);
    let weak = Rc::downgrade(state);
    st.command_menu.list.connect_row_activated(move |_, row| {
        if let Some(state) = weak.upgrade() {
            let mut st = state.borrow_mut();
            let index = st.command_menu.offset() + row.index() as usize;
            accept(&mut st, index);
        }
    });
}

pub(super) fn refresh(st: &mut BrowserState) {
    let line = st.command_entry.text();
    let private = active_tab_is_private(st);
    let menu = &mut st.command_menu;
    let pages = if !private && needs_pages(&line) {
        menu.pages
            .get_or_insert_with(|| {
                let mut pages = Vec::new();
                append_saved_pages(&st.history, &mut pages);
                pages
            })
            .as_slice()
    } else {
        &[]
    };
    let mut containers = Vec::new();
    if !private {
        containers.extend(st.sessions.keys().map(|id| id.as_str().to_owned()));
        containers.sort();
    }
    menu.choices = st.runtime.complete_command(&line, pages, &containers);
    menu.typed = line.to_string();
    menu.selected = None;
    menu.render();
}

pub(super) fn invalidate_pages(st: &mut BrowserState) {
    if st.command_menu.pages.take().is_some() && needs_pages(&st.command_menu.typed) {
        dismiss(st);
    }
}

fn dismiss(st: &mut BrowserState) {
    if st.command_menu.selected.is_some() {
        st.command_entry.set_text(&st.command_menu.typed);
        st.command_entry.set_position(-1);
    }
    st.command_menu.clear();
}

fn accept(st: &mut BrowserState, index: usize) {
    if let Some(choice) = st.command_menu.choices.get(index) {
        st.command_entry.set_text(&choice.line);
        st.command_entry.set_position(-1);
        st.command_menu.clear();
    }
}

pub(super) fn handle(st: &mut BrowserState, chord: &KeyChord) -> bool {
    let mods = chord.mods;
    if mods.alt || mods.super_key {
        return false;
    }
    let backwards = match (&chord.key, mods.ctrl, mods.shift) {
        (Key::Tab, false, shift) => shift,
        (Key::Down, false, false) | (Key::Char('n'), true, false) => false,
        (Key::Up, false, false) | (Key::Char('p'), true, false) => true,
        (Key::Char('y'), true, false) if !st.command_menu.choices.is_empty() => {
            accept(st, st.command_menu.selected.unwrap_or(0));
            return true;
        }
        (Key::Char('e'), true, false) if !st.command_menu.choices.is_empty() => {
            dismiss(st);
            return true;
        }
        _ => return false,
    };
    if st.command_menu.choices.is_empty() {
        refresh(st);
    }
    let menu = &mut st.command_menu;
    let len = menu.choices.len();
    if len > 0 {
        let index = if backwards {
            (menu.selected.unwrap_or(0) + len - 1) % len
        } else {
            menu.selected.map_or(0, |i| (i + 1) % len)
        };
        let offset = menu.offset();
        menu.selected = Some(index);
        st.command_entry.set_text(&menu.choices[index].line);
        st.command_entry.set_position(-1);
        if offset == menu.offset() {
            let row = menu.list.row_at_index((index - offset) as i32);
            menu.list.select_row(row.as_ref());
        } else {
            menu.render();
        }
    }
    true
}
