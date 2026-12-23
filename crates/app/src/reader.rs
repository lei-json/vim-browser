const OVERLAY_ID: &str = "__browser_reader_overlay";

/// Non-destructive reader mode toggle.
///
/// Renders a fixed overlay using a strict semantic tag allowlist and
/// `prefers-color-scheme` styling without mutating the underlying page DOM.
/// Returns `"on"`, `"off"`, or `"empty"`.
pub const TOGGLE_READER_JS: &str = r##"(function() {
  var OVERLAY_ID = "__browser_reader_overlay";
  var existing = document.getElementById(OVERLAY_ID);
  if (existing) {
    existing.remove();
    var prev = document.documentElement.dataset.browserPrevOverflow;
    if (typeof prev === "string") {
      document.documentElement.style.overflow = prev;
      delete document.documentElement.dataset.browserPrevOverflow;
    } else {
      document.documentElement.style.overflow = "";
    }
    return "off";
  }

  var DROP_TAGS = {
    SCRIPT: true,
    STYLE: true,
    NOSCRIPT: true,
    SVG: true,
    IFRAME: true,
    FORM: true,
    NAV: true,
    ASIDE: true,
    FOOTER: true
  };
  var SCORE_SKIP_TAGS = {
    SCRIPT: true,
    STYLE: true,
    NOSCRIPT: true,
    SVG: true,
    IFRAME: true,
    FORM: true,
    NAV: true,
    HEADER: true,
    FOOTER: true,
    ASIDE: true
  };
  var ALLOW_TAGS = {
    H1: true,
    H2: true,
    H3: true,
    H4: true,
    H5: true,
    H6: true,
    P: true,
    UL: true,
    OL: true,
    LI: true,
    BLOCKQUOTE: true,
    PRE: true,
    CODE: true,
    EM: true,
    STRONG: true,
    B: true,
    I: true,
    A: true,
    IMG: true,
    FIGURE: true,
    FIGCAPTION: true,
    TABLE: true,
    THEAD: true,
    TBODY: true,
    TR: true,
    TH: true,
    TD: true,
    HR: true,
    BR: true
  };

  var MAX_DEPTH = 64;

  function cleanTextLen(node, depth) {
    if (!node || depth > MAX_DEPTH) return 0;
    if (node.nodeType === 3) {
      return (node.nodeValue || "").trim().length;
    }
    if (node.nodeType !== 1) return 0;
    var tag = (node.tagName || "").toUpperCase();
    if (SCORE_SKIP_TAGS[tag]) return 0;
    var total = 0;
    for (var child = node.firstChild; child; child = child.nextSibling) {
      total += cleanTextLen(child, depth + 1);
    }
    return total;
  }

  function safeUrl(raw, allowFragment) {
    if (!raw) return null;
    var trimmed = raw.trim();
    if (!trimmed) return null;
    if (trimmed.charAt(0) === "#") {
      return allowFragment ? trimmed : null;
    }
    try {
      var parsed = new URL(trimmed, window.location.href);
      if (parsed.protocol === "http:" || parsed.protocol === "https:") {
        return parsed.href;
      }
    } catch (e) {
      return null;
    }
    return null;
  }

  function sanitizeInto(source, target, depth) {
    if (depth > MAX_DEPTH) return;
    for (var child = source.firstChild; child; child = child.nextSibling) {
      if (child.nodeType === 3) {
        target.appendChild(document.createTextNode(child.nodeValue || ""));
        continue;
      }
      if (child.nodeType !== 1) continue;
      var tag = (child.tagName || "").toUpperCase();
      if (DROP_TAGS[tag]) continue;
      if (!ALLOW_TAGS[tag]) {
        sanitizeInto(child, target, depth + 1);
        continue;
      }
      if (tag === "IMG") {
        var safeSrc = safeUrl(child.getAttribute("src"), false);
        if (!safeSrc) continue;
        var img = document.createElement("img");
        img.setAttribute("src", safeSrc);
        var alt = child.getAttribute("alt");
        if (alt !== null) {
          img.setAttribute("alt", alt);
        }
        target.appendChild(img);
        continue;
      }
      var el = document.createElement(tag.toLowerCase());
      if (tag === "A") {
        var safeHref = safeUrl(child.getAttribute("href"), true);
        if (safeHref) {
          el.setAttribute("href", safeHref);
        }
      }
      sanitizeInto(child, el, depth + 1);
      target.appendChild(el);
    }
  }

  var candidate = null;
  var bestLen = 200;
  var primaries = document.querySelectorAll('article, main, [role="main"]');
  for (var i = 0; i < primaries.length; i++) {
    var el = primaries[i];
    var len = cleanTextLen(el, 0);
    if (len > bestLen) {
      bestLen = len;
      candidate = el;
    }
  }

  if (!candidate) {
    var bestScore = 0;
    var containers = document.querySelectorAll("div, section");
    for (var j = 0; j < containers.length; j++) {
      var box = containers[j];
      if (box.closest && box.closest("nav, header, footer, aside")) continue;
      var paragraphs = box.querySelectorAll("p");
      var score = 0;
      for (var k = 0; k < paragraphs.length; k++) {
        var p = paragraphs[k];
        if (p.closest && p.closest("nav, header, footer, aside")) continue;
        score += (p.textContent || "").trim().length;
      }
      if (score >= 120 && score >= bestScore) {
        bestScore = score;
        candidate = box;
      }
    }
  }

  if (!candidate) return "empty";

  var article = document.createElement("article");
  sanitizeInto(candidate, article, 0);
  if ((article.textContent || "").trim().length < 120) {
    return "empty";
  }

  if (!article.querySelector("h1") && document.title && document.title.trim()) {
    var titleEl = document.createElement("h1");
    titleEl.textContent = document.title.trim();
    article.insertBefore(titleEl, article.firstChild);
  }

  var style = document.createElement("style");
  style.textContent = [
    "#__browser_reader_overlay {",
    "  position: fixed; inset: 0; overflow-y: auto; z-index: 2147483640;",
    "  margin: 0; padding: 0; background: #faf9f6; color: #1d1d1f;",
    "  font: 19px/1.65 Georgia, serif; -webkit-font-smoothing: antialiased;",
    "}",
    "#__browser_reader_overlay > article {",
    "  max-width: 68ch; margin: 2.5rem auto; padding: 0 1.25rem 4rem;",
    "}",
    "#__browser_reader_overlay h1, #__browser_reader_overlay h2,",
    "#__browser_reader_overlay h3, #__browser_reader_overlay h4,",
    "#__browser_reader_overlay h5, #__browser_reader_overlay h6 {",
    "  line-height: 1.25; margin: 1.5em 0 0.5em;",
    "}",
    "#__browser_reader_overlay h1 { font-size: 2rem; margin-top: 0; }",
    "#__browser_reader_overlay p, #__browser_reader_overlay ul,",
    "#__browser_reader_overlay ol, #__browser_reader_overlay blockquote,",
    "#__browser_reader_overlay pre, #__browser_reader_overlay figure,",
    "#__browser_reader_overlay table { margin: 1em 0; }",
    "#__browser_reader_overlay a { color: #1456a0; text-decoration: underline; }",
    "#__browser_reader_overlay img { max-width: 100%; height: auto; display: block; margin: 1rem auto; }",
    "#__browser_reader_overlay blockquote { border-left: 3px solid #c5c2ba; padding-left: 1rem; color: #4a4a4f; }",
    "#__browser_reader_overlay pre { background: #efede7; padding: 0.85rem 1rem; overflow-x: auto; border-radius: 4px; }",
    "#__browser_reader_overlay code { font-family: monospace; font-size: 0.9em; }",
    "#__browser_reader_overlay table { border-collapse: collapse; width: 100%; }",
    "#__browser_reader_overlay th, #__browser_reader_overlay td { border: 1px solid #d4d1c9; padding: 0.45rem 0.65rem; text-align: left; }",
    "#__browser_reader_overlay hr { border: 0; border-top: 1px solid #d4d1c9; margin: 2rem 0; }",
    "#__browser_reader_overlay figcaption { font-size: 0.85rem; color: #5c5c63; text-align: center; }",
    "@media (prefers-color-scheme: dark) {",
    "  #__browser_reader_overlay { background: #15161a; color: #e6e6eb; }",
    "  #__browser_reader_overlay a { color: #7cb4ff; }",
    "  #__browser_reader_overlay blockquote { border-left-color: #3a3d47; color: #b9bcc8; }",
    "  #__browser_reader_overlay pre { background: #1f2128; }",
    "  #__browser_reader_overlay th, #__browser_reader_overlay td { border-color: #323540; }",
    "  #__browser_reader_overlay hr { border-top-color: #323540; }",
    "  #__browser_reader_overlay figcaption { color: #a5a8b5; }",
    "}"
  ].join("\n");

  var overlay = document.createElement("div");
  overlay.id = OVERLAY_ID;
  overlay.appendChild(style);
  overlay.appendChild(article);

  document.documentElement.dataset.browserPrevOverflow =
    document.documentElement.style.overflow || "";
  document.documentElement.style.overflow = "hidden";
  (document.documentElement || document.body).appendChild(overlay);
  return "on";
})();"##;

pub fn scroll_by_js(top_expr: &str) -> String {
    format!(
        "(function() {{ var el = document.getElementById('{OVERLAY_ID}'); if (el) {{ el.scrollBy({{ top: {top_expr}, behavior: 'auto' }}); }} else {{ window.scrollBy({{ top: {top_expr}, behavior: 'auto' }}); }} }})();"
    )
}

pub fn scroll_to_js(at_bottom: bool) -> String {
    if at_bottom {
        format!(
            "(function() {{ var el = document.getElementById('{OVERLAY_ID}'); if (el) {{ el.scrollTo(0, el.scrollHeight); }} else {{ window.scrollTo(0, document.documentElement.scrollHeight); }} }})();"
        )
    } else {
        format!(
            "(function() {{ var el = document.getElementById('{OVERLAY_ID}'); if (el) {{ el.scrollTo(0, 0); }} else {{ window.scrollTo(0, 0); }} }})();"
        )
    }
}
