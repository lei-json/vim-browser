# Navigation

## Sub-features

`:open` loads a URL. `:pin` protects a tab from closing. `:back` and `:forward` use saved navigation after restart.

## How to get to it (user POV)

In Normal mode type `:open <url>` and press Return. Type `:bo` and press Tab to preview `bookmark`. Ctrl-N moves to `bookmarks`. Ctrl-E restores `bo`. Press Escape to cancel.

## Driving it with test-browser-ui

Run `python3 scripts/test-browser-ui.py` after building. Check for a second URL in history in the SQLite assertions. The driver also checks the cookie request, play event, inline PDF, tab order, scroll after restart and restored navigation.

The driver registers two Lua commands to check forward and reverse cycling, acceptance and cancellation. It checks that Enter on `:clear ` preserves the first visit. After deleting all visits to a bookmarked page, the same title must open the bookmark in a normal tab and issue a search in a private tab.

For `:hibernate`, the long page opens an event stream on the fixture server. The stream must disconnect before selection. After `gt`, it reconnects and reports the restored scroll position without adding a second visit. The driver also checks the pinned page, POST response and draft, then reloads the idle timeout and closes the foreground tab to wake its neighbor.

## Gotchas

Use the dynamically allocated loopback port.
