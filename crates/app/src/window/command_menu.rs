use super::*;
use browser_core::KeyChord;
use browser_core::completion::{Completion, needs_pages};
use gtk4::{ListBox, ListBoxRow, SelectionMode, pango::EllipsizeMode};

const PAGE_SIZE: usize = 7;
const MAX_HISTORY_SNAPSHOT: usize = 500;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuMode {
    Complete,
    History,
    ReverseSearch,
}

pub(super) struct CommandMenu {
    pub(super) list: ListBox,
    mode: MenuMode,
    typed: String,
    choices: Vec<Completion>,
    selected: Option<usize>,
    pages: Option<Vec<PickerItem>>,
    history: Vec<String>,
    history_matches: Vec<String>,
    history_index: Option<usize>,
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
            mode: MenuMode::Complete,
            typed: String::new(),
            choices: Vec::new(),
            selected: None,
            pages: None,
            history: Vec::new(),
            history_matches: Vec::new(),
            history_index: None,
        }
    }

    pub(super) fn clear(&mut self) {
        self.mode = MenuMode::Complete;
        self.typed.clear();
        self.choices.clear();
        self.selected = None;
        self.pages = None;
        self.history.clear();
        self.history_matches.clear();
        self.history_index = None;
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
            if st.command_menu.mode == MenuMode::ReverseSearch {
                refresh_reverse_search(&mut st);
            } else {
                refresh(&mut st);
            }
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

fn load_history(st: &BrowserState) -> Vec<String> {
    if active_tab_is_private(st) {
        st.private_command_history.iter().rev().cloned().collect()
    } else {
        st.history.recent_commands(MAX_HISTORY_SNAPSHOT).unwrap_or_default()
    }
}

fn refresh_reverse_search(st: &mut BrowserState) {
    let query = st.command_entry.text().to_string();
    let needle = query.trim().to_ascii_lowercase();
    if st.command_menu.history.is_empty() {
        st.command_menu.history = load_history(st);
    }
    let choices: Vec<Completion> = st
        .command_menu
        .history
        .iter()
        .filter(|cmd| needle.is_empty() || cmd.to_ascii_lowercase().contains(&needle))
        .map(|cmd| Completion {
            label: cmd.clone(),
            line: cmd.clone(),
            detail: "reverse history".to_string(),
        })
        .collect();
    let menu = &mut st.command_menu;
    menu.selected = (!choices.is_empty()).then_some(0);
    menu.choices = choices;
    menu.render();
}

pub(super) fn refresh(st: &mut BrowserState) {
    let line = st.command_entry.text();
    let private = active_tab_is_private(st);
    let menu = &mut st.command_menu;
    menu.mode = MenuMode::Complete;
    menu.history_index = None;
    menu.history_matches.clear();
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

pub(super) fn resolve_submit(st: &mut BrowserState, raw_line: &str) -> String {
    if st.command_menu.mode == MenuMode::ReverseSearch
        && let Some(choice) = st
            .command_menu
            .selected
            .and_then(|idx| st.command_menu.choices.get(idx))
    {
        return choice.line.clone();
    }
    raw_line.to_string()
}

pub(super) fn record_command(st: &mut BrowserState, raw_line: &str) {
    let cmd = raw_line.trim().strip_prefix(':').unwrap_or(raw_line.trim()).trim();
    if cmd.is_empty() || cmd.len() > 2048 || cmd.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return;
    }
    if active_tab_is_private(st) {
        st.private_command_history.retain(|existing| existing != cmd);
        st.private_command_history.push(cmd.to_string());
        if st.private_command_history.len() > MAX_HISTORY_SNAPSHOT {
            let extra = st.private_command_history.len() - MAX_HISTORY_SNAPSHOT;
            st.private_command_history.drain(..extra);
        }
    } else {
        let _ = st.history.record_command(cmd);
    }
}

pub(super) fn invalidate_pages(st: &mut BrowserState) {
    if st.command_menu.pages.take().is_some() && needs_pages(&st.command_menu.typed) {
        dismiss(st);
    }
}

fn dismiss(st: &mut BrowserState) {
    if st.command_menu.mode != MenuMode::Complete || st.command_menu.selected.is_some() {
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

fn step_history(st: &mut BrowserState, older: bool) {
    if st.command_menu.mode != MenuMode::History {
        if !older {
            return;
        }
        let draft = st.command_entry.text().to_string();
        let needle = draft.trim().strip_prefix(':').unwrap_or(draft.trim()).to_ascii_lowercase();
        let history = load_history(st);
        let matches: Vec<String> = history
            .into_iter()
            .filter(|cmd| needle.is_empty() || cmd.to_ascii_lowercase().starts_with(&needle))
            .collect();
        if matches.is_empty() {
            set_status(st, "No matching command history");
            return;
        }
        let menu = &mut st.command_menu;
        menu.mode = MenuMode::History;
        menu.typed = draft;
        menu.history_matches = matches;
        menu.history_index = Some(0);
        menu.choices.clear();
        menu.selected = None;
        menu.render();
        let line = st.command_menu.history_matches[0].clone();
        st.command_entry.set_text(&line);
        st.command_entry.set_position(-1);
        return;
    }

    let menu = &mut st.command_menu;
    let Some(cur) = menu.history_index else { return; };
    if older {
        let next = (cur + 1).min(menu.history_matches.len().saturating_sub(1));
        menu.history_index = Some(next);
        let line = menu.history_matches[next].clone();
        st.command_entry.set_text(&line);
        st.command_entry.set_position(-1);
    } else if cur == 0 {
        let draft = menu.typed.clone();
        menu.clear();
        st.command_entry.set_text(&draft);
        st.command_entry.set_position(-1);
    } else {
        let next = cur - 1;
        menu.history_index = Some(next);
        let line = menu.history_matches[next].clone();
        st.command_entry.set_text(&line);
        st.command_entry.set_position(-1);
    }
}

pub(super) fn handle(st: &mut BrowserState, chord: &KeyChord) -> bool {
    let mods = chord.mods;
    if mods.alt || mods.super_key {
        return false;
    }
    if matches!((&chord.key, mods.ctrl, mods.shift), (Key::Char('r'), true, false)) {
        if st.command_menu.mode != MenuMode::ReverseSearch {
            let typed = st.command_entry.text().to_string();
            let history = load_history(st);
            st.command_menu.mode = MenuMode::ReverseSearch;
            st.command_menu.typed = typed;
            st.command_menu.history = history;
            st.command_menu.history_index = None;
            st.command_menu.history_matches.clear();
            refresh_reverse_search(st);
            if st.command_menu.choices.is_empty() {
                set_status(st, "No matching command history");
            }
        } else if !st.command_menu.choices.is_empty() {
            let len = st.command_menu.choices.len();
            let next = st.command_menu.selected.map_or(0, |i| (i + 1) % len);
            let offset = st.command_menu.offset();
            st.command_menu.selected = Some(next);
            if offset == st.command_menu.offset() {
                let row = st.command_menu.list.row_at_index((next - offset) as i32);
                st.command_menu.list.select_row(row.as_ref());
            } else {
                st.command_menu.render();
            }
        }
        return true;
    }
    if st.command_menu.mode == MenuMode::ReverseSearch {
        let delta = match (&chord.key, mods.ctrl, mods.shift) {
            (Key::Down, false, false)
            | (Key::Char('n'), true, false)
            | (Key::Tab, false, false) => Some(1usize),
            (Key::Up, false, false)
            | (Key::Char('p'), true, false)
            | (Key::Tab, false, true) => Some(st.command_menu.choices.len().saturating_sub(1)),
            (Key::Char('y'), true, false) if !st.command_menu.choices.is_empty() => {
                accept(st, st.command_menu.selected.unwrap_or(0));
                return true;
            }
            (Key::Char('e'), true, false) => {
                dismiss(st);
                return true;
            }
            _ => None,
        };
        if let Some(step) = delta {
            let len = st.command_menu.choices.len();
            if len > 0 {
                let offset = st.command_menu.offset();
                let next = (st.command_menu.selected.unwrap_or(0) + step) % len;
                st.command_menu.selected = Some(next);
                if offset == st.command_menu.offset() {
                    let row = st.command_menu.list.row_at_index((next - offset) as i32);
                    st.command_menu.list.select_row(row.as_ref());
                } else {
                    st.command_menu.render();
                }
            }
            return true;
        }
        return false;
    }
    match (&chord.key, mods.ctrl, mods.shift) {
        (Key::Up, false, false)
            if st.command_menu.mode == MenuMode::History || st.command_menu.selected.is_none() =>
        {
            step_history(st, true);
            return true;
        }
        (Key::Down, false, false) if st.command_menu.mode == MenuMode::History => {
            step_history(st, false);
            return true;
        }
        (Key::Char('y'), true, false) if st.command_menu.mode == MenuMode::History => {
            st.command_menu.clear();
            return true;
        }
        (Key::Char('e'), true, false) if st.command_menu.mode == MenuMode::History => {
            dismiss(st);
            return true;
        }
        _ => {}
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
