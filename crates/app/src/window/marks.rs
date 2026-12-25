use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use browser_core::{
    ContainerId, MarkPosition, Mode, PickerItem, PickerKind, session_url,
};
use gtk4::prelude::WidgetExt;
use webkit6::WebView;

use super::{
    BrowserState, add_tab, cancel_hints_if_active, clear_link_find_if_active, eval_isolated_js,
    is_active_tab, sanitize_for_runtime, set_mode, set_status, should_block_navigation,
    switch_to_tab_index,
};

#[derive(Clone, Debug)]
pub(super) struct PreviousMark {
    tab_id: u64,
    url: String,
    container: ContainerId,
    scroll_y: i32,
}

fn is_private_scope(st: &BrowserState) -> bool {
    st.window_private || st.tabs.get(st.active_index).is_some_and(|t| t.private)
}

fn active_tab_snapshot(st: &BrowserState) -> Option<(u64, String, ContainerId, bool, i32, Option<WebView>)> {
    let tab = st.tabs.get(st.active_index)?;
    Some((
        tab.id,
        tab.url.clone(),
        tab.container.clone(),
        tab.private || st.window_private,
        tab.navigation.scroll_y,
        tab.view(),
    ))
}

pub(super) fn read_scroll_y(
    view: &Option<WebView>,
    fallback: i32,
    done: impl FnOnce(i32) + 'static,
) {
    let Some(wv) = view.as_ref() else {
        done(fallback.max(0));
        return;
    };
    eval_isolated_js(wv, "Math.round(window.scrollY)", move |res| {
        let y = res
            .ok()
            .filter(|v| v.is_number())
            .map(|v| v.to_int32().max(0))
            .unwrap_or_else(|| fallback.max(0));
        done(y);
    });
}

fn record_previous(st: &mut BrowserState, private: bool, prev: PreviousMark) {
    if private {
        st.private_previous_mark = Some(prev);
    } else {
        st.previous_mark = Some(prev);
    }
}

pub(super) fn scroll_live_tab(st: &mut BrowserState, tab_id: u64, y: i32) -> Option<WebView> {
    let tab = st.tabs.iter_mut().find(|t| t.id == tab_id)?;
    tab.navigation.scroll_y = y.max(0);
    tab.navigation.restore_y = None;
    tab.view()
}

pub(super) fn set_mark(state: &Rc<RefCell<BrowserState>>, name: char) {
    if !name.is_ascii_alphabetic() {
        set_status(&state.borrow(), &format!("Invalid mark '{name}'"));
        return;
    }
    let Some((tab_id, url, container, private, fallback_y, view)) =
        active_tab_snapshot(&state.borrow())
    else {
        return;
    };
    if url.trim().is_empty() {
        set_status(&state.borrow(), "No active page to mark");
        return;
    }
    if name.is_ascii_uppercase() && !session_url(&url) {
        set_status(&state.borrow(), "Global marks require an http(s) page");
        return;
    }
    let weak = Rc::downgrade(state);
    read_scroll_y(&view, fallback_y, move |scroll_y| {
        let Some(state) = weak.upgrade() else { return; };
        let Ok(mut st) = state.try_borrow_mut() else { return; };
        let window_private = st.window_private;
        let Some(tab) = st.tabs.iter_mut().find(|t| t.id == tab_id) else { return; };
        let tab_private = tab.private || window_private;
        if tab.url != url || tab_private != private {
            return;
        }
        tab.navigation.scroll_y = scroll_y;
        if name.is_ascii_lowercase() {
            tab.local_marks.insert(name, (url, scroll_y));
            set_status(&st, &format!("Mark '{name}' set (y={scroll_y})"));
            return;
        }
        let pos = MarkPosition {
            url,
            container,
            scroll_y,
        };
        if private {
            st.private_marks.insert(name, pos);
            set_status(&st, &format!("Private mark '{name}' set (y={scroll_y})"));
        } else {
            match st.history.set_mark(name, &pos) {
                Ok(()) => set_status(&st, &format!("Mark '{name}' set (y={scroll_y})")),
                Err(err) => set_status(&st, &format!("Failed to save mark '{name}': {err}")),
            }
        }
    });
}

