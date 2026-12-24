# WebKit script worlds

The Rust WebKit binding takes the world name before the source URI in `evaluate_javascript`. Both parameters are optional strings. Swapping them compiles and runs code in the page world.

Use `eval_isolated_js` for browser scripts. The GTK fixture in `scripts/test-browser-ui.py` installs a page-defined input setter. Autofill must update the input without calling that setter. Direct WebKit probes alone bypass the Rust helper and cannot catch swapped arguments.
