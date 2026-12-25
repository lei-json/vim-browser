use std::cell::RefCell;

use browser_core::{Highlights, Mode, PickerItem, PickerKind};
use gtk4::gdk::Display;
use gtk4::glib::markup_escape_text;
use gtk4::{CssProvider, STYLE_PROVIDER_PRIORITY_APPLICATION, Settings};

thread_local! {
    static HIGHLIGHT_PROVIDER: RefCell<Option<CssProvider>> = const { RefCell::new(None) };
}

// Palette matched to ~/.config/kitty/kitty-themes/Mathias.conf and
// ~/.config/nvim/lua/plugins/colorscheme.lua.
const CYAN: &str = "#67d9f0";
const GREEN: &str = "#a6e32d";
const PURPLE: &str = "#c48dff";
const AMBER: &str = "#fc951e";
const FG_BRIGHT: &str = "#f2f2f2";
const FG_COMMENT: &str = "#545454";
const FG_PUNCT: &str = "#888888";

const APP_CSS: &str = r#"
* {
  font-family: "JetBrainsMono Nerd Font Mono", "JetBrainsMono Nerd Font", monospace;
  font-size: 14px;
}

window,
window.nvim-window,
window.nvim-dialog,
headerbar,
stack,
box.root-box,
scrolledwindow,
scrolledwindow.nvim-scroll,
viewport {
  background-color: #000000;
  color: #bbbbbb;
}

.top-bar {
  background-color: #000000;
  border-bottom: 1px solid #1f1f1f;
  padding: 0;
}

.bottom-bar {
  background-color: #000000;
  border-top: none;
  padding: 0;
}

.mode-pill {
  font-weight: bold;
  border-radius: 0;
  padding: 4px 12px;
  min-width: 34px;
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
  background-color: #1a1a1a;
  color: #c48dff;
  border: none;
  border-right: 1px solid #1f1f1f;
  border-radius: 0;
  padding: 4px 12px;
  font-weight: bold;
}

.container-pill-private {
  color: #fa2573;
}

.shield-pill-off {
  background-color: #3a1216;
  color: #ff6b6b;
  border: none;
  border-right: 1px solid #1f1f1f;
  border-radius: 0;
  padding: 4px 10px;
  font-weight: bold;
}

.fullscreen-banner {
  background-color: #16181d;
  color: #f2f2f2;
  border-bottom: 1px solid #30343f;
  padding: 4px 12px;
  font-weight: bold;
}

.tab-strip {
  padding: 0;
}

button.ws-tab {
  background-image: none;
  background-color: #000000;
  color: #6e6e6e;
  border: none;
  border-right: 1px solid #1f1f1f;
  border-bottom: 2px solid transparent;
  border-radius: 0;
  box-shadow: none;
  text-shadow: none;
  padding: 6px 14px;
  min-height: 34px;
  min-width: 96px;
  font-weight: normal;
}

button.ws-tab:hover {
  background-color: #111111;
  color: #bbbbbb;
}

button.ws-tab.ws-tab-active {
  background-color: #1a1a1a;
  color: #f2f2f2;
  border-bottom-color: #67d9f0;
  font-weight: bold;
}

button.ws-tab.ws-tab-private {
  color: #b03a62;
}

button.ws-tab.ws-tab-private.ws-tab-active {
  color: #fa2573;
  border-bottom-color: #fa2573;
}

button.ws-tab.ws-tab-container {
  color: #8b6cb0;
}

button.ws-tab.ws-tab-container.ws-tab-active {
  color: #c48dff;
  border-bottom-color: #c48dff;
}

entry.nvim-entry {
  background-image: none;
  background-color: #0d0d0d;
  color: #f2f2f2;
  border: 1px solid #242424;
  border-radius: 0;
  box-shadow: none;
  outline: none;
  padding: 6px 10px;
  min-height: 32px;
  caret-color: #67d9f0;
}

entry.nvim-entry:focus,
entry.nvim-entry:focus-within {
  background-color: #141414;
  border-color: #545454;
  outline: none;
}

entry.nvim-entry.entry-locked {
  color: #6e6e6e;
  background-color: #050505;
  border-color: #1a1a1a;
  caret-color: transparent;
}

entry.nvim-cmdline,
entry.nvim-cmdline:focus,
entry.nvim-cmdline:focus-within,
entry.nvim-cmdline.entry-locked {
  background-image: none;
  background-color: #000000;
  color: #f2f2f2;
  border: none;
  border-radius: 0;
  box-shadow: none;
  outline: none;
  outline-style: none;
  padding: 0;
  margin: 0;
  min-height: 26px;
  caret-color: #67d9f0;
}

entry.nvim-cmdline.entry-locked {
  color: #545454;
  caret-color: transparent;
}

entry.nvim-cmdline text {
  background-color: #000000;
}

