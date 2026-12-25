# WebKit process cache

- Each sandboxed WebKitGTK 6.0 `WebKitWebProcess` adds 6 OS processes (`2x bwrap` + `xdg-dbus-proxy` + `2x bwrap` + `WebKitWebProcess`).
- Measured on 5 live loopback tabs (`scripts/benchmark.py`): 34 procs (`300.2 MiB` PSS) drop to 16 procs (`171.2 MiB` PSS at +5s, `169.2 MiB` at +10s) after `:hibernate`, vs 10 procs (`124.2 MiB` PSS) for 1 tab.
- All 4 background tabs genuinely hibernate and issue fresh HTTP GETs when revisited. The remaining 6 processes are one warm spare `WebKitWebProcess` (`~38.5 MiB` PSS) retained by WebKitGTK's process cache across both `:hibernate` and `:tabclose` — verified across runs (different PID/slot retained: `8 24` in run 1, `4 16` in run 2) and reused immediately when opening a new tab.
- Leave WebKitGTK's process cache intact rather than calling `terminate_web_process()` on hibernate: there is no Rust-side `WebView` leak, the spare speeds up `:tabnew`, and forcibly terminating a `WebKitWebProcess` risks killing a sibling view if WebKit shares a process.
