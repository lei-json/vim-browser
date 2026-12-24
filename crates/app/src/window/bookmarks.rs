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
