use browser_core::{Highlights, HintMode};

pub const CLEAR_HINTS_JS: &str = r#"(function() {
  try {
    var roots = document.querySelectorAll('[id="__browser_hints_root"]');
    for (var i = 0; i < roots.length; i++) roots[i].remove();
    delete window.__browser_hints;
  } catch (_) {}
  return "ok";
})();"#;

/// Builds JS that renders prefix-free home-row hint badges over visible
/// target elements in the viewport for `mode` and returns `"ok:<count>"`,
/// `"empty"`, or `"err:<message>"`.
pub fn show_hints_js(mode: HintMode, highlights: &Highlights) -> String {
    let (mode_name, group_name) = match mode {
        HintMode::Click => ("click", "HintClick"),
        HintMode::NewTab => ("new_tab", "HintNewTab"),
        HintMode::YankText => ("yank_text", "HintYankText"),
        HintMode::YankLink => ("yank_link", "HintYankLink"),
    };
    let selector = match mode {
        HintMode::Click | HintMode::NewTab => {
            r#"a[href], button, input:not([type="hidden"]), select, textarea, summary, [role="button"], [role="link"], [onclick], [contenteditable="true"]"#
        }
        HintMode::YankLink => r#"a[href], [role="link"][href]"#,
        HintMode::YankText => {
            r#"pre, code, p, h1, h2, h3, h4, h5, h6, li, blockquote, td, th, figcaption, dt, dd, a[href], button, [role="button"]"#
        }
    };
    let hl = highlights.resolve(group_name);
    let badge_bg = hl.bg.as_deref().unwrap_or("#000000");
    let badge_fg = hl.fg.as_deref().unwrap_or("#f2f2f2");
    let badge_border = match hl.border.as_deref() {
        Some(color) => format!("1px solid {color}"),
        None => "none".to_string(),
    };
    let badge_radius = format!("{}px", hl.radius.unwrap_or(0));
    let badge_weight = if hl.bold.unwrap_or(true) { "bold" } else { "normal" };
    let badge_size = hl.font_size.unwrap_or(11);
    let badge_family = hl
        .font_family
        .as_deref()
        .unwrap_or("JetBrainsMono Nerd Font Mono, JetBrainsMono Nerd Font, ui-monospace, monospace");
    let badge_font = format!("{badge_weight} {badge_size}px/1.25 {badge_family}");
    let mode_lit = js_string_literal(mode_name);
    let selector_lit = js_string_literal(selector);
    let bg_lit = js_string_literal(badge_bg);
    let fg_lit = js_string_literal(badge_fg);
    let border_lit = js_string_literal(&badge_border);
    let radius_lit = js_string_literal(&badge_radius);
    let font_lit = js_string_literal(&badge_font);
    format!(
        r##"(function() {{
  try {{
  var oldRoots = document.querySelectorAll('[id="__browser_hints_root"]');
  for (var r = 0; r < oldRoots.length; r++) oldRoots[r].remove();
  delete window.__browser_hints;

  var mount = document.documentElement || document.body;
  if (!mount) return "empty";

  var mode = {mode_lit};
  var selector = {selector_lit};
  var nodes = document.querySelectorAll(selector);
  var visible = [];
  var vw = window.innerWidth || document.documentElement.clientWidth || 0;
  var vh = window.innerHeight || document.documentElement.clientHeight || 0;

  function readHref(el) {{
    if (typeof el.href === "string") return el.href;
    if (el.href && typeof el.href.baseVal === "string") return el.href.baseVal;
    return "";
  }}

  function readText(el) {{
    var raw = "";
    try {{
      raw = typeof el.innerText === "string" ? el.innerText : (el.textContent || "");
    }} catch (_) {{
      raw = el.textContent || "";
    }}
    return raw.trim();
  }}

  for (var i = 0; i < nodes.length; i++) {{
    var el = nodes[i];
    if ((mode === "click" || mode === "new_tab") && el.disabled) continue;
    if (el.closest && el.closest("#__browser_hints_root")) continue;
    if (mode === "yank_link" && !readHref(el)) continue;
    var text = "";
    if (mode === "yank_text") {{
      if ((el.tagName || "").toUpperCase() === "CODE" && el.closest && el.closest("pre")) continue;
      text = readText(el);
      if (!text) continue;
      var parent = el.parentElement;
      if (parent && parent.matches && parent.matches("p, li, blockquote, h1, h2, h3, h4, h5, h6, td, th, dd, dt, figcaption")) {{
        if (readText(parent) === text) continue;
      }}
    }}
    var rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) continue;
    if (rect.bottom <= 0 || rect.right <= 0 || rect.top >= vh || rect.left >= vw) continue;
    var style = window.getComputedStyle(el);
    if (style.visibility === "hidden" || style.display === "none") continue;
    visible.push({{ el: el, rect: rect }});
  }}

  if (visible.length === 0) return "empty";

  function makeLabels(count) {{
    var alpha = "asdfghjklqwertyuiop";
    var queue = [];
    for (var i = 0; i < alpha.length; i++) {{
      queue.push(alpha[i]);
    }}
    if (count <= alpha.length) {{
      return queue.slice(0, count);
    }}
    var idx = 0;
    while (queue.length - idx < count) {{
      var prefix = queue[idx++];
      for (var j = 0; j < alpha.length; j++) {{
        queue.push(prefix + alpha[j]);
      }}
    }}
    return queue.slice(idx, idx + count);
  }}

  var labels = makeLabels(visible.length);
  var root = document.createElement("div");
  root.id = "__browser_hints_root";
  root.style.position = "fixed";
  root.style.top = "0";
  root.style.left = "0";
  root.style.width = "0";
  root.style.height = "0";
  root.style.overflow = "visible";
  root.style.pointerEvents = "none";
  root.style.zIndex = "2147483647";

  var items = [];
  for (var k = 0; k < visible.length; k++) {{
    var entry = visible[k];
    var label = labels[k];
    var badge = document.createElement("span");
    badge.style.position = "fixed";
    badge.style.left = Math.max(0, Math.round(entry.rect.left)) + "px";
    badge.style.top = Math.max(0, Math.round(entry.rect.top)) + "px";
    badge.style.zIndex = "2147483647";
    badge.style.pointerEvents = "none";
    badge.style.background = {bg_lit};
    badge.style.color = {fg_lit};
    badge.style.font = {font_lit};
    badge.style.letterSpacing = "0.04em";
    badge.style.padding = "1px 4px";
    badge.style.border = {border_lit};
    badge.style.borderRadius = {radius_lit};
    badge.style.boxShadow = "0 2px 6px rgba(0, 0, 0, 0.5)";
    badge.textContent = label.toUpperCase();
    root.appendChild(badge);
    items.push({{ label: label, el: entry.el, badge: badge }});
  }}

  mount.appendChild(root);
  window.__browser_hints = {{ items: items, mode: mode }};
  return "ok:" + items.length;
  }} catch (err) {{
    try {{
      var errRoots = document.querySelectorAll('[id="__browser_hints_root"]');
      for (var e = 0; e < errRoots.length; e++) errRoots[e].remove();
      delete window.__browser_hints;
    }} catch (_) {{}}
    return "err:" + String(err);
  }}
}})();"##
    )
}

