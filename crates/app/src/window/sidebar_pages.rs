use super::*;

pub(super) fn wire_rename(state: &Rc<RefCell<BrowserState>>) {
    let sidebar = Rc::clone(&state.borrow().sidebar);
    let focus = gtk4::EventControllerFocus::new();
    let weak = Rc::downgrade(state);
    focus.connect_leave(move |_| {
        let Some(state) = weak.upgrade() else { return };
        let sidebar = Rc::clone(&state.borrow().sidebar);
        if sidebar.rename_id.take().is_some() {
            sidebar.rename_entry.set_visible(false);
            set_mode(&mut state.borrow_mut(), Mode::Normal);
        }
    });
    sidebar.rename_entry.add_controller(focus);

    let weak = Rc::downgrade(state);
    sidebar.rename_entry.connect_activate(move |entry| {
        let Some(state) = weak.upgrade() else { return };
        let sidebar = Rc::clone(&state.borrow().sidebar);
        let Some(id) = sidebar.rename_id.get() else {
            return;
        };
        let title = entry.text();
        if title.trim().is_empty() {
            set_status(
                &state.borrow(),
                "Enter a bookmark title or press Esc to cancel",
            );
            return;
        }
        sidebar.focus_selection();
        if active_tab_is_private(&state.borrow()) {
            return;
        }
        let result = state.borrow().history.rename_bookmark(id, title.trim());
        match result {
            Ok(true) => set_status(&state.borrow(), "Bookmark renamed"),
            Ok(false) => set_status(&state.borrow(), "Bookmark no longer exists"),
            Err(err) => set_status(&state.borrow(), &format!("Rename failed: {err}")),
        }
        refresh_page_sidebars(&state, SidebarKind::Bookmarks);
    });
}

pub(super) fn handle(state: &Rc<RefCell<BrowserState>>, action: PageAction) {
    let (sidebar, history, private) = {
        let st = state.borrow();
        (
            Rc::clone(&st.sidebar),
            Rc::clone(&st.history),
            active_tab_is_private(&st),
        )
    };
    let Some(kind) = sidebar.active_kind() else {
        return;
    };
    let selected = sidebar.selected_entry();
    let url = selected.as_ref().and_then(|(_, entry)| entry.url());
    match (action, url) {
        (PageAction::Pending('d'), _) => set_status(&state.borrow(), "d  delete with dd"),
        (PageAction::Pending(_), _) => set_status(&state.borrow(), "y  copy with yy"),
        (PageAction::Cancel, _) => set_status(&state.borrow(), "Ready"),
        (PageAction::Undo | PageAction::Rename | PageAction::Delete, _)
            if private && kind != SidebarKind::Marks =>
        {
            set_status(
                &state.borrow(),
                "Private tabs cannot edit bookmarks or history",
            );
        }
        (
            PageAction::NewTab | PageAction::Background | PageAction::Rename | PageAction::Undo,
            _,
        ) if kind == SidebarKind::Marks => {
            set_status(
                &state.borrow(),
                "Marks support o/Enter jump, dd delete, yy copy",
            );
        }
        (PageAction::Undo | PageAction::Rename, _) if kind == SidebarKind::History => {
            set_status(&state.borrow(), "Rename and undo are for bookmarks only");
        }
        (PageAction::Undo, _) => {
            let deleted = state.borrow_mut().deleted_bookmarks.pop_back();
            let Some(deleted) = deleted else {
                set_status(&state.borrow(), "No bookmark deletion to undo");
                return;
            };
            match history.restore_bookmark(&deleted) {
                Ok(restored) => {
                    refresh_page_sidebars(state, kind);
                    sidebar.select_url(&deleted.url);
                    let message = if restored {
                        "Bookmark restored"
                    } else {
                        "Kept existing bookmark"
                    };
                    set_status(&state.borrow(), message);
                }
                Err(err) => {
                    state.borrow_mut().deleted_bookmarks.push_back(deleted);
                    set_status(&state.borrow(), &format!("Undo failed: {err}"));
                }
            }
        }
        (PageAction::Open, _) => {
            if let Some((idx, _)) = selected {
                activate_sidebar_row(state, idx);
            }
        }
        (_, None) => set_status(&state.borrow(), "Select a page first"),
        (PageAction::Yank, Some(url)) => {
            let st = state.borrow();
            set_clipboard_text(&st.window.clipboard(), url);
            set_status(&st, "Copied URL");
        }
        (PageAction::NewTab | PageAction::Background, Some(url)) => {
            let (url, container) = {
                let st = state.borrow();
                let target = sanitize_for_runtime(&st.runtime, url);
                let tab = st.tabs.get(st.active_index);
                if should_block_navigation(&target) {
                    set_status(&st, "Blocked unsafe sidebar URL");
                    return;
                }
                (target, tab.map(|t| t.container.clone()))
            };
            add_tab_with_options(
                state,
                Some(url),
                container,
                private,
                action == PageAction::NewTab,
                None,
            );
        }
        (PageAction::Rename, _) => {
            let Some((_, SidebarEntry::Bookmark(bookmark))) = selected else {
                return;
            };
            sidebar.rename_id.set(Some(bookmark.id));
            sidebar.rename_entry.set_text(&bookmark.title);
            sidebar.rename_entry.set_visible(true);
            set_mode(&mut state.borrow_mut(), Mode::Insert);
            sidebar.rename_entry.grab_focus();
            sidebar.rename_entry.select_region(0, -1);
            set_status(
                &state.borrow(),
                "Rename bookmark   Return save   Esc cancel",
            );
        }
        (PageAction::Delete, _) => {
            if let Some((_, SidebarEntry::Mark { name, .. })) = selected {
                marks::delete_marks(state, &name.to_string());
                return;
            }
            let result = match selected {
                Some((_, SidebarEntry::Bookmark(bookmark))) => {
                    history.delete_bookmark(bookmark.id).map(|deleted| {
                        let Some(deleted) = deleted else {
                            return "Bookmark no longer exists";
                        };
                        let mut st = state.borrow_mut();
                        if st.deleted_bookmarks.len() == 50 {
                            st.deleted_bookmarks.pop_front();
                        }
                        st.deleted_bookmarks.push_back(deleted);
                        "Bookmark deleted   u undo"
                    })
                }
                Some((_, SidebarEntry::History(url))) => history
                    .delete_history_url(&url)
                    .map(|_| "Removed visits to this URL"),
                _ => return,
            };
            match result {
                Ok(message) => {
                    refresh_page_sidebars(state, kind);
                    set_status(&state.borrow(), message);
                }
                Err(err) => set_status(&state.borrow(), &format!("Delete failed: {err}")),
            }
        }
    }
}
