# Bookmarks

## Sub-features

`:bookmark` saves the active tab. `:bookmarkbar` toggles the bar. `:library` opens the standalone library.

## How to get to it (user POV)

In Normal mode type `:bookmark` and press Return. Use `o` on the bookmark bar. In the library, use `h` then `/` to search history.

## Driving it with test-browser-ui

Run `python3 scripts/test-browser-ui.py` after building. Check for the exact second URL in bookmarks in the SQLite assertions. Verify that the bar reopens that URL and the library opens the filtered startup page.

## Gotchas

Private tabs skip bookmarking.
