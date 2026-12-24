# Navigation

## Sub-features

`:open` loads a URL. `:pin` protects a tab from closing. `:back` and `:forward` use saved navigation after restart.

## How to get to it (user POV)

In Normal mode type `:open <url>` and press Return.

## Driving it with test-browser-ui

Run `python3 scripts/test-browser-ui.py` after building. Check for a second URL in history in the SQLite assertions. The driver also checks the cookie request, play event, inline PDF, tab order, scroll after restart and restored navigation.

## Gotchas

Use the dynamically allocated loopback port.
