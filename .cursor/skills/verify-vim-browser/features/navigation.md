# Navigation

## Sub-features

`:open` loads a URL.

## How to get to it (user POV)

In Normal mode type `:open <url>` and press Return.

## Driving it with test-browser-ui

Run `python3 scripts/test-browser-ui.py` after building. Check for a second URL in history in the SQLite assertions.

## Gotchas

Use the dynamically allocated loopback port.
