---
name: verify-vim-browser
description: Drive real Vim commands in the GTK browser and check their effects in a disposable profile.
---

## Launch

Run `cargo build --workspace` at the repository root. The driver starts GTK Broadway, a loopback fixture, and the debug binary on a private D-Bus session. It waits for the fixture URL in the temporary history database.

## Doctor

Run `pkg-config --modversion webkitgtk-6.0 && which gtk4-broadwayd dbus-run-session && python3 -c 'import cairo, websocket' && test -x target/debug/vim-browser`. The Python dependency is websocket-client plus Pycairo.

## Drive

Run `python3 scripts/test-browser-ui.py >target/ui.log 2>target/ui.stderr`. Inspect the exit status and `target/ui.log`. The script sends GTK key presses and releases, including Return after each command. See [features](features/README.md).

## Evidence

Require every PASS line and a clean exit. Check the selected URL and database effects for each command. For isolated DOM checks also run `cargo build --release --workspace && python3 scripts/test-webkit-security.py`.

To test dictionary activation, run `cargo test -p browser-app spellcheck_activates_a_dictionary -- --ignored` on a GTK display with an Enchant dictionary for the current locale. This checks that WebKit loaded a dictionary and can turn spellchecking off again.

## Cleanup

The driver sends `:q`. Its exit stack stops its own processes, closes sockets and removes the temporary home under target, even after a failed assertion. The two log files remain.
