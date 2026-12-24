# Bookmarks

## Sub-features

`:bookmark` saves the active tab.

## How to get to it (user POV)

In Normal mode type `:bookmark` and press Return.

## Driving it with test-browser-ui

Run `python3 scripts/test-browser-ui.py` after building. Check for the exact second URL in bookmarks in the SQLite assertions.

## Gotchas

Private tabs skip bookmarking.
