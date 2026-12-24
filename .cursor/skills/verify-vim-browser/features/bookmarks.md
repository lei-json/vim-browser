# Bookmarks

## Sub-features

`:bookmark` saves the active tab. Ctrl-B toggles the bookmarks sidebar.

## How to get to it (user POV)

In Normal mode type `:bookmark` and press Return. Press Ctrl-B and move from the host to a saved page with `j`. Rename it with `r`, delete it with `dd` and restore it with `u`. Use `v` for background, `t` for foreground and `yy` to copy its URL.

## Driving it with test-browser-ui

Run `python3 scripts/test-browser-ui.py` after building. Check for the exact second URL in bookmarks in the SQLite assertions. Check that cancelling a rename preserves the title and undo restores the original row after deleting the last bookmark. Verify both tab focus states, then use `p` to open the copied URL.

## Gotchas

Private tabs must refuse deletion and keep new background tabs out of saved sessions and history.
