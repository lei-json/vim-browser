use std::fmt;

use crate::config::ContainerId;
use crate::fuzzy::PickerSource;
use crate::keymap::CallbackId;
use crate::mode::Mode;
use crate::passwords::PasswordMode;
use crate::permissions::PermissionKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermAction {
    Allow(Option<PermissionKind>),
    Deny(Option<PermissionKind>),
    List,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShieldArg {
    On,
    Off,
    Toggle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SidebarKind {
    Bookmarks,
    History,
    Passwords,
    Downloads,
    Marks,
}

impl fmt::Display for SidebarKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SidebarKind::Bookmarks => f.write_str("bookmarks"),
            SidebarKind::History => f.write_str("history"),
            SidebarKind::Passwords => f.write_str("passwords"),
            SidebarKind::Downloads => f.write_str("downloads"),
            SidebarKind::Marks => f.write_str("marks"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClearTarget {
    History,
    Cookies,
    Cache,
    Session,
    All,
}

impl ClearTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            ClearTarget::History => "history",
            ClearTarget::Cookies => "cookies",
            ClearTarget::Cache => "cache",
            ClearTarget::Session => "session",
            ClearTarget::All => "all",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "history" => Some(ClearTarget::History),
            "cookies" => Some(ClearTarget::Cookies),
            "cache" => Some(ClearTarget::Cache),
            "session" => Some(ClearTarget::Session),
            "all" => Some(ClearTarget::All),
            _ => None,
        }
    }
}

impl fmt::Display for ClearTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HintMode {
    Click,
    NewTab,
    YankText,
    YankLink,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    // Tabs and windows
    NewTab,
    CloseTab,
    ReopenClosedTab,
    NextTab,
    PrevTab,
    GotoTab(u8),
    GotoLastTab,
    MoveTabLeft,
    MoveTabRight,
    NewWindow,
    CloseWindow,
    NewPrivateWindow,
    Quit,

    // Navigation
    Back,
    Forward,
    Reload,
    HardReload,
    Stop,
    GoHome,
    OpenPrompt(String),
    YankUrl,
    PasteOpen { new_tab: bool },

    // UI
    FocusAddressBar,
    FocusSearch,
    ToggleFullscreen,
    ToggleSpellcheck,
    ToggleMute,
    TogglePlayback,
    SetMark(char),
    JumpMark(char),
    JumpBack,
    JumpForward,
    Hibernate,
    TogglePin,
    ToggleDevTools,
    ViewSource,
    ToggleReader,
    ToggleSidebar(SidebarKind),
    ToggleWhichKey,
    BookmarkPage,
    BookmarkAllTabs,
    OpenPicker(PickerSource),
    ToggleShield(ShieldArg),
    UpdateFilters,
    StartHints(HintMode),
    ClearData(ClearTarget),
    SavePage,
    PrintPage,
    Password(PasswordMode),

    // Find
    FindOpen { links_only: bool },
    FindNext,
    FindPrev,
    FindClose,

    // Zoom and scroll
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ScrollLine(i32),
    ScrollPage(i32),
    ScrollTop,
    ScrollBottom,

    // Mode and config
    SetMode(Mode),
    EnterCommand(String),
    ReloadConfig,
    CommandString(String),
    LuaCallback(CallbackId),
}