fn jump_to_position(
    state: &Rc<RefCell<BrowserState>>,
    private: bool,
    preferred_tab_id: Option<u64>,
    pos: MarkPosition,
    status_msg: String,
) {
    let target_idx = {
        let st = state.borrow();
        preferred_tab_id
            .and_then(|id| {
                st.tabs.iter().position(|t| {
                    t.id == id && (t.private || st.window_private) == private && t.url == pos.url
                })
            })
            .or_else(|| {
                st.tabs.iter().position(|t| {
                    (t.private || st.window_private) == private
                        && t.container == pos.container
                        && t.url == pos.url
                })
            })
    };

    if let Some(idx) = target_idx {
        let (tab_id, was_sleeping) = {
            let st = state.borrow();
            let tab = &st.tabs[idx];
            (tab.id, tab.page.is_none())
        };
        switch_to_tab_index(state, idx);
        if was_sleeping {
            if let Some(tab) = state.borrow_mut().tabs.iter_mut().find(|t| t.id == tab_id) {
                tab.navigation.restore_y = Some(pos.scroll_y);
            }
            set_status(&state.borrow(), &status_msg);
        } else {
            let view = scroll_live_tab(&mut state.borrow_mut(), tab_id, pos.scroll_y);
            if let Some(wv) = view {
                eval_isolated_js(&wv, &format!("window.scrollTo(0, {})", pos.scroll_y), |_| {});
            }
            set_status(&state.borrow(), &status_msg);
        }
        return;
    }

    if !session_url(&pos.url) {
        set_status(&state.borrow(), "Mark target is no longer open");
        return;
    }
    let sanitized = {
        let st = state.borrow();
        sanitize_for_runtime(&st.runtime, &pos.url)
    };
    if should_block_navigation("", &sanitized) {
        set_status(&state.borrow(), "Blocked navigation to unsafe mark URL");
        return;
    }
    add_tab(state, Some(sanitized), Some(pos.container), private);
    if pos.scroll_y > 0
        && let Some(tab) = state.borrow_mut().tabs.last_mut()
    {
        tab.navigation.current = tab.url.clone();
        tab.navigation.restore_y = Some(pos.scroll_y);
    }
    set_status(&state.borrow(), &status_msg);
}

pub(super) fn jump_mark(state: &Rc<RefCell<BrowserState>>, name: char) {
    let Some((cur_id, cur_url, cur_container, private, fallback_y, view)) =
        active_tab_snapshot(&state.borrow())
    else {
        return;
    };

    enum Target {
        Local(i32),
        Global {
            preferred_tab_id: Option<u64>,
            pos: MarkPosition,
        },
    }

    let (target, status_msg) = {
        let st = state.borrow();
        if name == '`' {
            let prev = if private {
                st.private_previous_mark.clone()
            } else {
                st.previous_mark.clone()
            };
            let Some(prev) = prev else {
                set_status(&st, "No previous mark position");
                return;
            };
            (
                Target::Global {
                    preferred_tab_id: Some(prev.tab_id),
                    pos: MarkPosition {
                        url: prev.url,
                        container: prev.container,
                        scroll_y: prev.scroll_y,
                    },
                },
                format!("Jumped to previous position (y={})", prev.scroll_y),
            )
        } else if name.is_ascii_lowercase() {
            let Some(tab) = st.tabs.iter().find(|t| t.id == cur_id) else {
                return;
            };
            let Some((saved_url, scroll_y)) = tab.local_marks.get(&name) else {
                set_status(&st, &format!("Mark '{name}' not set"));
                return;
            };
            if saved_url != &tab.url {
                set_status(&st, &format!("Mark '{name}' belongs to another page"));
                return;
            }
            (
                Target::Local((*scroll_y).max(0)),
                format!("Jumped to mark '{name}' (y={})", (*scroll_y).max(0)),
            )
        } else if name.is_ascii_uppercase() {
            let pos = if private {
                st.private_marks.get(&name).cloned()
            } else {
                st.history.marks().ok().and_then(|m| m.get(&name).cloned())
            };
            let Some(pos) = pos else {
                set_status(&st, &format!("Mark '{name}' not set"));
                return;
            };
            if !session_url(&pos.url) {
                set_status(&st, &format!("Mark '{name}' has invalid URL"));
                return;
            }
            (
                Target::Global {
                    preferred_tab_id: None,
                    pos: pos.clone(),
                },
                format!("Jumped to mark '{name}' (y={})", pos.scroll_y),
            )
        } else {
            set_status(&st, &format!("Invalid mark '{name}'"));
            return;
        }
    };

    let weak = Rc::downgrade(state);
    read_scroll_y(&view, fallback_y, move |cur_scroll_y| {
        let Some(state) = weak.upgrade() else { return; };
        let valid_origin = {
            let Ok(mut st) = state.try_borrow_mut() else { return; };
            let same_origin = st
                .tabs
                .iter()
                .find(|t| t.id == cur_id)
                .is_some_and(|t| t.url == cur_url && (t.private || st.window_private) == private);
            if !same_origin {
                return;
            }
            let prev = PreviousMark {
                tab_id: cur_id,
                url: cur_url.clone(),
                container: cur_container.clone(),
                scroll_y: cur_scroll_y,
            };
            record_previous(&mut st, private, prev);
            super::jumplist::record_for_tab(&mut st, cur_id, cur_url.clone(), cur_scroll_y);
            true
        };
        if !valid_origin {
            return;
        }
        match target {
            Target::Local(target_y) => {
                let view = {
                    let Ok(mut st) = state.try_borrow_mut() else { return; };
                    if !is_active_tab(&st, cur_id) {
                        return;
                    }
                    scroll_live_tab(&mut st, cur_id, target_y)
                };
                if let Some(wv) = view {
                    eval_isolated_js(&wv, &format!("window.scrollTo(0, {target_y})"), |_| {});
                }
                if let Ok(st) = state.try_borrow() {
                    set_status(&st, &status_msg);
                }
            }
            Target::Global {
                preferred_tab_id,
                pos,
            } => jump_to_position(&state, private, preferred_tab_id, pos, status_msg),
        }
    });
}

