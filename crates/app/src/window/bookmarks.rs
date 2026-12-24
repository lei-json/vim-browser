use super::*;

pub(super) fn toggle_bar(state: &Rc<RefCell<BrowserState>>) {
    let bar = state.borrow().bookmark_bar.clone();
    bar.set_visible(!bar.is_visible());
    if bar.is_visible() {
        render_bar(state);
        bar.child_focus(gtk4::DirectionType::TabForward);
    } else {
        focus_active_webview(state);
    }
}

pub(super) fn refresh(state: &Rc<RefCell<BrowserState>>) {
    let coord = Rc::clone(&state.borrow().session_coord);
    for (_, weak) in coord.windows.borrow().iter() {
        if let Some(window) = weak.upgrade() {
            render_bar(&window);
            refresh_sidebar_if_open(&window);
        }
    }
}

fn render_bar(state: &Rc<RefCell<BrowserState>>) {
    let bar = state.borrow().bookmark_bar.clone();
    if !bar.is_visible() {
        return;
    }
    while let Some(child) = bar.first_child() {
        bar.remove(&child);
    }
    let Ok(items) = state.borrow().history.list_bookmarks() else {
        bar.append(&Label::new(Some("Could not read bookmarks")));
        return;
    };
    if items.is_empty() {
        bar.append(&Label::new(Some(
            "No bookmarks yet. Use :bookmark to add one",
        )));
    }
    for item in items.into_iter().take(100) {
        let title = if item.title.is_empty() {
            &item.url
        } else {
            &item.title
        };
        let button = Button::with_label(
            &sanitize_display_text(title)
                .chars()
                .take(30)
                .collect::<String>(),
        );
        button.add_css_class("ws-tab");
        button.set_tooltip_text(Some(&item.url));
        let weak = Rc::downgrade(state);
        button.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                let url = sanitize_for_runtime(&state.borrow().runtime, &item.url);
                navigate_active_tab_checked(&state, &url, true);
            }
        });
        bar.append(&button);
    }
}

pub(super) fn bar_key(state: &Rc<RefCell<BrowserState>>, key: &Key) -> bool {
    let (bar, focus) = {
        let st = state.borrow();
        let Some(focus) = GtkWindowExt::focus(&st.window) else {
            return false;
        };
        if !focus.is_ancestor(&st.bookmark_bar) {
            return false;
        }
        (st.bookmark_bar.clone(), focus)
    };
    match key {
        Key::Char('h') | Key::Left => {
            bar.child_focus(gtk4::DirectionType::Left);
        }
        Key::Char('l') | Key::Right => {
            bar.child_focus(gtk4::DirectionType::Right);
        }
        Key::Return | Key::Char('o') => {
            if let Ok(button) = focus.downcast::<Button>() {
                button.emit_clicked();
            }
        }
        Key::Escape => focus_active_webview(state),
        Key::Char('q') => toggle_bar(state),
        _ => return false,
    }
    true
}

pub(super) fn open_library(state: &Rc<RefCell<BrowserState>>) {
    let st = state.borrow();
    let win = ApplicationWindow::builder()
        .transient_for(&st.window)
        .destroy_with_parent(true)
        .title("Library")
        .default_width(680)
        .default_height(500)
        .build();
    win.add_css_class("nvim-dialog");
    let sidebar = Sidebar::new();
    sidebar.search_entry.set_editable(true);
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.append(&sidebar.container);
    let help = Label::new(Some(
        "b bookmarks    h history    / filter    j/k move    o open    q close",
    ));
    help.add_css_class("status-line");
    root.append(&help);
    win.set_child(Some(&root));
    let history = Rc::clone(&st.history);
    let render = move |sidebar: &Sidebar, kind| {
        let data = if kind == SidebarKind::History {
            SidebarData::History(
                history
                    .deduped_history(SIDEBAR_HISTORY_LIMIT)
                    .unwrap_or_default(),
            )
        } else {
            SidebarData::Bookmarks(history.list_bookmarks().unwrap_or_default())
        };
        sidebar.show(kind, data);
    };
    render(&sidebar, SidebarKind::Bookmarks);
    let weak_win = win.downgrade();
    sidebar.close_btn.connect_clicked(move |_| {
        if let Some(win) = weak_win.upgrade() {
            win.close();
        }
    });
    let weak_sidebar = Rc::downgrade(&sidebar);
    let filter = render.clone();
    sidebar.search_entry.connect_changed(move |_| {
        if let Some(sidebar) = weak_sidebar.upgrade()
            && let Some(kind) = sidebar.active_kind()
        {
            filter(&sidebar, kind);
            if matches!(
                sidebar.selected_entry(),
                Some((_, SidebarEntry::Group { .. }))
            ) {
                sidebar.move_selection(1, false);
            }
        }
    });
    let weak_state = Rc::downgrade(state);
    let weak_sidebar = Rc::downgrade(&sidebar);
    let weak_win = win.downgrade();
    let redraw = render.clone();
    sidebar.list_box.connect_row_activated(move |_, row| {
        let (Some(state), Some(sidebar), Some(win)) = (
            weak_state.upgrade(),
            weak_sidebar.upgrade(),
            weak_win.upgrade(),
        ) else {
            return;
        };
        let idx = row.index() as usize;
        match sidebar.entry_at(idx) {
            Some(SidebarEntry::Group { key }) => {
                sidebar.toggle_group(&key);
                if let Some(kind) = sidebar.active_kind() {
                    redraw(&sidebar, kind);
                }
                sidebar.select_row_at(idx);
            }
            Some(SidebarEntry::OpenUrl(url)) => {
                let url = sanitize_for_runtime(&state.borrow().runtime, &url);
                win.close();
                navigate_active_tab_checked(&state, &url, true);
            }
            _ => {}
        }
    });
    let controller = EventControllerKey::new();
    controller.set_propagation_phase(PropagationPhase::Capture);
    let weak_win = win.downgrade();
    win.present();
    sidebar.list_box.grab_focus();
    controller.connect_key_pressed(move |_, key, _, mods| {
        let Some(win) = weak_win.upgrade() else {
            return Propagation::Proceed;
        };
        let editing = GtkWindowExt::focus(&win)
            .is_some_and(|w| w.is_ancestor(&sidebar.search_entry) || w == sidebar.search_entry);
        use gtk4::gdk::Key as K;
        match key {
            K::Escape if editing => {
                sidebar.search_entry.set_text("");
                sidebar.list_box.grab_focus();
            }
            K::Escape => win.close(),
            K::Down | K::j if !editing || key == K::Down => sidebar.move_selection(1, !editing),
            K::Up | K::k if !editing || key == K::Up => sidebar.move_selection(-1, !editing),
            K::Return | K::o if !editing || key == K::Return => {
                if let Some(row) = sidebar.list_box.selected_row() {
                    row.emit_activate();
                }
            }
            _ if editing || !mods.is_empty() => return Propagation::Proceed,
            K::q => win.close(),
            K::slash => {
                sidebar.search_entry.grab_focus();
            }
            K::b | K::h => {
                sidebar.search_entry.set_text("");
                render(
                    &sidebar,
                    if key == K::b {
                        SidebarKind::Bookmarks
                    } else {
                        SidebarKind::History
                    },
                );
            }
            _ => return Propagation::Proceed,
        }
        Propagation::Stop
    });
    win.add_controller(controller);
}