impl Action {
    pub fn label(&self) -> String {
        match self {
            Action::NewTab => "new_tab".to_string(),
            Action::CloseTab => "close_tab".to_string(),
            Action::ReopenClosedTab => "reopen_closed_tab".to_string(),
            Action::NextTab => "next_tab".to_string(),
            Action::PrevTab => "prev_tab".to_string(),
            Action::GotoTab(n) => format!("goto_tab({n})"),
            Action::GotoLastTab => "goto_last_tab".to_string(),
            Action::MoveTabLeft => "move_tab_left".to_string(),
            Action::MoveTabRight => "move_tab_right".to_string(),
            Action::NewWindow => "new_window".to_string(),
            Action::CloseWindow => "close_window".to_string(),
            Action::NewPrivateWindow => "new_private_window".to_string(),
            Action::Quit => "quit".to_string(),
            Action::Back => "back".to_string(),
            Action::Forward => "forward".to_string(),
            Action::Reload => "reload".to_string(),
            Action::HardReload => "hard_reload".to_string(),
            Action::Stop => "stop".to_string(),
            Action::GoHome => "go_home".to_string(),
            Action::OpenPrompt(prefill) => {
                if prefill.is_empty() {
                    "open_prompt".to_string()
                } else {
                    format!("open_prompt({prefill})")
                }
            }
            Action::YankUrl => "yank_url".to_string(),
            Action::PasteOpen { new_tab: false } => "paste_open".to_string(),
            Action::PasteOpen { new_tab: true } => "paste_open_new_tab".to_string(),
            Action::FocusAddressBar => "focus_address_bar".to_string(),
            Action::FocusSearch => "focus_search".to_string(),
            Action::ToggleFullscreen => "toggle_fullscreen".to_string(),
            Action::ToggleSpellcheck => "toggle_spellcheck".into(),
            Action::ToggleMute => "toggle_mute".into(),
            Action::TogglePlayback => "toggle_playback".into(),
            Action::SetMark(name) => format!("set_mark({name})"),
            Action::JumpMark(name) => format!("jump_mark({name})"),
            Action::JumpBack => "jump_back".into(),
            Action::JumpForward => "jump_forward".into(),
            Action::Hibernate => "hibernate".into(),
            Action::TogglePin => "toggle_pin".into(),
            Action::ToggleDevTools => "toggle_devtools".to_string(),
            Action::ViewSource => "view_source".to_string(),
            Action::ToggleReader => "toggle_reader".to_string(),
            Action::ToggleSidebar(kind) => format!("toggle_sidebar({kind})"),
            Action::ToggleWhichKey => "toggle_which_key".to_string(),
            Action::BookmarkPage => "bookmark_page".to_string(),
            Action::BookmarkAllTabs => "bookmark_all_tabs".to_string(),
            Action::OpenPicker(PickerSource::All) => "open_picker".to_string(),
            Action::OpenPicker(PickerSource::Bookmarks) => "open_picker(bookmarks)".to_string(),
            Action::OpenPicker(PickerSource::History) => "open_picker(history)".to_string(),
            Action::ToggleShield(ShieldArg::On) => "shield_on".to_string(),
            Action::ToggleShield(ShieldArg::Off) => "shield_off".to_string(),
            Action::ToggleShield(ShieldArg::Toggle) => "toggle_shield".to_string(),
            Action::UpdateFilters => "update_filters".to_string(),
            Action::StartHints(HintMode::Click) => "start_hints".to_string(),
            Action::StartHints(HintMode::NewTab) => "hints_new_tab".to_string(),
            Action::StartHints(HintMode::YankText) => "yank_hint".to_string(),
            Action::StartHints(HintMode::YankLink) => "yank_link_hint".to_string(),
            Action::ClearData(target) => format!("clear_{}", target.as_str()),
            Action::SavePage => "save_page".to_string(),
            Action::PrintPage => "print_page".to_string(),
            Action::Password(PasswordMode::Fill) => "pw_fill".to_string(),
            Action::Password(PasswordMode::User) => "pw_user".to_string(),
            Action::Password(PasswordMode::Save) => "pw_save".into(),
            Action::Password(PasswordMode::Update) => "pw_update".into(),
            Action::Password(PasswordMode::Otp) => "pw_otp".into(),
            Action::Password(PasswordMode::OtpCopy) => "pw_otp_copy".into(),
            Action::Password(PasswordMode::Copy) => "pw_copy".to_string(),
            Action::Password(PasswordMode::Generate(None)) => "pw_generate".to_string(),
            Action::Password(PasswordMode::Generate(Some(len))) => format!("pw_generate({len})"),
            Action::Password(PasswordMode::List) => "pw_list".to_string(),
            Action::FindOpen { links_only: false } => "find_open".to_string(),
            Action::FindOpen { links_only: true } => "find_links".to_string(),
            Action::FindNext => "find_next".to_string(),
            Action::FindPrev => "find_prev".to_string(),
            Action::FindClose => "find_close".to_string(),
            Action::ZoomIn => "zoom_in".to_string(),
            Action::ZoomOut => "zoom_out".to_string(),
            Action::ZoomReset => "zoom_reset".to_string(),
            Action::ScrollLine(n) => format!("scroll_line({n})"),
            Action::ScrollPage(n) => format!("scroll_page({n})"),
            Action::ScrollTop => "scroll_top".to_string(),
            Action::ScrollBottom => "scroll_bottom".to_string(),
            Action::SetMode(mode) => format!("mode({})", mode.name()),
            Action::EnterCommand(prefill) => {
                if prefill.is_empty() {
                    "enter_command".to_string()
                } else {
                    format!("enter_command({prefill})")
                }
            }
            Action::ReloadConfig => "reload_config".to_string(),
            Action::CommandString(cmd) => cmd.clone(),
            Action::LuaCallback(id) => format!("lua_fn({})", id.0),
        }
    }

