# History

## Sub-features

Ctrl-H toggles the history sidebar. `:history clear` clears visits.

## How to get to it (user POV)

Press Ctrl-H, type `/start` and press Return. Use `j` and `o` to open the matching page. Filter for a repeatedly visited URL and use `dd` on its row. To clear visits, type `:history clear` and press Return.

## Driving it with test-browser-ui

Run `python3 scripts/test-browser-ui.py` after building. Verify that filtering opens the startup page. Verify that `dd` removes every visit for the selected URL while preserving other pages and the matching bookmark. After clearing, check for empty history and the saved bookmark in the SQLite assertions.

## Gotchas

Run after adding the bookmark.
