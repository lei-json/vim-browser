# Bookmarks

## Sub-features

`:bookmark` saves the active tab. Ctrl-B toggles the bookmarks sidebar.

## How to get to it (user POV)

In Normal mode type `:bookmark` and press Return. Press Ctrl-B, move from the host to the saved page with `j` and press Return.

## Driving it with test-browser-ui

Run `python3 scripts/test-browser-ui.py` after building. Check for the exact second URL in bookmarks in the SQLite assertions. Verify that the sidebar reopens that URL.

## Gotchas

Private tabs skip bookmarking.
