use browser_core::{Mode, PickerItem, PickerKind, PickerSource};
use gtk4::gdk::Display;
use gtk4::glib::markup_escape_text;
use gtk4::{CssProvider, STYLE_PROVIDER_PRIORITY_APPLICATION, Settings};

// Palette matched to ~/.config/kitty/kitty-themes/Mathias.conf and
// ~/.config/nvim/lua/plugins/colorscheme.lua.
const CYAN: &str = "#67d9f0";
const GREEN: &str = "#a6e32d";
const PURPLE: &str = "#c48dff";
const AMBER: &str = "#fc951e";
const PINK: &str = "#fa2573";
const FG_BRIGHT: &str = "#f2f2f2";
const FG_COMMENT: &str = "#545454";
const FG_PUNCT: &str = "#888888";

const APP_CSS: &str = r#"
* {
  font-family: "JetBrainsMono Nerd Font Mono", "JetBrainsMono Nerd Font", monospace;
  font-size: 12px;
}

window.nvim-window,
window.nvim-dialog {
  background-color: #000000;
  color: #bbbbbb;
}

.top-bar {
  background-color: #000000;
  border-bottom: 1px solid #1f1f1f;
  padding: 4px 6px;
}

.bottom-bar {
  background-color: #000000;
  border-top: 1px solid #1f1f1f;
  padding: 3px 6px 4px 6px;
}

.mode-pill {
  font-weight: bold;
  border-radius: 3px;
  padding: 2px 8px;
  min-width: 24px;
  color: #000000;
}

.mode-normal {
  background-color: #67d9f0;
}

.mode-insert {
  background-color: #a6e32d;
}

.mode-command {
  background-color: #fc951e;
}

.mode-find {
  background-color: #c48dff;
}

.mode-hint {
  background-color: #fa2573;
}

.mode-passthrough {
  background-color: #e52222;
}

.container-pill {
  background-color: #141414;
  color: #c48dff;
  border: 1px solid #2a2a2a;
  border-radius: 3px;
  padding: 2px 6px;
  font-weight: bold;
}

.container-pill-private {
  color: #fa2573;
  border-color: #4d1930;
}

.tab-strip {
  padding: 0 2px;
}

button.ws-tab {
  background-image: none;
  background-color: #111111;
  color: #888888;
  border: 1px solid #242424;
  border-radius: 9px;
  box-shadow: none;
  text-shadow: none;
  padding: 1px 7px;
  min-height: 20px;
  min-width: 22px;
  font-weight: bold;
}

button.ws-tab:hover {
  background-color: #1a1a1a;
  color: #f2f2f2;
  border-color: #545454;
}

button.ws-tab.ws-tab-active {
  background-color: #222222;
  color: #67d9f0;
  border-color: #67d9f0;
  border-radius: 12px;
  padding: 1px 11px;
}

button.ws-tab.ws-tab-private {
  color: #fa2573;
}

button.ws-tab.ws-tab-private.ws-tab-active {
  border-color: #fa2573;
}

button.ws-tab.ws-tab-container {
  color: #c48dff;
}

button.ws-tab.ws-tab-container.ws-tab-active {
  border-color: #c48dff;
}

entry.nvim-entry {
  background-image: none;
  background-color: #0d0d0d;
  color: #f2f2f2;
  border: 1px solid #242424;
  border-radius: 3px;
  box-shadow: none;
  padding: 2px 6px;
  min-height: 22px;
  caret-color: #67d9f0;
}

entry.nvim-entry:focus {
  background-color: #141414;
  border-color: #545454;
}

entry.nvim-entry.entry-locked {
  color: #888888;
  background-color: #050505;
  border-color: #1a1a1a;
}

.command-bar {
  background-color: #050505;
  padding: 1px 0;
}

.command-prefix {
  color: #fc951e;
  font-weight: bold;
  padding: 0 2px;
}

.find-bar {
  background-color: #050505;
  padding: 1px 0;
}

.find-prefix {
  color: #c48dff;
  font-weight: bold;
  padding: 0 2px;
}

.find-count {
  color: #545454;
}

.status-row {
  padding-top: 2px;
}

.status-line {
  color: #bbbbbb;
}

.status-buffer {
  color: #545454;
}

.picker-box {
  background-color: #0a0a0a;
  border: 1px solid #2a2a2a;
  border-radius: 4px;
  padding: 6px;
}

.picker-header {
  color: #545454;
  padding-bottom: 2px;
}

listbox.picker-list {
  background-color: #000000;
  border: 1px solid #1f1f1f;
  border-radius: 3px;
}

listbox.picker-list row {
  background-color: #000000;
  color: #bbbbbb;
  padding: 2px 4px;
  border-left: 2px solid transparent;
}

listbox.picker-list row:selected,
listbox.picker-list row:hover {
  background-color: #1a1a1a;
  border-left-color: #67d9f0;
}

textview.nvim-textview,
textview.nvim-textview text {
  background-color: #000000;
  color: #bbbbbb;
}

.nvim-markup-view {
  background-color: #000000;
  color: #bbbbbb;
  padding: 12px;
}

scrolledwindow.nvim-scroll {
  background-color: #000000;
}
"#;

pub const MODE_CLASSES: &[&str] = &[
    "mode-normal",
    "mode-insert",
    "mode-command",
    "mode-find",
    "mode-hint",
    "mode-passthrough",
];

pub fn mode_css_class(mode: Mode) -> &'static str {
    match mode {
        Mode::Normal => "mode-normal",
        Mode::Insert => "mode-insert",
        Mode::Command => "mode-command",
        Mode::Find => "mode-find",
        Mode::Hint => "mode-hint",
        Mode::Passthrough => "mode-passthrough",
    }
}

