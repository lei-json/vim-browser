use std::cell::RefCell;
use std::rc::Rc;

use browser_core::{ContainerId, Mode, PickerItem, PickerKind, session_url};
use gtk4::prelude::WidgetExt;
use webkit6::prelude::WebViewExt;

use super::marks::{read_scroll_y, scroll_live_tab};
use super::{
    BrowserState, add_tab, cancel_hints_if_active, clear_link_find_if_active, eval_isolated_js,
    sanitize_for_runtime, set_mode, set_status, should_block_navigation, switch_to_tab_index,
};

const MAX_JUMPS: usize = 100;
const SAME_SPOT_PX: i32 = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct JumpPoint {
    pub(super) tab_id: u64,
    pub(super) url: String,
    pub(super) container: ContainerId,
    pub(super) scroll_y: i32,
}

#[derive(Default)]
pub(super) struct JumpList {
    entries: Vec<JumpPoint>,
    cursor: usize,
}

impl JumpList {
    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.cursor = 0;
    }

    pub(super) fn record(&mut self, point: JumpPoint) {
        if !session_url(&point.url) {
            return;
        }
        let scroll_y = point.scroll_y.max(0);
        let point = JumpPoint { scroll_y, ..point };
        if self.cursor < self.entries.len() {
            self.entries.truncate(self.cursor);
        }
        if let Some(last) = self.entries.last_mut()
            && last.url == point.url
            && last.container == point.container
            && (last.scroll_y - point.scroll_y).abs() <= SAME_SPOT_PX
        {
            *last = point;
            self.cursor = self.entries.len();
            return;
        }
        if self.entries.len() >= MAX_JUMPS {
            self.entries.remove(0);
        }
        self.entries.push(point);
        self.cursor = self.entries.len();
    }

    fn step_back(&mut self, current: JumpPoint) -> Option<JumpPoint> {
        if self.entries.is_empty() || self.cursor == 0 {
            return None;
        }
        if self.cursor == self.entries.len() && session_url(&current.url) {
            let duplicate = self.entries.last().is_some_and(|last| {
                last.url == current.url
                    && last.container == current.container
                    && (last.scroll_y - current.scroll_y).abs() <= SAME_SPOT_PX
            });
            if !duplicate {
                if self.entries.len() >= MAX_JUMPS {
                    self.entries.remove(0);
                    self.cursor = self.cursor.saturating_sub(1);
                }
                self.entries.push(JumpPoint {
                    scroll_y: current.scroll_y.max(0),
                    ..current
                });
            }
        }
        if self.cursor == 0 {
            return None;
        }
        self.cursor -= 1;
        self.entries.get(self.cursor).cloned()
    }

    fn step_forward(&mut self) -> Option<JumpPoint> {
        if self.cursor + 1 >= self.entries.len() {
            return None;
        }
        self.cursor += 1;
        self.entries.get(self.cursor).cloned()
    }

    fn jump_to_index(&mut self, index: usize) -> Option<JumpPoint> {
        let point = self.entries.get(index)?.clone();
        self.cursor = index;
        Some(point)
    }

    #[cfg(test)]
    fn cursor(&self) -> usize {
        self.cursor
    }
}

fn list_mut(st: &mut BrowserState, private: bool) -> &mut JumpList {
    if private {
        &mut st.private_jumplist
    } else {
        &mut st.jumplist
    }
}

fn is_private_scope(st: &BrowserState) -> bool {
    st.window_private || st.tabs.get(st.active_index).is_some_and(|t| t.private)
}

pub(super) fn record_for_tab(st: &mut BrowserState, tab_id: u64, url: String, scroll_y: i32) {
    let window_private = st.window_private;
    let Some((container, private)) = st
        .tabs
        .iter()
        .find(|t| t.id == tab_id)
        .map(|t| (t.container.clone(), t.private || window_private))
    else {
        return;
    };
    list_mut(st, private).record(JumpPoint {
        tab_id,
        url,
        container,
        scroll_y,
    });
}

fn apply_jump(state: &Rc<RefCell<BrowserState>>, private: bool, point: JumpPoint) {
    if !session_url(&point.url) {
        set_status(&state.borrow(), "Jump target URL is invalid");
        return;
    }

    // 1. Prefer an already open tab (live or sleeping) showing this exact URL and container.
    let exact_tab = {
        let st = state.borrow();
        st.tabs.iter().position(|t| {
            (t.private || st.window_private) == private
                && t.container == point.container
                && t.url == point.url
        })
    };
    if let Some(idx) = exact_tab {
        let (tab_id, was_sleeping) = {
            let st = state.borrow();
            let tab = &st.tabs[idx];
            (tab.id, tab.page.is_none())
        };
        switch_to_tab_index(state, idx);
        if was_sleeping {
            if let Some(tab) = state.borrow_mut().tabs.iter_mut().find(|t| t.id == tab_id) {
                tab.navigation.restore_y = Some(point.scroll_y);
            }
        } else {
            let view = scroll_live_tab(&mut state.borrow_mut(), tab_id, point.scroll_y);
            if let Some(wv) = view {
                eval_isolated_js(&wv, &format!("window.scrollTo(0, {})", point.scroll_y), |_| {});
            }
        }
        return;
    }

    // 2. Otherwise reuse the originating tab if it shares privacy and container.
    let sanitized = {
        let st = state.borrow();
        sanitize_for_runtime(&st.runtime, &point.url)
    };
    if should_block_navigation(&sanitized) {
        set_status(&state.borrow(), "Blocked navigation to unsafe jump URL");
        return;
    }
    let reuse_idx = {
        let st = state.borrow();
        st.tabs.iter().position(|t| {
            t.id == point.tab_id
                && (t.private || st.window_private) == private
                && t.container == point.container
        })
    };
    if let Some(idx) = reuse_idx {
        let view = {
            let mut st = state.borrow_mut();
            let tab = &mut st.tabs[idx];
            tab.navigation.skip_next_jump = true;
            tab.navigation.current = sanitized.clone();
            tab.navigation.scroll_y = point.scroll_y.max(0);
            tab.navigation.restore_y = (point.scroll_y > 0).then_some(point.scroll_y);
            tab.url = sanitized.clone();
            tab.view()
        };
        switch_to_tab_index(state, idx);
        if let Some(wv) = view {
            wv.load_uri(&sanitized);
        }
        return;
    }

    // 3. Otherwise open a new tab in the original container and restore scroll position.
    add_tab(state, Some(sanitized), Some(point.container), private);
    if point.scroll_y > 0
        && let Some(tab) = state.borrow_mut().tabs.last_mut()
    {
        tab.navigation.current = tab.url.clone();
        tab.navigation.restore_y = Some(point.scroll_y);
    }
}