    pub fn to_host_effect(&self) -> Option<HostEffect> {
        Some(match self {
            Action::NewTab => HostEffect::NewTab {
                url: None,
                container: None,
                private: false,
            },
            Action::CloseTab => HostEffect::CloseTab,
            Action::ReopenClosedTab => HostEffect::ReopenClosedTab,
            Action::NextTab => HostEffect::NextTab,
            Action::PrevTab => HostEffect::PrevTab,
            Action::GotoTab(n) => HostEffect::GotoTab(*n),
            Action::GotoLastTab => HostEffect::GotoLastTab,
            Action::MoveTabLeft => HostEffect::MoveTabLeft,
            Action::MoveTabRight => HostEffect::MoveTabRight,
            Action::NewWindow => HostEffect::NewWindow,
            Action::CloseWindow => HostEffect::CloseWindow,
            Action::NewPrivateWindow => HostEffect::NewPrivateWindow,
            Action::Quit => HostEffect::Quit,
            Action::Back => HostEffect::Back,
            Action::Forward => HostEffect::Forward,
            Action::Reload => HostEffect::Reload,
            Action::HardReload => HostEffect::HardReload,
            Action::Stop => HostEffect::Stop,
            Action::GoHome => HostEffect::GoHome,
            Action::OpenPrompt(prefill) => HostEffect::OpenPrompt(prefill.clone()),
            Action::YankUrl => HostEffect::YankUrl,
            Action::PasteOpen { new_tab } => HostEffect::PasteOpen { new_tab: *new_tab },
            Action::FocusAddressBar => HostEffect::FocusAddressBar,
            Action::FocusSearch => HostEffect::FocusSearch,
            Action::ToggleFullscreen => HostEffect::ToggleFullscreen,
            Action::ToggleSpellcheck => HostEffect::ToggleSpellcheck,
            Action::ToggleMute => HostEffect::ToggleMute,
            Action::TogglePlayback => HostEffect::TogglePlayback,
            Action::SetMark(name) => HostEffect::SetMark(*name),
            Action::JumpMark(name) => HostEffect::JumpMark(*name),
            Action::JumpBack => HostEffect::JumpBack,
            Action::JumpForward => HostEffect::JumpForward,
            Action::Hibernate => HostEffect::Hibernate,
            Action::TogglePin => HostEffect::TogglePin,
            Action::ToggleDevTools => HostEffect::ToggleDevTools,
            Action::ViewSource => HostEffect::ViewSource,
            Action::ToggleReader => HostEffect::ToggleReader,
            Action::ToggleSidebar(kind) => HostEffect::ToggleSidebar(*kind),
            Action::ToggleWhichKey => HostEffect::ToggleWhichKey,
            Action::BookmarkPage => HostEffect::BookmarkPage,
            Action::BookmarkAllTabs => HostEffect::BookmarkAllTabs,
            Action::OpenPicker(source) => HostEffect::OpenPicker(*source),
            Action::ToggleShield(arg) => HostEffect::ToggleShield(*arg),
            Action::UpdateFilters => HostEffect::UpdateFilters,
            Action::StartHints(mode) => HostEffect::StartHints(*mode),
            Action::ClearData(target) => HostEffect::ClearData(*target),
            Action::SavePage => HostEffect::SavePage,
            Action::PrintPage => HostEffect::PrintPage,
            Action::Password(mode) => HostEffect::Password(*mode),
            Action::FindOpen { links_only } => HostEffect::FindOpen {
                links_only: *links_only,
            },
            Action::FindNext => HostEffect::FindNext,
            Action::FindPrev => HostEffect::FindPrev,
            Action::FindClose => HostEffect::FindClose,
            Action::ZoomIn => HostEffect::ZoomIn,
            Action::ZoomOut => HostEffect::ZoomOut,
            Action::ZoomReset => HostEffect::ZoomReset,
            Action::ScrollLine(n) => HostEffect::ScrollLine(*n),
            Action::ScrollPage(n) => HostEffect::ScrollPage(*n),
            Action::ScrollTop => HostEffect::ScrollTop,
            Action::ScrollBottom => HostEffect::ScrollBottom,
            Action::SetMode(mode) => HostEffect::SetMode(*mode),
            Action::EnterCommand(prefill) => HostEffect::EnterCommand(prefill.clone()),
            Action::ReloadConfig => HostEffect::ReloadConfig,
            Action::CommandString(_) | Action::LuaCallback(_) => return None,
        })
    }
}