pub fn install() {
    if let Some(settings) = Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(true);
    }
    if let Some(display) = Display::default() {
        let provider = CssProvider::new();
        provider.load_from_data(APP_CSS);
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn span(color: &str, bold: bool, text: &str) -> String {
    let escaped = markup_escape_text(text);
    if bold {
        format!("<span foreground=\"{color}\" weight=\"bold\">{escaped}</span>")
    } else {
        format!("<span foreground=\"{color}\">{escaped}</span>")
    }
}

pub fn format_picker_header(source: PickerSource, count: usize) -> String {
    match source {
        PickerSource::All => format!("-- picker: tabs, bookmarks, history ({count})"),
        PickerSource::Bookmarks => format!("-- bookmarks ({count})"),
        PickerSource::History => format!("-- history ({count})"),
    }
}

pub fn format_picker_row_markup(item: &PickerItem) -> (String, String, Option<String>) {
    let kind_markup = match item.kind {
        PickerKind::Bookmark => span(GREEN, true, "bookmark"),
        PickerKind::History => span(PURPLE, true, "history "),
        PickerKind::Tab => span(AMBER, true, "tab     "),
    };
    let display_title = if item.title.trim().is_empty() {
        item.url.as_str()
    } else {
        item.title.as_str()
    };
    let title_markup = format!(
        "{}{}{}",
        span(FG_PUNCT, false, "\""),
        span(FG_BRIGHT, false, display_title),
        span(FG_PUNCT, false, "\""),
    );
    let url_markup = if !item.url.is_empty() && item.url != display_title {
        Some(format!(
            "{} {}",
            span(FG_COMMENT, false, "--"),
            span(CYAN, false, &item.url),
        ))
    } else {
        None
    };
    (kind_markup, title_markup, url_markup)
}

pub fn format_password_tree_markup(
    configured_provider: &str,
    resolved_provider: Option<&str>,
    host: Option<&str>,
    db_path: Option<&str>,
    custom_cmd_set: bool,
) -> String {
    let kw = |s: &str| span(PINK, true, s);
    let prop = |s: &str| span(CYAN, false, s);
    let s_val = |s: &str| {
        format!(
            "{}{}{}",
            span(FG_PUNCT, false, "\""),
            span(GREEN, false, s),
            span(FG_PUNCT, false, "\""),
        )
    };
    let pun = |s: &str| span(FG_PUNCT, false, s);
    let com = |s: &str| span(FG_COMMENT, false, s);
    let ty = |s: &str| span(PURPLE, true, s);
    let num = |s: &str| span(AMBER, false, s);

    let resolved = resolved_provider.unwrap_or("none");
    let host_val = host.unwrap_or("none");
    let db_val = db_path.unwrap_or("nil");
    let cmd_val = if custom_cmd_set {
        s_val("<configured>")
    } else {
        kw("nil")
    };
    let db_rendered = if db_path.is_some() {
        s_val(db_val)
    } else {
        kw("nil")
    };

    [
        com("-- passwords (external CLI adapter; secrets are never stored in browser)"),
        format!(
            "{} {} {} {}",
            kw("local"),
            ty("passwords"),
            pun("="),
            pun("{")
        ),
        format!("  {} {} {}{}", prop("provider"), pun("="), s_val(configured_provider), pun(",")),
        format!("  {} {} {}{}", prop("resolved"), pun("="), s_val(resolved), pun(",")),
        format!("  {} {} {}{}", prop("active_host"), pun("="), s_val(host_val), pun(",")),
        format!("  {} {} {}{}", prop("password_db"), pun("="), db_rendered, pun(",")),
        format!("  {} {} {}{}", prop("password_command"), pun("="), cmd_val, pun(",")),
        format!("  {} {} {}{}", prop("password"), pun("="), s_val("••••••••"), pun(",  ") + &com("-- masked")),
        format!("  {} {} {}", prop("commands"), pun("="), pun("{")),
        format!("    {} {} {},", s_val(":pw fill"), com("--"), com("autofill user + password")),
        format!("    {} {} {},", s_val(":pw user"), com("--"), com("autofill username only")),
        format!("    {} {} {},", s_val(":pw copy"), com("--"), com("copy password (auto-clears in 30s)")),
        format!("    {} {} {} {},", s_val(":pw gen"), num("16"), com("--"), com("generate CSPRNG password (8..=128)")),
        format!("    {} {} {}", s_val(":pw list"), com("--"), com("show this view")),
        format!("  {}", pun("},")),
        pun("}"),
        String::new(),
        com("-- press Esc to close"),
    ]
    .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_picker_markup_and_escapes_special_chars() {
        let item = PickerItem {
            kind: PickerKind::Bookmark,
            title: "Docs & <Guide>".to_string(),
            url: "https://example.com/?a=1&b=2".to_string(),
            tab_id: None,
            container: None,
        };
        let (kind, title, url) = format_picker_row_markup(&item);
        assert!(kind.contains("bookmark"));
        assert!(title.contains("Docs &amp; &lt;Guide&gt;"));
        assert!(url.unwrap().contains("a=1&amp;b=2"));
    }

    #[test]
    fn password_tree_markup_masks_secret_and_escapes_inputs() {
        let out = format_password_tree_markup("auto", Some("rbw"), Some("a<b>.com"), None, false);
        assert!(out.contains("a&lt;b&gt;.com"));
        assert!(out.contains("••••••••"));
        assert!(out.contains("nil"));
    }
}
