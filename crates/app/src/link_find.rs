use crate::hints::js_string_literal;

pub const CLEAR_LINK_FIND_JS: &str = r#"(function() {
  var state = window.__browser_link_find;
  var nodes = [];
  if (state && Array.isArray(state.matches)) {
    nodes = state.matches;
  } else {
    nodes = document.querySelectorAll("[data-browser-orig-bg]");
  }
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

pub const FOLLOW_LINK_FIND_JS: &str = r#"(function() {
  var state = window.__browser_link_find;
  if (!state || !Array.isArray(state.matches) || state.matches.length === 0) {
    delete window.__browser_link_find;
    return "empty";
  }
  var idx = state.index;
  if (idx < 0 || idx >= state.matches.length) idx = 0;
  var target = state.matches[idx];
  var nodes = state.matches;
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
  if (!target) return "empty";
  target.click();
  return "ok";
})();"#;

/// Highlights visible `a[href]` elements whose trimmed text matches `query`
/// case-insensitively and returns `"count:<n>"`.
pub fn find_links_js(query: &str) -> String {
    let query_lit = js_string_literal(query.trim());
    format!(
        r##"(function() {{
  function clearAll() {{
    var prev = window.__browser_link_find;
    var list = (prev && Array.isArray(prev.matches))
      ? prev.matches
      : document.querySelectorAll("[data-browser-orig-bg]");
    for (var i = 0; i < list.length; i++) {{
      var el = list[i];
      if (!el || !el.style) continue;
      var bg = el.getAttribute("data-browser-orig-bg");
      var color = el.getAttribute("data-browser-orig-color");
      var outline = el.getAttribute("data-browser-orig-outline");
      if (bg !== null) {{
        el.style.backgroundColor = bg;
        el.removeAttribute("data-browser-orig-bg");
      }}
      if (color !== null) {{
        el.style.color = color;
        el.removeAttribute("data-browser-orig-color");
      }}
      if (outline !== null) {{
        el.style.outline = outline;
        el.removeAttribute("data-browser-orig-outline");
      }}
    }}
    delete window.__browser_link_find;
  }}

  clearAll();
  var needle = {query_lit}.toLowerCase();
  if (!needle) return "count:0";

  var nodes = document.querySelectorAll("a[href]");
  var matches = [];
  for (var i = 0; i < nodes.length; i++) {{
    var el = nodes[i];
    var style = window.getComputedStyle(el);
    if (style.visibility === "hidden" || style.display === "none") continue;
    var rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) continue;
    var text = (el.textContent || "").trim().toLowerCase();
    if (text.indexOf(needle) === -1) continue;
    el.setAttribute("data-browser-orig-bg", el.style.backgroundColor || "");
    el.setAttribute("data-browser-orig-color", el.style.color || "");
    el.setAttribute("data-browser-orig-outline", el.style.outline || "");
    el.style.backgroundColor = "#ffe066";
    el.style.color = "#111";
    el.style.outline = "1px solid #d97706";
    matches.push(el);
  }}

  if (matches.length === 0) return "count:0";
  var active = matches[0];
  active.style.backgroundColor = "#ff922b";
  active.style.color = "#111";
  active.style.outline = "2px solid #c2410c";
  active.scrollIntoView({{ block: "center", inline: "nearest" }});
  window.__browser_link_find = {{ matches: matches, index: 0 }};
  return "count:" + matches.length;
}})();"##
    )
}

/// Moves the active link-find highlight by `delta` (wrapping modulo count) and
/// returns `"ok"` or `"empty"`.
pub fn step_link_find_js(delta: i32) -> String {
    format!(
        r##"(function() {{
  var state = window.__browser_link_find;
  if (!state || !Array.isArray(state.matches) || state.matches.length === 0) {{
    return "empty";
  }}
  var len = state.matches.length;
  var prev = state.matches[state.index];
  if (prev && prev.style) {{
    prev.style.backgroundColor = "#ffe066";
    prev.style.color = "#111";
    prev.style.outline = "1px solid #d97706";
  }}
  var nextIdx = ((state.index + ({delta} % len)) + len) % len;
  state.index = nextIdx;
  var active = state.matches[nextIdx];
  if (!active || !active.style) return "empty";
  active.style.backgroundColor = "#ff922b";
  active.style.color = "#111";
  active.style.outline = "2px solid #c2410c";
  active.scrollIntoView({{ block: "center", inline: "nearest" }});
  return "ok";
}})();"##
    )
}