pub fn parse_action_name(raw: &str) -> Option<Action> {
    let trimmed = raw.trim();
    if let Some((prefix, rest)) = trimmed.split_once('(')
        && let Some(arg) = rest.strip_suffix(')')
        && arg.len() == 1
        && let Some(ch) = arg.chars().next()
    {
        let p = prefix.to_ascii_lowercase().replace('-', "_");
        if p == "set_mark" && ch.is_ascii_alphabetic() {
            return Some(Action::SetMark(ch));
        }
        if p == "jump_mark" && (ch.is_ascii_alphabetic() || ch == '`') {
            return Some(Action::JumpMark(ch));
        }
    }
    let normalized = trimmed.to_ascii_lowercase().replace('-', "_");
    match normalized.as_str() {
        "new_tab" => Some(Action::NewTab),
        "close_tab" => Some(Action::CloseTab),
        "reopen_closed_tab" => Some(Action::ReopenClosedTab),
        "next_tab" => Some(Action::NextTab),
        "prev_tab" | "previous_tab" => Some(Action::PrevTab),
        "goto_last_tab" | "last_tab" => Some(Action::GotoLastTab),
        "move_tab_left" => Some(Action::MoveTabLeft),
        "move_tab_right" => Some(Action::MoveTabRight),
        "new_window" => Some(Action::NewWindow),
        "close_window" => Some(Action::CloseWindow),
        "new_private_window" => Some(Action::NewPrivateWindow),
        "quit" => Some(Action::Quit),
        "back" => Some(Action::Back),
        "forward" => Some(Action::Forward),
        "reload" => Some(Action::Reload),
        "hard_reload" => Some(Action::HardReload),
        "stop" => Some(Action::Stop),
        "go_home" | "home" => Some(Action::GoHome),
        "open_prompt" => Some(Action::OpenPrompt(String::new())),
        "yank_url" | "yy" => Some(Action::YankUrl),
        "paste_open" => Some(Action::PasteOpen { new_tab: false }),
        "paste_open_new_tab" => Some(Action::PasteOpen { new_tab: true }),
        "focus_address_bar" | "address_bar" => Some(Action::FocusAddressBar),
        "focus_search" | "search" => Some(Action::FocusSearch),
        "toggle_fullscreen" | "fullscreen" => Some(Action::ToggleFullscreen),
        "toggle_spellcheck" => Some(Action::ToggleSpellcheck),
        "toggle_mute" => Some(Action::ToggleMute),
        "toggle_playback" => Some(Action::TogglePlayback),
        "hibernate" => Some(Action::Hibernate),
        "jump_back" => Some(Action::JumpBack),
        "jump_forward" => Some(Action::JumpForward),
        "toggle_pin" => Some(Action::TogglePin),
        "toggle_devtools" | "devtools" => Some(Action::ToggleDevTools),
        "view_source" => Some(Action::ViewSource),
        "reader" | "toggle_reader" => Some(Action::ToggleReader),
        "toggle_bookmarks_sidebar" => Some(Action::ToggleSidebar(SidebarKind::Bookmarks)),
        "toggle_history_sidebar" => Some(Action::ToggleSidebar(SidebarKind::History)),
        "toggle_passwords_sidebar" => Some(Action::ToggleSidebar(SidebarKind::Passwords)),
        "toggle_downloads_sidebar" | "open_downloads" | "downloads" => {
            Some(Action::ToggleSidebar(SidebarKind::Downloads))
        }
        "toggle_marks_sidebar" | "open_marks" => Some(Action::ToggleSidebar(SidebarKind::Marks)),
        "which_key" | "toggle_which_key" | "whichkey" | "keymaps" => Some(Action::ToggleWhichKey),
        "bookmark_page" | "bookmark" => Some(Action::BookmarkPage),
        "bookmark_all_tabs" => Some(Action::BookmarkAllTabs),
        "open_bookmarks" => Some(Action::ToggleSidebar(SidebarKind::Bookmarks)),
        "open_history" => Some(Action::ToggleSidebar(SidebarKind::History)),
        "open_picker" | "picker" => Some(Action::OpenPicker(PickerSource::All)),
        "toggle_shield" | "shield" => Some(Action::ToggleShield(ShieldArg::Toggle)),
        "update_filters" | "shield_update" => Some(Action::UpdateFilters),
        "hints" | "start_hints" => Some(Action::StartHints(HintMode::Click)),
        "hints_new_tab" => Some(Action::StartHints(HintMode::NewTab)),
        "yank_hint" | "yank_text_hint" | "hints_yank" => {
            Some(Action::StartHints(HintMode::YankText))
        }
        "yank_link_hint" | "hints_yank_link" => Some(Action::StartHints(HintMode::YankLink)),
        "clear_history" => Some(Action::ClearData(ClearTarget::History)),
        "clear_cookies" => Some(Action::ClearData(ClearTarget::Cookies)),
        "clear_cache" => Some(Action::ClearData(ClearTarget::Cache)),
        "clear_session" => Some(Action::ClearData(ClearTarget::Session)),
        "clear_all" => Some(Action::ClearData(ClearTarget::All)),
        "save_page" => Some(Action::SavePage),
        "print_page" | "print" => Some(Action::PrintPage),
        "pw_fill" => Some(Action::Password(PasswordMode::Fill)),
        "pw_user" => Some(Action::Password(PasswordMode::User)),
        "pw_save" => Some(Action::Password(PasswordMode::Save)),
        "pw_update" => Some(Action::Password(PasswordMode::Update)),
        "pw_otp" => Some(Action::Password(PasswordMode::Otp)),
        "pw_otp_copy" => Some(Action::Password(PasswordMode::OtpCopy)),
        "pw_copy" => Some(Action::Password(PasswordMode::Copy)),
        "pw_generate" | "pw_gen" => Some(Action::Password(PasswordMode::Generate(None))),
        "pw_list" | "pw_status" => Some(Action::Password(PasswordMode::List)),
        "find_open" | "find" => Some(Action::FindOpen { links_only: false }),
        "find_links" => Some(Action::FindOpen { links_only: true }),
        "find_next" => Some(Action::FindNext),
        "find_prev" | "find_previous" => Some(Action::FindPrev),
        "find_close" => Some(Action::FindClose),
        "zoom_in" => Some(Action::ZoomIn),
        "zoom_out" => Some(Action::ZoomOut),
        "zoom_reset" => Some(Action::ZoomReset),
        "scroll_line_down" | "scroll_down" => Some(Action::ScrollLine(1)),
        "scroll_line_up" | "scroll_up" => Some(Action::ScrollLine(-1)),
        "scroll_page_down" => Some(Action::ScrollPage(1)),
        "scroll_page_up" => Some(Action::ScrollPage(-1)),
        "scroll_top" => Some(Action::ScrollTop),
        "scroll_bottom" => Some(Action::ScrollBottom),
        "mode_normal" => Some(Action::SetMode(Mode::Normal)),
        "mode_insert" => Some(Action::SetMode(Mode::Insert)),
        "mode_command" => Some(Action::SetMode(Mode::Command)),
        "mode_find" => Some(Action::SetMode(Mode::Find)),
        "mode_passthrough" => Some(Action::SetMode(Mode::Passthrough)),
        "mode_hint" => Some(Action::SetMode(Mode::Hint)),
        "enter_command" => Some(Action::EnterCommand(String::new())),
        "reload_config" => Some(Action::ReloadConfig),
        other => {
            if let Some(rest) = other
                .strip_prefix("goto_tab_")
                .or_else(|| other.strip_prefix("tab_"))
                && let Ok(n) = rest.parse::<u8>()
            {
                if (1..=8).contains(&n) {
                    return Some(Action::GotoTab(n));
                }
                if n == 9 {
                    return Some(Action::GotoLastTab);
                }
            }
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionAction {
    Save(String),
    Load(String),
    List,
    Delete(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum HostEffect {
    DeleteMarks(String),
    ListJumps,
    ImportFirefox(Option<String>),
    Session(SessionAction),
    NewTab {
        url: Option<String>,
        container: Option<ContainerId>,
        private: bool,
    },
    CloseTab,
    ReopenClosedTab,
    NextTab,
    PrevTab,
    GotoTab(u8),
    GotoLastTab,
    MoveTabLeft,
    MoveTabRight,
    NewWindow,
    CloseWindow,
    NewPrivateWindow,
    Quit,
    Back,
    Forward,
    Reload,
    HardReload,
    Stop,
    GoHome,
    OpenUrl(String),
    OpenPrompt(String),
    YankUrl,
    PasteOpen {
        new_tab: bool,
    },
    FocusAddressBar,
    FocusSearch,
    ToggleFullscreen,
    ToggleSpellcheck,
    ToggleMute,
    TogglePlayback,
    SetMark(char),
    JumpMark(char),
    JumpBack,
    JumpForward,
    Hibernate,
    TogglePin,
    ToggleDevTools,
    ViewSource,
    ToggleReader,
    ToggleSidebar(SidebarKind),
    ToggleWhichKey,
    BookmarkPage,
    BookmarkAllTabs,
    OpenPicker(PickerSource),
    ToggleShield(ShieldArg),
    UpdateFilters,
    StartHints(HintMode),
    ClearData(ClearTarget),
    SavePage,
    PrintPage,
    Password(PasswordMode),
    FindOpen {
        links_only: bool,
    },
    FindQuery(String),
    FindNext,
    FindPrev,
    FindClose,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ZoomSet(f64),
    ScrollLine(i32),
    ScrollPage(i32),
    ScrollTop,
    ScrollBottom,
    SetMode(Mode),
    EnterCommand(String),
    ReloadConfig,
    Notify(String),
    ClipboardSet(String),
    SwitchContainer(ContainerId),
    SetTabJs {
        tab_id: Option<u64>,
        enabled: bool,
    },
    PermissionCommand(PermAction),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_snake_and_kebab_action_names() {
        assert_eq!(parse_action_name("new_tab"), Some(Action::NewTab));
        assert_eq!(parse_action_name("hard-reload"), Some(Action::HardReload));
        assert_eq!(parse_action_name("focus_search"), Some(Action::FocusSearch));
        assert_eq!(parse_action_name("goto_tab_3"), Some(Action::GotoTab(3)));
        assert_eq!(parse_action_name("tab_9"), Some(Action::GotoLastTab));
        assert_eq!(
            parse_action_name("toggle_shield"),
            Some(Action::ToggleShield(ShieldArg::Toggle))
        );
        assert_eq!(
            parse_action_name("shield"),
            Some(Action::ToggleShield(ShieldArg::Toggle))
        );
        assert_eq!(
            parse_action_name("shield_update"),
            Some(Action::UpdateFilters)
        );
        assert_eq!(
            Action::UpdateFilters.to_host_effect(),
            Some(HostEffect::UpdateFilters)
        );
        assert_eq!(
            parse_action_name("open_picker"),
            Some(Action::OpenPicker(PickerSource::All))
        );
        assert_eq!(
            parse_action_name("open_history"),
            Some(Action::ToggleSidebar(SidebarKind::History))
        );
        assert_eq!(
            parse_action_name("open_bookmarks"),
            Some(Action::ToggleSidebar(SidebarKind::Bookmarks))
        );
        assert_eq!(
            parse_action_name("which_key"),
            Some(Action::ToggleWhichKey)
        );
        assert_eq!(
            parse_action_name("toggle_which_key"),
            Some(Action::ToggleWhichKey)
        );
        assert_eq!(
            Action::ToggleWhichKey.to_host_effect(),
            Some(HostEffect::ToggleWhichKey)
        );
        assert_eq!(
            parse_action_name("hints"),
            Some(Action::StartHints(HintMode::Click))
        );
        assert_eq!(
            parse_action_name("hints_new_tab"),
            Some(Action::StartHints(HintMode::NewTab))
        );
        assert_eq!(
            parse_action_name("yank_hint"),
            Some(Action::StartHints(HintMode::YankText))
        );
        assert_eq!(
            parse_action_name("yank_link_hint"),
            Some(Action::StartHints(HintMode::YankLink))
        );
        assert_eq!(
            Action::StartHints(HintMode::YankText).to_host_effect(),
            Some(HostEffect::StartHints(HintMode::YankText))
        );
        assert_eq!(
            Action::StartHints(HintMode::YankLink).label(),
            "yank_link_hint"
        );
        assert_eq!(
            parse_action_name("mode_hint"),
            Some(Action::SetMode(Mode::Hint))
        );
        assert_eq!(
            parse_action_name("clear_history"),
            Some(Action::ClearData(ClearTarget::History))
        );
        assert_eq!(
            parse_action_name("clear_cookies"),
            Some(Action::ClearData(ClearTarget::Cookies))
        );
        assert_eq!(
            parse_action_name("clear_cache"),
            Some(Action::ClearData(ClearTarget::Cache))
        );
        assert_eq!(
            parse_action_name("clear_session"),
            Some(Action::ClearData(ClearTarget::Session))
        );
        assert_eq!(
            parse_action_name("clear_all"),
            Some(Action::ClearData(ClearTarget::All))
        );
        assert_eq!(
            parse_action_name("clear-all"),
            Some(Action::ClearData(ClearTarget::All))
        );
        assert_eq!(Action::ClearData(ClearTarget::History).label(), "clear_history");
        assert_eq!(Action::ClearData(ClearTarget::Cookies).label(), "clear_cookies");
        assert_eq!(Action::ClearData(ClearTarget::Cache).label(), "clear_cache");
        assert_eq!(Action::ClearData(ClearTarget::Session).label(), "clear_session");
        assert_eq!(Action::ClearData(ClearTarget::All).label(), "clear_all");
        assert_eq!(
            Action::ClearData(ClearTarget::Cache).to_host_effect(),
            Some(HostEffect::ClearData(ClearTarget::Cache))
        );
        assert_eq!(ClearTarget::parse("History"), Some(ClearTarget::History));
        assert_eq!(ClearTarget::parse("cookie"), None);
        assert_eq!(parse_action_name("yank_url"), Some(Action::YankUrl));
        assert_eq!(parse_action_name("yy"), Some(Action::YankUrl));
        assert_eq!(
            parse_action_name("paste_open"),
            Some(Action::PasteOpen { new_tab: false })
        );
        assert_eq!(
            parse_action_name("paste_open_new_tab"),
            Some(Action::PasteOpen { new_tab: true })
        );
        assert_eq!(parse_action_name("reader"), Some(Action::ToggleReader));
        assert_eq!(parse_action_name("toggle_reader"), Some(Action::ToggleReader));
        assert_eq!(Action::ToggleReader.label(), "toggle_reader");
        assert_eq!(
            Action::ToggleReader.to_host_effect(),
            Some(HostEffect::ToggleReader)
        );
        assert_eq!(
            parse_action_name("pw_fill"),
            Some(Action::Password(PasswordMode::Fill))
        );
        assert_eq!(
            parse_action_name("pw_user"),
            Some(Action::Password(PasswordMode::User))
        );
        assert_eq!(
            parse_action_name("pw_copy"),
            Some(Action::Password(PasswordMode::Copy))
        );
        assert_eq!(
            parse_action_name("pw_generate"),
            Some(Action::Password(PasswordMode::Generate(None)))
        );
        assert_eq!(Action::Password(PasswordMode::Fill).label(), "pw_fill");
        assert_eq!(Action::Password(PasswordMode::User).label(), "pw_user");
        assert_eq!(Action::Password(PasswordMode::Copy).label(), "pw_copy");
        assert_eq!(
            Action::Password(PasswordMode::Generate(None)).label(),
            "pw_generate"
        );
        assert_eq!(
            Action::Password(PasswordMode::Generate(Some(24))).label(),
            "pw_generate(24)"
        );
        assert_eq!(
            Action::Password(PasswordMode::Copy).to_host_effect(),
            Some(HostEffect::Password(PasswordMode::Copy))
        );
        assert_eq!(
            parse_action_name("set_mark(a)"),
            Some(Action::SetMark('a'))
        );
        assert_eq!(
            parse_action_name("set_mark(A)"),
            Some(Action::SetMark('A'))
        );
        assert_eq!(
            parse_action_name("jump_mark(Z)"),
            Some(Action::JumpMark('Z'))
        );
        assert_eq!(
            parse_action_name("jump_mark(`)"),
            Some(Action::JumpMark('`'))
        );
        assert_eq!(parse_action_name("set_mark(`)"), None);
        assert_eq!(parse_action_name("set_mark(1)"), None);
        assert_eq!(parse_action_name("does_not_exist"), None);
    }
}