.command-bar {
  background-color: #000000;
  padding: 4px 10px 6px 10px;
}

.command-prefix {
  color: #fc951e;
  font-weight: bold;
  padding: 0 4px 0 0;
}

.find-bar {
  background-color: #000000;
  padding: 4px 10px;
}

.find-prefix {
  color: #c48dff;
  font-weight: bold;
  padding: 0 4px 0 0;
}

.find-count {
  color: #545454;
}

.status-row {
  background-color: #000000;
  border-top: 1px solid #1f1f1f;
  padding: 0;
}

.status-line {
  color: #bbbbbb;
  padding: 4px 12px;
}

.status-buffer {
  color: #888888;
  padding: 4px 12px;
}

.picker-box {
  background-color: #0a0a0a;
  border: 1px solid #2a2a2a;
  border-radius: 0;
  padding: 10px;
}

.picker-header {
  color: #545454;
  padding-bottom: 4px;
}

listbox.picker-list {
  background-color: #000000;
  border: 1px solid #1f1f1f;
  border-radius: 0;
}

listbox.picker-list row {
  background-color: #000000;
  color: #bbbbbb;
  padding: 5px 8px;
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

.sidebar {
  background-color: #050505;
  border-right: 1px solid #1f1f1f;
}

.sidebar-header {
  background-color: #0a0a0a;
  border-bottom: 1px solid #1f1f1f;
  padding: 8px 10px;
}

.sidebar-search {
  background-color: #000000;
  border-bottom: 1px solid #1f1f1f;
  padding: 4px 10px;
}

.sidebar-search-prefix {
  color: #c48dff;
  font-weight: bold;
  padding: 0 4px 0 0;
}

.sidebar-footer {
  background-color: #0a0a0a;
  border-top: 1px solid #1f1f1f;
  padding: 4px 10px;
}

button.sidebar-close {
  background-image: none;
  background-color: transparent;
  color: #545454;
  border: none;
  box-shadow: none;
  padding: 0 6px;
  min-height: 24px;
  min-width: 24px;
  font-weight: bold;
}

button.sidebar-close:hover {
  color: #fa2573;
  background-color: #1a1a1a;
  border-radius: 0;
}

listbox.sidebar-list {
  background-color: #050505;
}

listbox.sidebar-list row {
  background-color: #050505;
  color: #bbbbbb;
  padding: 3px 8px;
  border-left: 2px solid transparent;
}

listbox.sidebar-list row.sidebar-group:hover,
listbox.sidebar-list row.sidebar-leaf:hover,
listbox.sidebar-list row.sidebar-leaf:selected {
  background-color: #1a1a1a;
  border-left-color: #67d9f0;
}

listbox.sidebar-list row.sidebar-static {
  background-color: #050505;
}

.which-key {
  background-color: #050505;
  border-top: 1px solid #1f1f1f;
  padding: 0;
}

.which-key-header {
  background-color: #0a0a0a;
  border-bottom: 1px solid #1f1f1f;
  padding: 5px 12px;
}

.which-key-hint {
  color: #545454;
}

.which-key-grid {
  background-color: #050505;
  padding: 6px 12px 10px 12px;
}

.which-key-section {
  margin-top: 6px;
  padding-bottom: 2px;
  border-bottom: 1px solid #161616;
}

.which-key-item {
  padding: 1px 0;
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

pub fn install(highlights: &Highlights) {
    if let Some(settings) = Settings::default() {
        prefer_dark_theme(&settings);
        settings.set_gtk_error_bell(false);
    }
    if let Some(display) = Display::default() {
        let base_provider = CssProvider::new();
        base_provider.load_from_data(APP_CSS);
        gtk4::style_context_add_provider_for_display(
            &display,
            &base_provider,
            STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let hl_provider = CssProvider::new();
        hl_provider.load_from_data(&build_highlights_css(highlights));
        gtk4::style_context_add_provider_for_display(
            &display,
            &hl_provider,
            STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
        HIGHLIGHT_PROVIDER.with(|slot| {
            *slot.borrow_mut() = Some(hl_provider);
        });
    }
}

pub fn apply_highlights(highlights: &Highlights) {
    let css = build_highlights_css(highlights);
    HIGHLIGHT_PROVIDER.with(|slot| {
        if let Some(provider) = slot.borrow().as_ref() {
            provider.load_from_data(&css);
        }
    });
}

fn build_highlights_css(highlights: &Highlights) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let normal = highlights.resolve("Normal");
    if normal.font_family.is_some() || normal.font_size.is_some() {
        out.push_str("* {\n");
        if let Some(ref fam) = normal.font_family {
            let _ = writeln!(out, "  font-family: {fam};");
        }
        if let Some(size) = normal.font_size {
            let _ = writeln!(out, "  font-size: {size}px;");
        }
        out.push_str("}\n");
    }
    if normal.bg.is_some() || normal.fg.is_some() {
        out.push_str("window, window.nvim-window, window.nvim-dialog, headerbar, stack, box.root-box, scrolledwindow, scrolledwindow.nvim-scroll, viewport {\n");
        if let Some(ref bg) = normal.bg {
            let _ = writeln!(out, "  background-color: {bg};");
        }
        if let Some(ref fg) = normal.fg {
            let _ = writeln!(out, "  color: {fg};");
        }
        out.push_str("}\n");
    }

    let push_rule = |out: &mut String, selector: &str, group: &str, border_prop: &str| {
        let hl = highlights.resolve(group);
        let _ = writeln!(out, "{selector} {{");
        if let Some(ref fg) = hl.fg {
            let _ = writeln!(out, "  color: {fg};");
        }
        if let Some(ref bg) = hl.bg {
            let _ = writeln!(out, "  background-color: {bg};");
        }
        if let Some(ref border) = hl.border {
            let _ = writeln!(out, "  {border_prop}: {border};");
        }
        if let Some(bold) = hl.bold {
            let _ = writeln!(out, "  font-weight: {};", if bold { "bold" } else { "normal" });
        }
        if let Some(radius) = hl.radius {
            let _ = writeln!(out, "  border-radius: {radius}px;");
        }
        out.push_str("}\n");
    };

    push_rule(&mut out, ".mode-normal", "ModeNormal", "border-color");
    push_rule(&mut out, ".mode-insert", "ModeInsert", "border-color");
    push_rule(&mut out, ".mode-command", "ModeCommand", "border-color");
    push_rule(&mut out, ".mode-find", "ModeFind", "border-color");
    push_rule(&mut out, ".mode-hint", "ModeHint", "border-color");
    push_rule(&mut out, ".mode-passthrough", "ModePassthrough", "border-color");
    push_rule(&mut out, ".status-row, .status-line, .status-buffer", "StatusLine", "border-color");
    push_rule(&mut out, "button.ws-tab", "TabLine", "border-bottom-color");
    push_rule(&mut out, "button.ws-tab.ws-tab-active", "TabLineSel", "border-bottom-color");
    push_rule(&mut out, ".container-pill", "ContainerPill", "border-color");
    push_rule(&mut out, ".shield-pill-off", "ShieldOff", "border-color");
    push_rule(&mut out, ".command-prefix", "CommandPrefix", "border-color");
    push_rule(&mut out, ".find-prefix", "FindPrefix", "border-color");
    out
}

fn prefer_dark_theme(settings: &Settings) {
    use gtk4::glib::EnumClass;
    use gtk4::prelude::ObjectExt;
    if let Some(pspec) = settings.find_property("gtk-interface-color-scheme")
        && let Some(enum_class) = EnumClass::with_type(pspec.value_type())
        && let Some(dark) = enum_class.value_by_nick("dark")
    {
        // Use the GTK 4.20+ property dynamically so Cargo stays on feature v4_10.
        settings.set_property_from_value("gtk-interface-color-scheme", &dark.to_value(&enum_class));
    } else {
        settings.set_gtk_application_prefer_dark_theme(true);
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

pub fn format_picker_header(count: usize) -> String {
    format!("-- picker: tabs, bookmarks, history ({count})")
}

pub fn format_picker_row_markup(item: &PickerItem) -> (String, String, Option<String>) {
    let kind_markup = match item.kind {
        PickerKind::Mark(name) => span(CYAN, true, &format!("mark {name}  ")),
        PickerKind::Jump(_) => span(AMBER, true, "jump    "),
        PickerKind::Account => span(CYAN, true, "account "),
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
        };
        let (kind, title, url) = format_picker_row_markup(&item);
        assert!(kind.contains("bookmark"));
        assert!(title.contains("Docs &amp; &lt;Guide&gt;"));
        assert!(url.unwrap().contains("a=1&amp;b=2"));
    }

    #[test]
    fn builds_css_overrides_from_highlights() {
        let mut hls = Highlights::with_defaults();
        hls.set(
            "ModeNormal",
            browser_core::Highlight {
                bg: Some("#f2f2f2".to_string()),
                fg: Some("#000000".to_string()),
                ..browser_core::Highlight::default()
            },
        )
        .unwrap();
        hls.set(
            "TabLineSel",
            browser_core::Highlight {
                border: Some("#fa2573".to_string()),
                ..browser_core::Highlight::default()
            },
        )
        .unwrap();
        let css = build_highlights_css(&hls);
        assert!(css.contains(".mode-normal {"));
        assert!(css.contains("background-color: #f2f2f2;"));
        assert!(css.contains("border-bottom-color: #fa2573;"));
    }
}