/// Builds JS that narrows visible hint badges to `prefix` and triggers the
/// element on an exact unique match.
///
/// Returns `"miss"`, `"pending"`, `"click"`, `"input"`, `"new_tab:<url>"`,
/// `"yank:<text>"`, or `"err:<message>"`.
pub fn filter_hints_js(prefix: &str) -> String {
    let prefix_lit = js_string_literal(prefix);
    format!(
        r#"(function() {{
  try {{
  var state = window.__browser_hints;
  if (!state) return "miss";
  var prefix = {prefix_lit};
  var matches = [];

  for (var i = 0; i < state.items.length; i++) {{
    var item = state.items[i];
    if (item.label.indexOf(prefix) === 0) {{
      matches.push(item);
      item.badge.style.display = "inline-block";
      while (item.badge.firstChild) item.badge.removeChild(item.badge.firstChild);
      if (prefix.length > 0) {{
        var done = document.createElement("span");
        done.style.opacity = "0.4";
        done.textContent = prefix.toUpperCase();
        var rest = document.createElement("span");
        rest.textContent = item.label.slice(prefix.length).toUpperCase();
        item.badge.appendChild(done);
        item.badge.appendChild(rest);
      }} else {{
        item.badge.textContent = item.label.toUpperCase();
      }}
    }} else {{
      item.badge.style.display = "none";
    }}
  }}

  if (matches.length === 0) {{
    var roots = document.querySelectorAll('[id="__browser_hints_root"]');
    for (var r = 0; r < roots.length; r++) roots[r].remove();
    delete window.__browser_hints;
    return "miss";
  }}

  if (matches.length === 1 && matches[0].label === prefix) {{
    var target = matches[0].el;
    var mode = state.mode || "click";
    var rootsDone = document.querySelectorAll('[id="__browser_hints_root"]');
    for (var d = 0; d < rootsDone.length; d++) rootsDone[d].remove();
    delete window.__browser_hints;

    var href = "";
    if (typeof target.href === "string") {{
      href = target.href;
    }} else if (target.href && typeof target.href.baseVal === "string") {{
      href = target.href.baseVal;
    }}
    if (mode === "yank_link") {{
      return href ? ("yank:" + href) : "miss";
    }}
    if (mode === "yank_text") {{
      var raw = "";
      try {{
        raw = typeof target.innerText === "string" ? target.innerText : (target.textContent || "");
      }} catch (_) {{
        raw = target.textContent || "";
      }}
      var text = raw.trim();
      return text ? ("yank:" + text) : "miss";
    }}
    if (mode === "new_tab" && href) {{
      return "new_tab:" + href;
    }}
    var tag = (target.tagName || "").toLowerCase();
    var isEditable = tag === "input" || tag === "textarea" || tag === "select" || target.isContentEditable;
    if (mode === "click" && isEditable) {{
      try {{
        target.focus();
      }} catch (_) {{}}
      return "input";
    }}
    try {{
      if (typeof target.click === "function") {{
        target.click();
      }} else {{
        target.dispatchEvent(new MouseEvent("click", {{ bubbles: true, cancelable: true, view: window }}));
      }}
    }} catch (_) {{}}
    return "click";
  }}

  return "pending";
  }} catch (err) {{
    try {{
      var errRoots = document.querySelectorAll('[id="__browser_hints_root"]');
      for (var e = 0; e < errRoots.length; e++) errRoots[e].remove();
      delete window.__browser_hints;
    }} catch (_) {{}}
    return "err:" + String(err);
  }}
}})();"#,
    )
}

