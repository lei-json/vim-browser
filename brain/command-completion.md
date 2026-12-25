# Command completion

Keep built-in names, aliases and help text in `builtin_commands!` in `crates/core/src/command.rs`. Both parsing and completion use this catalog. Exact aliases take precedence because alphabetical order would turn `:t<Tab>` into `:tabclose`.

GTK emits `changed` during programmatic entry writes. A preview must retain the typed prefix and candidate list so Ctrl-E can restore the prefix. The keyboard driver checks this with two Lua commands. It also checks the same bookmark title in normal and private tabs. See [[sidebar-navigation]] for GTK entry focus.
