use browser_core::Highlights;
use crate::hints::js_string_literal;

const RESTORE_NODES_JS: &str = r#"for (var i = 0; i < nodes.length; i++) {
    var el = nodes[i];
    if (!el || !el.style) continue;
    var bg = el.getAttribute("data-browser-orig-bg");
    var color = el.getAttribute("data-browser-orig-color");
    var outline = el.getAttribute("data-browser-orig-outline");
    if (bg !== null) {
      el.style.backgroundColor = bg;
      el.removeAttribute("data-browser-orig-bg");
    }
    if (color !== null) {
      el.style.color = color;
      el.removeAttribute("data-browser-orig-color");
    }
    if (outline !== null) {
      el.style.outline = outline;
      el.removeAttribute("data-browser-orig-outline");
    }
  }
  delete window.__browser_link_find;"#;

struct LinkFindStyles {
    match_bg: String,
    match_fg: String,
    match_outline: String,
    active_bg: String,
    active_fg: String,
    active_outline: String,
}

fn link_find_styles(highlights: &Highlights) -> LinkFindStyles {
    let m = highlights.resolve("LinkFindMatch");
    let a = highlights.resolve("LinkFindActive");
    LinkFindStyles {
        match_bg: js_string_literal(m.bg.as_deref().unwrap_or("#ffe066")),
        match_fg: js_string_literal(m.fg.as_deref().unwrap_or("#111111")),
        match_outline: js_string_literal(&format!(
            "1px solid {}",
            m.border.as_deref().unwrap_or("#d97706")
        )),
        active_bg: js_string_literal(a.bg.as_deref().unwrap_or("#ff922b")),
        active_fg: js_string_literal(a.fg.as_deref().unwrap_or("#111111")),
        active_outline: js_string_literal(&format!(
            "2px solid {}",
            a.border.as_deref().unwrap_or("#c2410c")
        )),
    }
}

pub const CLEAR_LINK_FIND_JS: &str = r#"(function() {
  var state = window.__browser_link_find;
  var nodes = (state && Array.isArray(state.matches))
    ? state.matches
    : document.querySelectorAll("[data-browser-orig-bg]");
  for (var i = 0; i < nodes.length; i++) {
    var el = nodes[i];
    if (!el || !el.style) continue;
    var bg = el.getAttribute("data-browser-orig-bg");
    var color = el.getAttribute("data-browser-orig-color");
    var outline = el.getAttribute("data-browser-orig-outline");
    if (bg !== null) {
      el.style.backgroundColor = bg;
      el.removeAttribute("data-browser-orig-bg");
    }
    if (color !== null) {
      el.style.color = color;
      el.removeAttribute("data-browser-orig-color");
    }
    if (outline !== null) {
      el.style.outline = outline;
      el.removeAttribute("data-browser-orig-outline");
    }
  }
  delete window.__browser_link_find;
  return "ok";
})();"#;

pub fn follow_link_find_js() -> String {
    format!(
        r#"(function() {{
  var state = window.__browser_link_find;
  if (!state || !Array.isArray(state.matches) || state.matches.length === 0) {{
    delete window.__browser_link_find;
    return "empty";
  }}
  var idx = state.index;
  if (idx < 0 || idx >= state.matches.length) idx = 0;
  var target = state.matches[idx];
  var nodes = state.matches;
  {RESTORE_NODES_JS}
  if (!target) return "empty";
  target.click();
  return "ok";
}})();"#
    )
}

/// Highlights visible `a[href]` elements whose trimmed text matches `query`
/// case-insensitively and returns `"count:<n>"`.
pub fn find_links_js(query: &str, highlights: &Highlights) -> String {
    let query_lit = js_string_literal(query.trim());
    let s = link_find_styles(highlights);
    let (match_bg, match_fg, match_outline) = (&s.match_bg, &s.match_fg, &s.match_outline);
    let (active_bg, active_fg, active_outline) = (&s.active_bg, &s.active_fg, &s.active_outline);
    format!(
        r##"(function() {{
  var prev = window.__browser_link_find;
  var nodes = (prev && Array.isArray(prev.matches))
    ? prev.matches
    : document.querySelectorAll("[data-browser-orig-bg]");
  {RESTORE_NODES_JS}

  var needle = {query_lit}.toLowerCase();
  if (!needle) return "count:0";

  var allLinks = document.querySelectorAll("a[href]");
  var matches = [];
  for (var i = 0; i < allLinks.length; i++) {{
    var el = allLinks[i];
    var style = window.getComputedStyle(el);
    if (style.visibility === "hidden" || style.display === "none") continue;
    var rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) continue;
    var text = (el.textContent || "").trim().toLowerCase();
    if (text.indexOf(needle) === -1) continue;
    el.setAttribute("data-browser-orig-bg", el.style.backgroundColor || "");
    el.setAttribute("data-browser-orig-color", el.style.color || "");
    el.setAttribute("data-browser-orig-outline", el.style.outline || "");
    el.style.backgroundColor = {match_bg};
    el.style.color = {match_fg};
    el.style.outline = {match_outline};
    matches.push(el);
  }}

  if (matches.length === 0) return "count:0";
  var active = matches[0];
  active.style.backgroundColor = {active_bg};
  active.style.color = {active_fg};
  active.style.outline = {active_outline};
  active.scrollIntoView({{ block: "center", inline: "nearest" }});
  window.__browser_link_find = {{ matches: matches, index: 0 }};
  return "count:" + matches.length;
}})();"##
    )
}

/// Moves the active link-find highlight by `delta` (wrapping modulo count) and
/// returns `"ok"` or `"empty"`.
pub fn step_link_find_js(delta: i32, highlights: &Highlights) -> String {
    let s = link_find_styles(highlights);
    let (match_bg, match_fg, match_outline) = (&s.match_bg, &s.match_fg, &s.match_outline);
    let (active_bg, active_fg, active_outline) = (&s.active_bg, &s.active_fg, &s.active_outline);
    format!(
        r##"(function() {{
  var state = window.__browser_link_find;
  if (!state || !Array.isArray(state.matches) || state.matches.length === 0) {{
    return "empty";
  }}
  var len = state.matches.length;
  var prev = state.matches[state.index];
  if (prev && prev.style) {{
    prev.style.backgroundColor = {match_bg};
    prev.style.color = {match_fg};
    prev.style.outline = {match_outline};
  }}
  var nextIdx = ((state.index + ({delta} % len)) + len) % len;
  state.index = nextIdx;
  var active = state.matches[nextIdx];
  if (!active || !active.style) return "empty";
  active.style.backgroundColor = {active_bg};
  active.style.color = {active_fg};
  active.style.outline = {active_outline};
  active.scrollIntoView({{ block: "center", inline: "nearest" }});
  return "ok";
}})();"##
    )
}