pub(super) fn jump_back(state: &Rc<RefCell<BrowserState>>) {
    let Some((tab_id, url, container, private, fallback_y, view)) = ({
        let st = state.borrow();
        st.tabs.get(st.active_index).map(|t| {
            (
                t.id,
                t.url.clone(),
                t.container.clone(),
                t.private || st.window_private,
                t.navigation.scroll_y,
                t.view(),
            )
        })
    }) else {
        return;
    };
    let weak = Rc::downgrade(state);
    read_scroll_y(&view, fallback_y, move |cur_y| {
        let Some(state) = weak.upgrade() else { return; };
        let next = {
            let Ok(mut st) = state.try_borrow_mut() else { return; };
            list_mut(&mut st, private).step_back(JumpPoint {
                tab_id,
                url,
                container,
                scroll_y: cur_y,
            })
        };
        if let Some(point) = next {
            apply_jump(&state, private, point);
        } else if let Ok(st) = state.try_borrow() {
            set_status(&st, "At oldest jump");
        }
    });
}

pub(super) fn jump_forward(state: &Rc<RefCell<BrowserState>>) {
    let next = {
        let mut st = state.borrow_mut();
        let private = is_private_scope(&st);
        (private, list_mut(&mut st, private).step_forward())
    };
    if let (private, Some(point)) = next {
        apply_jump(state, private, point);
    } else {
        set_status(&state.borrow(), "At newest jump");
    }
}

pub(super) fn jump_to_index(state: &Rc<RefCell<BrowserState>>, index: usize) {
    let next = {
        let mut st = state.borrow_mut();
        let private = is_private_scope(&st);
        (private, list_mut(&mut st, private).jump_to_index(index))
    };
    if let (private, Some(point)) = next {
        apply_jump(state, private, point);
    }
}

pub(super) fn list_jumps(state: &Rc<RefCell<BrowserState>>) {
    cancel_hints_if_active(state);
    clear_link_find_if_active(state);
    let (picker, items) = {
        let mut st = state.borrow_mut();
        let private = is_private_scope(&st);
        let jl = if private {
            &st.private_jumplist
        } else {
            &st.jumplist
        };
        if jl.entries.is_empty() {
            set_status(&st, "Jumplist is empty");
            return;
        }
        let items: Vec<PickerItem> = jl
            .entries
            .iter()
            .enumerate()
            .rev()
            .map(|(idx, p)| {
                let marker = if idx == jl.cursor { ">" } else { " " };
                PickerItem {
                    kind: PickerKind::Jump(idx),
                    title: format!("{marker} [{}] y={}", p.container, p.scroll_y),
                    url: p.url.clone(),
                    tab_id: Some(p.tab_id),
                }
            })
            .collect();
        st.find_bar.set_visible(false);
        set_mode(&mut st, Mode::Insert);
        (Rc::clone(&st.picker), items)
    };
    picker.open_jumps(items);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(tab_id: u64, url: &str, scroll_y: i32) -> JumpPoint {
        JumpPoint {
            tab_id,
            url: url.to_string(),
            container: ContainerId::default(),
            scroll_y,
        }
    }

    #[test]
    fn steps_back_forward_truncates_branch_and_caps_entries() {
        let mut jl = JumpList::default();
        jl.record(pt(1, "https://a.example", 100));
        jl.record(pt(1, "https://b.example", 250));
        jl.record(pt(1, "https://b.example", 260)); // merges within 40px
        assert_eq!(jl.entries.len(), 2);
        assert_eq!(jl.entries[1].scroll_y, 260);

        let b = jl.step_back(pt(1, "https://c.example", 400)).unwrap();
        assert_eq!(b.url, "https://b.example");
        assert_eq!(jl.cursor(), 1);
        let a = jl.step_back(pt(1, "https://b.example", 260)).unwrap();
        assert_eq!(a.url, "https://a.example");
        assert!(jl.step_back(pt(1, "https://a.example", 100)).is_none());

        let fwd_b = jl.step_forward().unwrap();
        assert_eq!(fwd_b.url, "https://b.example");
        // Recording a new jump drops the forward branch.
        jl.record(pt(1, "https://d.example", 50));
        assert!(jl.step_forward().is_none());
        assert_eq!(jl.entries.len(), 2);

        // Non-http(s) URLs are rejected.
        jl.record(pt(1, "javascript:alert(1)", 0));
        assert_eq!(jl.entries.len(), 2);

        for i in 0..120 {
            jl.record(pt(1, &format!("https://s{i}.example"), i));
        }
        assert_eq!(jl.entries.len(), MAX_JUMPS);
    }
}