pub(crate) fn js_string_literal(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            '<' => out.push_str("\\u003c"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_distinct_mode_scripts_for_click_and_yank_hints() {
        let mut hls = Highlights::with_defaults();
        let click = show_hints_js(HintMode::Click, &hls);
        assert!(click.contains(r#"var mode = "click""#));
        assert!(click.contains("#000000"));
        assert!(click.contains("#f2f2f2"));
        assert!(click.contains("1px solid #f2f2f2"));
        assert!(click.contains("boxShadow"));
        assert!(!click.contains("#ffd43b"));

        let new_tab = show_hints_js(HintMode::NewTab, &hls);
        assert!(new_tab.contains(r#"var mode = "new_tab""#));
        assert!(new_tab.contains("#000000"));

        let yank_text = show_hints_js(HintMode::YankText, &hls);
        assert!(yank_text.contains(r#"var mode = "yank_text""#));
        assert!(yank_text.contains("#67d9f0"));
        assert!(yank_text.contains("blockquote"));
        assert!(yank_text.contains("pre, code, p"));

        let yank_link = show_hints_js(HintMode::YankLink, &hls);
        assert!(yank_link.contains(r#"var mode = "yank_link""#));
        assert!(yank_link.contains("#a6e32d"));

        hls.set(
            "HintClick",
            browser_core::Highlight {
                bg: Some("#fa2573".to_string()),
                fg: Some("#ffffff".to_string()),
                radius: Some(3),
                font_size: Some(13),
                ..browser_core::Highlight::default()
            },
        )
        .unwrap();
        let custom = show_hints_js(HintMode::NewTab, &hls);
        assert!(custom.contains("#fa2573"));
        assert!(custom.contains("#ffffff"));
        assert!(custom.contains("3px"));
        assert!(custom.contains("13px/1.25"));
    }
}
