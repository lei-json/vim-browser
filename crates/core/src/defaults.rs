use crate::action::{Action, HintMode, SidebarKind};
use crate::key::parse_key_seq;
use crate::keymap::Keymap;
use crate::mode::{Mode, ModeMask};

/// Loads Firefox Linux default bindings into `Normal | Insert` and Vim-style
/// modal bindings into `Normal`.
///
/// Backspace-as-Back is intentionally omitted because modern Firefox disabled
/// it by default. Users who want it can add `b.keymap.set("n", "<BS>", "back")`.
pub fn load_firefox_defaults(keymap: &mut Keymap, quit_shortcut: bool) {
    let both = ModeMask::NORMAL_INSERT;
    let normal = ModeMask::NORMAL;

    let mut bind = |modes: ModeMask, spec: &str, action: Action, desc: &str| {
        let seq = parse_key_seq(spec, " ")
            .unwrap_or_else(|e| panic!("invalid built-in default keybind '{spec}': {e}"));
        keymap.set_default(modes, seq, action, Some(desc.to_string()));
    };

    // Tabs and windows (Normal + Insert)
    bind(both, "<C-t>", Action::NewTab, "New tab");
    bind(both, "<C-w>", Action::CloseTab, "Close tab");
    bind(both, "<C-F4>", Action::CloseTab, "Close tab");
    bind(both, "<C-S-t>", Action::ReopenClosedTab, "Reopen closed tab");
    bind(both, "<C-Tab>", Action::NextTab, "Next tab");
    bind(both, "<C-PageDown>", Action::NextTab, "Next tab");
    bind(both, "<C-S-Tab>", Action::PrevTab, "Previous tab");
    bind(both, "<C-PageUp>", Action::PrevTab, "Previous tab");
    for n in 1..=8u8 {
        let spec = format!("<A-{n}>");
        let desc = format!("Switch to tab {n}");
        bind(both, &spec, Action::GotoTab(n), &desc);
    }
    bind(both, "<A-9>", Action::GotoLastTab, "Switch to last tab");
    bind(both, "<C-n>", Action::NewWindow, "New window");
    bind(both, "<C-S-w>", Action::CloseWindow, "Close window");
    bind(both, "<A-F4>", Action::CloseWindow, "Close window");
    if quit_shortcut {
        bind(both, "<C-q>", Action::Quit, "Quit browser");
    }
    bind(both, "<C-S-p>", Action::NewPrivateWindow, "New private window");

    // Navigation (Normal + Insert)
    bind(both, "<A-Left>", Action::Back, "Back");
    bind(both, "<A-Right>", Action::Forward, "Forward");
    bind(both, "<C-r>", Action::Reload, "Reload");
    bind(both, "<F5>", Action::Reload, "Reload");
    bind(both, "<C-S-r>", Action::HardReload, "Reload bypassing cache");
    bind(both, "<C-F5>", Action::HardReload, "Reload bypassing cache");
    bind(both, "<A-Home>", Action::GoHome, "Go home");
    bind(both, "<F11>", Action::ToggleFullscreen, "Toggle fullscreen");

    // Escape stops loading in Normal and returns to Normal from all other modes.
    bind(normal, "<Esc>", Action::Stop, "Stop loading");
    let non_normal =
        ModeMask::INSERT | ModeMask::COMMAND | ModeMask::FIND | ModeMask::PASSTHROUGH | ModeMask::HINT;
    bind(non_normal, "<Esc>", Action::SetMode(Mode::Normal), "Return to normal mode");

    // Address bar and search (Normal + Insert)
    bind(both, "<C-l>", Action::FocusAddressBar, "Focus address bar");
    bind(both, "<F6>", Action::FocusAddressBar, "Focus address bar");
    bind(both, "<C-k>", Action::FocusSearch, "Focus search");
    bind(both, "<C-e>", Action::FocusSearch, "Focus search");

    // Find (Normal + Insert, plus quick keys in Normal only)
    bind(
        both,
        "<C-f>",
        Action::FindOpen { links_only: false },
        "Find in page",
    );
    bind(both, "<C-g>", Action::FindNext, "Find next");
    bind(both, "<F3>", Action::FindNext, "Find next");
    bind(both, "<C-S-g>", Action::FindPrev, "Find previous");
    bind(both, "<S-F3>", Action::FindPrev, "Find previous");
    bind(
        normal,
        "/",
        Action::FindOpen { links_only: false },
        "Quick find",
    );
    bind(
        normal,
        "'",
        Action::FindOpen { links_only: true },
        "Quick find links",
    );

    // Bookmarks, history, and downloads (Normal + Insert)
    bind(both, "<C-d>", Action::BookmarkPage, "Bookmark page");
    bind(both, "<C-S-d>", Action::BookmarkAllTabs, "Bookmark all tabs");
    for key in ["<C-b>", "<C-S-b>", "<C-S-o>"] {
        bind(
            both,
            key,
            Action::ToggleSidebar(SidebarKind::Bookmarks),
            "Toggle bookmarks sidebar",
        );
    }
    bind(
        both,
        "<C-h>",
        Action::ToggleSidebar(SidebarKind::History),
        "Toggle history sidebar",
    );
    bind(
        both,
        "<C-j>",
        Action::ToggleSidebar(SidebarKind::Downloads),
        "Toggle downloads sidebar",
    );

    // Zoom (Normal + Insert)
    bind(both, "<C-+>", Action::ZoomIn, "Zoom in");
    bind(both, "<C-=>", Action::ZoomIn, "Zoom in");
    bind(both, "<C-->", Action::ZoomOut, "Zoom out");
    bind(both, "<C-0>", Action::ZoomReset, "Reset zoom");

    // Page and developer tools (Normal + Insert)
    bind(both, "<C-p>", Action::PrintPage, "Print page");
    bind(both, "<C-s>", Action::SavePage, "Save page");
    bind(both, "<C-u>", Action::ViewSource, "View page source");
    bind(both, "<C-S-i>", Action::ToggleDevTools, "Toggle developer tools");
    bind(both, "<F12>", Action::ToggleDevTools, "Toggle developer tools");

    // Vim-style modal bindings (Normal only)
    bind(normal, ":", Action::EnterCommand(String::new()), "Command line");
    bind(normal, "o", Action::OpenPrompt(String::new()), "Open URL or search");
    bind(normal, "i", Action::SetMode(Mode::Insert), "Enter insert mode");
    bind(normal, "<Space>", Action::ToggleWhichKey, "Toggle which-key help");

    for name in ('a'..='z').chain('A'..='Z') {
        let (set, jump) = if name.is_ascii_uppercase() {
            ("Set global mark", "Jump to global mark")
        } else {
            ("Set local mark", "Jump to local mark")
        };
        bind(normal, &format!("m{name}"), Action::SetMark(name), set);
        bind(normal, &format!("`{name}"), Action::JumpMark(name), jump);
    }
    bind(normal, "``", Action::JumpMark('`'), "Return to previous position");
    bind(normal, "<C-o>", Action::JumpBack, "Jump backward in jumplist");
    bind(normal, "<C-i>", Action::JumpForward, "Jump forward in jumplist");

    // Scrolling
    bind(normal, "j", Action::ScrollLine(1), "Scroll down");
    bind(normal, "k", Action::ScrollLine(-1), "Scroll up");
    bind(normal, "d", Action::ScrollPage(1), "Scroll page down");
    bind(normal, "u", Action::ScrollPage(-1), "Scroll page up");
    bind(normal, "<S-Space>", Action::ScrollPage(-1), "Scroll page up");
    bind(normal, "gg", Action::ScrollTop, "Scroll to top");
    bind(normal, "G", Action::ScrollBottom, "Scroll to bottom");

    // Search
    bind(normal, "n", Action::FindNext, "Find next");
    bind(normal, "N", Action::FindPrev, "Find previous");

    // Navigation and reload
    bind(normal, "H", Action::Back, "Back");
    bind(normal, "L", Action::Forward, "Forward");
    bind(normal, "r", Action::Reload, "Reload");
    bind(normal, "R", Action::HardReload, "Reload bypassing cache");

    // Tabs
    bind(normal, "gt", Action::NextTab, "Next tab");
    bind(normal, "gT", Action::PrevTab, "Previous tab");
    bind(normal, "g0", Action::GotoTab(1), "First tab");
    bind(normal, "g$", Action::GotoLastTab, "Last tab");
    bind(normal, "t", Action::NewTab, "New tab");
    bind(normal, "x", Action::CloseTab, "Close tab");
    bind(normal, "X", Action::ReopenClosedTab, "Reopen closed tab");

    // Hints, yank, and paste
    bind(
        normal,
        "f",
        Action::StartHints(HintMode::Click),
        "Follow link hint",
    );
    bind(
        normal,
        "F",
        Action::StartHints(HintMode::NewTab),
        "Open link hint in new tab",
    );
    bind(normal, "yy", Action::YankUrl, "Copy current URL");
    bind(
        normal,
        "yf",
        Action::StartHints(HintMode::YankText),
        "Yank text block via hints",
    );
    bind(
        normal,
        "yl",
        Action::StartHints(HintMode::YankLink),
        "Yank link URL via hints",
    );
    bind(
        normal,
        "p",
        Action::PasteOpen { new_tab: false },
        "Open clipboard URL",
    );
    bind(
        normal,
        "P",
        Action::PasteOpen { new_tab: true },
        "Open clipboard URL in new tab",
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::KeyMatch;

    fn resolve(km: &mut Keymap, mode: Mode, spec: &str) -> KeyMatch {
        let seq = parse_key_seq(spec, " ").unwrap();
        let mut last = KeyMatch::Unmatched;
        for chord in seq.0 {
            last = km.resolve(mode, chord);
        }
        last
    }

    #[test]
    fn marks_are_normal_mode_sequences_and_preserve_link_find() {
        let mut km = Keymap::new();
        load_firefox_defaults(&mut km, true);
        for name in ['a', 'z', 'A', 'Z'] {
            assert_eq!(resolve(&mut km, Mode::Normal, &format!("m{name}")), KeyMatch::Matched(Action::SetMark(name)));
            assert_eq!(resolve(&mut km, Mode::Normal, &format!("`{name}")), KeyMatch::Matched(Action::JumpMark(name)));
        }
        assert_eq!(resolve(&mut km, Mode::Normal, "``"), KeyMatch::Matched(Action::JumpMark('`')));
        assert_eq!(resolve(&mut km, Mode::Normal, "m<Esc>"), KeyMatch::Consumed);
        assert_eq!(resolve(&mut km, Mode::Insert, "m"), KeyMatch::Unmatched);
        assert_eq!(resolve(&mut km, Mode::Normal, "'"), KeyMatch::Matched(Action::FindOpen { links_only: true }));
    }

    #[test]
    fn loads_firefox_defaults_and_gates_quit_shortcut() {
        let mut km = Keymap::new();
        load_firefox_defaults(&mut km, true);

        assert_eq!(resolve(&mut km, Mode::Normal, "<C-t>"), KeyMatch::Matched(Action::NewTab));
        assert_eq!(resolve(&mut km, Mode::Insert, "<C-t>"), KeyMatch::Matched(Action::NewTab));
        assert_eq!(resolve(&mut km, Mode::Normal, "<C-q>"), KeyMatch::Matched(Action::Quit));
        assert_eq!(resolve(&mut km, Mode::Normal, "<A-3>"), KeyMatch::Matched(Action::GotoTab(3)));
        assert_eq!(resolve(&mut km, Mode::Normal, "<A-9>"), KeyMatch::Matched(Action::GotoLastTab));
        assert_eq!(resolve(&mut km, Mode::Normal, "<C-+>"), KeyMatch::Matched(Action::ZoomIn));
        assert_eq!(resolve(&mut km, Mode::Normal, "<C-=>"), KeyMatch::Matched(Action::ZoomIn));
        assert_eq!(resolve(&mut km, Mode::Normal, "<Esc>"), KeyMatch::Matched(Action::Stop));
        assert_eq!(
            resolve(&mut km, Mode::Insert, "<Esc>"),
            KeyMatch::Matched(Action::SetMode(Mode::Normal))
        );
        assert_eq!(
            resolve(&mut km, Mode::Normal, "/"),
            KeyMatch::Matched(Action::FindOpen { links_only: false })
        );
        assert_eq!(resolve(&mut km, Mode::Insert, "/"), KeyMatch::Unmatched);
        assert_eq!(resolve(&mut km, Mode::Normal, "<BS>"), KeyMatch::Unmatched);
        assert_eq!(
            resolve(&mut km, Mode::Normal, "<Space>"),
            KeyMatch::Matched(Action::ToggleWhichKey)
        );
        assert_eq!(resolve(&mut km, Mode::Normal, "gg"), KeyMatch::Matched(Action::ScrollTop));
        assert_eq!(resolve(&mut km, Mode::Normal, "G"), KeyMatch::Matched(Action::ScrollBottom));
        assert_eq!(
            resolve(&mut km, Mode::Hint, "<Esc>"),
            KeyMatch::Matched(Action::SetMode(Mode::Normal))
        );
        assert_eq!(
            resolve(&mut km, Mode::Normal, "f"),
            KeyMatch::Matched(Action::StartHints(HintMode::Click))
        );
        assert_eq!(
            resolve(&mut km, Mode::Normal, "F"),
            KeyMatch::Matched(Action::StartHints(HintMode::NewTab))
        );
        assert_eq!(resolve(&mut km, Mode::Insert, "f"), KeyMatch::Unmatched);
        assert_eq!(resolve(&mut km, Mode::Insert, "F"), KeyMatch::Unmatched);
        assert_eq!(resolve(&mut km, Mode::Normal, "d"), KeyMatch::Matched(Action::ScrollPage(1)));
        assert_eq!(resolve(&mut km, Mode::Normal, "u"), KeyMatch::Matched(Action::ScrollPage(-1)));
        assert_eq!(resolve(&mut km, Mode::Normal, "n"), KeyMatch::Matched(Action::FindNext));
        assert_eq!(resolve(&mut km, Mode::Normal, "N"), KeyMatch::Matched(Action::FindPrev));
        assert_eq!(resolve(&mut km, Mode::Normal, "H"), KeyMatch::Matched(Action::Back));
        assert_eq!(resolve(&mut km, Mode::Normal, "L"), KeyMatch::Matched(Action::Forward));
        assert_eq!(resolve(&mut km, Mode::Normal, "r"), KeyMatch::Matched(Action::Reload));
        assert_eq!(resolve(&mut km, Mode::Normal, "R"), KeyMatch::Matched(Action::HardReload));
        assert_eq!(resolve(&mut km, Mode::Normal, "gt"), KeyMatch::Matched(Action::NextTab));
        assert_eq!(resolve(&mut km, Mode::Normal, "gT"), KeyMatch::Matched(Action::PrevTab));
        assert_eq!(resolve(&mut km, Mode::Normal, "g0"), KeyMatch::Matched(Action::GotoTab(1)));
        assert_eq!(resolve(&mut km, Mode::Normal, "g$"), KeyMatch::Matched(Action::GotoLastTab));
        assert_eq!(resolve(&mut km, Mode::Normal, "t"), KeyMatch::Matched(Action::NewTab));
        assert_eq!(resolve(&mut km, Mode::Normal, "x"), KeyMatch::Matched(Action::CloseTab));
        assert_eq!(resolve(&mut km, Mode::Normal, "X"), KeyMatch::Matched(Action::ReopenClosedTab));
        assert_eq!(resolve(&mut km, Mode::Normal, "yy"), KeyMatch::Matched(Action::YankUrl));
        assert_eq!(
            resolve(&mut km, Mode::Normal, "yf"),
            KeyMatch::Matched(Action::StartHints(HintMode::YankText))
        );
        assert_eq!(
            resolve(&mut km, Mode::Normal, "yl"),
            KeyMatch::Matched(Action::StartHints(HintMode::YankLink))
        );
        assert_eq!(
            resolve(&mut km, Mode::Normal, "p"),
            KeyMatch::Matched(Action::PasteOpen { new_tab: false })
        );
        assert_eq!(
            resolve(&mut km, Mode::Normal, "P"),
            KeyMatch::Matched(Action::PasteOpen { new_tab: true })
        );
        assert_eq!(resolve(&mut km, Mode::Insert, "yy"), KeyMatch::Unmatched);
        assert_eq!(resolve(&mut km, Mode::Insert, "p"), KeyMatch::Unmatched);
        assert_eq!(resolve(&mut km, Mode::Insert, "P"), KeyMatch::Unmatched);
        assert_eq!(
            resolve(&mut km, Mode::Normal, "<C-S-b>"),
            KeyMatch::Matched(Action::ToggleSidebar(SidebarKind::Bookmarks))
        );
        assert_eq!(
            resolve(&mut km, Mode::Normal, "<C-h>"),
            KeyMatch::Matched(Action::ToggleSidebar(SidebarKind::History))
        );
        assert_eq!(
            resolve(&mut km, Mode::Normal, "<C-b>"),
            KeyMatch::Matched(Action::ToggleSidebar(SidebarKind::Bookmarks))
        );
        assert_eq!(
            resolve(&mut km, Mode::Normal, "<C-S-o>"),
            KeyMatch::Matched(Action::ToggleSidebar(SidebarKind::Bookmarks))
        );
        assert_eq!(
            resolve(&mut km, Mode::Normal, "<C-j>"),
            KeyMatch::Matched(Action::ToggleSidebar(SidebarKind::Downloads))
        );

        let mut no_quit = Keymap::new();
        load_firefox_defaults(&mut no_quit, false);
        assert_eq!(resolve(&mut no_quit, Mode::Normal, "<C-q>"), KeyMatch::Unmatched);
        assert_eq!(resolve(&mut no_quit, Mode::Insert, "<C-q>"), KeyMatch::Unmatched);
    }
}
