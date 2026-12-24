# Sidebar navigation

Use one searchable sidebar for bookmarks, history, downloads and password actions. The user prefers direct bindings over duplicate navigation surfaces. Keep the combined picker for searching across sources and switching tabs.

Ctrl-B, Ctrl-Shift-B and Ctrl-Shift-O share one bookmarks action and one shortcut help row. Ctrl-H opens history. The GTK driver checks both workflows.

GTK4 can put focus on the text child of an Entry. Use the window focus widget and check the entry and its descendants. In the GTK driver, type `/ddyy`, press Escape, select a bookmark and use `yy` followed by `q` and `p`. If focus leaked to the page, the browser pastes the active tab URL instead of the bookmark.