pub(super) fn list_marks(state: &Rc<RefCell<BrowserState>>) {
    cancel_hints_if_active(state);
    clear_link_find_if_active(state);
    let (picker, items) = {
        let mut st = state.borrow_mut();
        let private = is_private_scope(&st);
        let mut items = Vec::new();
        if let Some(tab) = st.tabs.get(st.active_index) {
            for (&name, (url, scroll_y)) in &tab.local_marks {
                if url == &tab.url {
                    items.push(PickerItem {
                        kind: PickerKind::Mark(name),
                        title: format!("local y={scroll_y}"),
                        url: url.clone(),
                        tab_id: Some(tab.id),
                    });
                }
            }
        }
        let global: BTreeMap<char, MarkPosition> = if private {
            st.private_marks.clone()
        } else {
            st.history.marks().unwrap_or_default()
        };
        for (name, pos) in global {
            let label = if private {
                format!("private [{}] y={}", pos.container, pos.scroll_y)
            } else {
                format!("[{}] y={}", pos.container, pos.scroll_y)
            };
            items.push(PickerItem {
                kind: PickerKind::Mark(name),
                title: label,
                url: pos.url,
                tab_id: None,
            });
        }
        if items.is_empty() {
            set_status(&st, "No marks set");
            return;
        }
        st.find_bar.set_visible(false);
        set_mode(&mut st, Mode::Insert);
        (Rc::clone(&st.picker), items)
    };
    picker.open_marks(items);
}

pub(super) fn delete_marks(state: &Rc<RefCell<BrowserState>>, names: &str) {
    let mut deleted = 0usize;
    let mut upper = String::new();
    let mut error = None;
    {
        let mut st = state.borrow_mut();
        let private = is_private_scope(&st);
        let active_idx = st.active_index;
        for ch in names.chars() {
            if ch.is_ascii_lowercase() {
                if let Some(tab) = st.tabs.get_mut(active_idx)
                    && tab.local_marks.remove(&ch).is_some()
                {
                    deleted += 1;
                }
            } else if ch.is_ascii_uppercase() {
                if private {
                    if st.private_marks.remove(&ch).is_some() {
                        deleted += 1;
                    }
                } else if !upper.contains(ch) {
                    upper.push(ch);
                }
            }
        }
        if !upper.is_empty() {
            match st.history.delete_marks(&upper) {
                Ok(count) => deleted += count,
                Err(err) => error = Some(err.to_string()),
            }
        }
        if let Some(err) = error {
            set_status(&st, &format!("Failed to delete marks: {err}"));
        } else if deleted == 0 {
            set_status(&st, "No matching marks");
        } else {
            let label = if deleted == 1 { "mark" } else { "marks" };
            set_status(&st, &format!("Deleted {deleted} {label}"));
        }
    }
}
