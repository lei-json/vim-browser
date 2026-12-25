use super::*;
use webkit6::MediaCaptureState;

const CHECK_PAGE: &str = r#"(() => {
    if (window.__vimBrowserEdited !== false || document.readyState !== 'complete' || window.frames.length || document.designMode === 'on'
        || document.querySelector('[contenteditable]:not([contenteditable="false"]), object, embed, #__browser_reader_overlay')
        || document.pictureInPictureElement || document.fullscreenElement) return -1;
    for (const media of document.querySelectorAll('audio,video')) {
        if (!media.paused && !media.ended) return -1;
    }
    for (const field of document.querySelectorAll('input,textarea,option')) {
        if (field instanceof HTMLOptionElement) {
            if (field.selected !== field.defaultSelected) return -1;
        } else if (field.type === 'checkbox' || field.type === 'radio') {
            if (field.checked !== field.defaultChecked) return -1;
        } else if (field.value !== field.defaultValue || (field.type === 'password' && field.value)) {
            return -1;
        }
    }
    return Math.max(0, Math.round(window.scrollY));
})()"#;

impl SessionCoordinator {
    pub fn schedule_hibernation(self: &Rc<Self>, seconds: u32) {
        if let Some(timer) = self.hibernate_timer.take() {
            timer.remove();
        }
        if seconds == 0 {
            return;
        }
        let weak = Rc::downgrade(self);
        let age = Duration::from_secs(seconds.into());
        let timer = glib::timeout_add_seconds_local(seconds.min(30), move || {
            let Some(coord) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            for (_, weak) in coord.windows.borrow().iter() {
                if let Some(state) = weak.upgrade() {
                    run(&state, age);
                }
            }
            glib::ControlFlow::Continue
        });
        self.hibernate_timer.set(Some(timer));
    }
}

fn eligible(st: &BrowserState, tab: &Tab, age: Duration) -> bool {
    let Some(page) = &tab.page else {
        return false;
    };
    let view = &page.view;
    tab.background_since
        .is_some_and(|since| since.elapsed() >= age)
        && !is_active_tab(st, tab.id)
        && !tab.pinned
        && !tab.private
        && !page.non_get
        && !page.waking
        && !st.inspector_open.contains_key(&tab.id)
        && !st.popup_tabs.contains(&tab.id)
        && !st.popup_counts.contains_key(&tab.id)
        && tab.navigation.current == tab.url
        && session_url(&tab.url)
        && view.uri().as_deref() == Some(tab.url.as_str())
        && WebViewExt::settings(view).is_some_and(|settings| settings.enables_javascript())
        && !view.is_loading()
        && !view.is_playing_audio()
        && view.is_web_process_responsive()
        && view.camera_capture_state() == MediaCaptureState::None
        && view.microphone_capture_state() == MediaCaptureState::None
        && view.display_capture_state() == MediaCaptureState::None
        && !st.downloads.has_active_download(view)
}

struct Check {
    id: u64,
    since: Instant,
    view: glib::WeakRef<WebView>,
    age: Duration,
}

impl Check {
    fn finish(self, st: &mut BrowserState, scroll: Option<i32>) -> bool {
        let Some(idx) = st.tabs.iter().position(|tab| tab.id == self.id) else {
            return false;
        };
        let tab = &st.tabs[idx];
        let Some(page) = &tab.page else {
            return false;
        };
        if self.view.upgrade().as_ref() != Some(&page.view) {
            return false;
        }
        page.checking.set(false);
        let Some(y) = scroll else {
            return false;
        };
        if tab.background_since != Some(self.since) || !eligible(st, tab, self.age) {
            return false;
        }
        if !self.age.is_zero()
            && u64::from(st.runtime.options().hibernate_after_secs) != self.age.as_secs()
        {
            return false;
        }
        st.stack.remove(&page.view);
        st.tabs[idx].navigation.scroll_y = y;
        st.tabs[idx].page = None;
        true
    }
}

pub(super) fn run(state: &Rc<RefCell<BrowserState>>, age: Duration) {
    let st = state.borrow();
    let progress = Rc::new(Cell::new((0usize, 0usize)));
    for tab in &st.tabs {
        let Some(since) = tab.background_since else {
            continue;
        };
        let Some(page) = &tab.page else {
            continue;
        };
        if page.checking.get() || !eligible(&st, tab, age) {
            continue;
        }
        page.checking.set(true);
        let check = Check {
            id: tab.id,
            since,
            view: page.view.downgrade(),
            age,
        };
        let weak = Rc::downgrade(state);
        let progress = Rc::clone(&progress);
        progress.set((progress.get().0 + 1, 0));
        eval_isolated_js(&page.view, CHECK_PAGE, move |result| {
            let Some(state) = weak.upgrade() else {
                return;
            };
            let scroll = result
                .ok()
                .filter(|v| v.is_number())
                .map(|v| v.to_int32())
                .filter(|&y| y >= 0);
            let mut st = state.borrow_mut();
            if !st.window.is_visible() {
                return;
            }
            let slept = check.finish(&mut st, scroll);
            let (left, count) = progress.get();
            let count = count + usize::from(slept);
            progress.set((left - 1, count));
            if left > 1 {
                return;
            }
            if count > 0 {
                rebuild_tab_strip(&state, &st);
            }
            if age.is_zero() && st.mode == Mode::Normal {
                let message = match count {
                    0 => "No eligible background tabs".to_owned(),
                    1 => "Hibernated 1 background tab".to_owned(),
                    n => format!("Hibernated {n} background tabs"),
                };
                set_status(&st, &message);
            }
            drop(st);
            if count > 0 {
                persist_session(&state);
            }
        });
    }
    if progress.get().0 == 0 && age.is_zero() {
        set_status(&st, "No eligible background tabs");
    }
}

pub(super) fn wake_selected(st: &mut BrowserState) -> Option<(u64, WebView, String)> {
    let idx = st.active_index;
    let tab = st.tabs.get(idx)?;
    if tab.page.is_some() {
        return None;
    }
    let id = tab.id;
    let url = sanitize_for_runtime(&st.runtime, &tab.url);
    let mut page = create_page(st, id, &tab.container.clone(), tab.private, &url);
    let tab = &mut st.tabs[idx];
    page.view.set_is_muted(tab.muted);
    page.waking = true;
    let view = page.view.clone();
    tab.page = Some(page);
    tab.navigation.restored = true;
    tab.navigation.restore_y = Some(tab.navigation.scroll_y);
    Some((id, view, url))
}
