# History

## Sub-features

`:history clear` clears visits.

## How to get to it (user POV)

In Normal mode type `:history clear` and press Return.

## Driving it with test-browser-ui

Run `python3 scripts/test-browser-ui.py` after building. Check for empty history and the saved bookmark in the SQLite assertions.

## Gotchas

Run after adding the bookmark.
