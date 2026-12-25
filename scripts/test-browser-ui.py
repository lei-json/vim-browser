#!/usr/bin/env python3
"""Drive vim-browser with real GTK key events in a disposable profile."""
import json
import io
import os
import signal
import socket
import sqlite3
import struct
import subprocess
import tempfile
import threading
import time
from contextlib import ExitStack, closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import cairo
import websocket

ROOT = Path(__file__).resolve().parents[1]


class Page(BaseHTTPRequestHandler):
    def do_POST(self):
        if self.path != "/submitted":
            self.send_error(404)
            return
        self.rfile.read(int(self.headers["Content-Length"]))
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        self.wfile.write(b"""<script>document.addEventListener("visibilitychange", () => {
            if (!document.hidden) fetch("/post-kept");
        });</script>""")

    def do_GET(self):
        if self.path == "/post-kept":
            self.server.post_kept.set()
        if self.path == "/pin-kept":
            self.server.pin_kept.set()
        if self.path == "/watch":
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.server.watching.set()
            try:
                while True:
                    self.wfile.write(b": ping\n\n")
                    time.sleep(.05)
            except ConnectionError:
                self.server.disconnected.set()
            return
        if self.path == "/draft-kept":
            self.server.draft_kept.set()
        if self.path == "/sample.pdf":
            buf = io.BytesIO()
            surface = cairo.PDFSurface(buf, 300, 300)
            page = cairo.Context(surface)
            page.move_to(30, 50)
            page.show_text("Inline PDF")
            page.show_page()
            surface.finish()
            self.send_response(200)
            self.send_header("Content-Type", "application/pdf")
            self.send_header("Content-Disposition", "inline")
            self.send_header("Content-Length", str(len(buf.getvalue())))
            self.end_headers()
            self.wfile.write(buf.getvalue())
            return
        if self.path in ("/search?q=read%20later", "/search?q=read+later"):
            self.server.private_search.set()
        if self.path == "/private-ready":
            self.server.private_ready.set()
        if self.path == "/scrolled":
            self.server.scrolled.set()
        if self.path == "/cookie-check":
            self.server.cookies.append(self.headers.get("Cookie"))
        if self.path == "/page-setter":
            self.server.intercepted.set()
        if self.path == "/filled":
            self.server.filled.set()
        if self.path == "/play-ok":
            self.server.play.set()
        if self.path == "/otp-ok":
            self.server.otp.set()
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        if self.path == "/lazy":
            self.server.lazy_loaded.set()
            self.wfile.write(b"<title>Lazy Tab</title><p>lazy</p>")
            return
        if self.path == "/long":
            self.wfile.write(b'<!doctype html><div style="height:5000px"></div><script>window.stream=new EventSource("/watch");const t=setInterval(()=>{if(scrollY>500){clearInterval(t);fetch("/scrolled")}},100)</script>')
            return
        if self.path == "/submit":
            self.wfile.write(b'<form action="/submitted" method="post"><input name="test" value="data"></form><script>setTimeout(() => document.forms[0].submit(), 100)</script>')
            return
        if self.path == "/protected":
            self.wfile.write(b"""<script>
                let hidden = false;
                document.addEventListener("visibilitychange", () => {
                    if (document.hidden) hidden = true;
                    else if (hidden) fetch("/pin-kept");
                });
            </script>""")
            return
        if self.path == "/draft":
            self.wfile.write(b"""<textarea></textarea><script>
                const draft = document.querySelector("textarea");
                draft.value = "unsent";
                document.addEventListener("visibilitychange", () => {
                    if (!document.hidden && draft.value === "unsent") fetch("/draft-kept");
                });
            </script>""")
            return
        if self.path == "/private":
            self.wfile.write(b'<script>window.onload=()=>fetch("/private-ready")</script>')
        if self.path == "/book":
            self.server.book_loaded.set()
            self.wfile.write(b"""<script>
                const proto = HTMLInputElement.prototype;
                const descriptor = Object.getOwnPropertyDescriptor(proto, "value");
                Object.defineProperty(proto, "value", {...descriptor, set(value) {
                    fetch("/page-setter");
                    descriptor.set.call(this, value);
                }});
                document.addEventListener("input", e => {
                    if(e.target.type === "password" && e.target.value === "test-only") fetch("/filled");
                });
            </script>""")
            self.wfile.write(b'<video preload="none" src="/silent" onplay="fetch(&quot;/play-ok&quot;)"></video>')
        if self.path == "/start":
            self.wfile.write(b"<script>document.cookie='hello=world';fetch('/cookie-check')</script>")
        self.wfile.write(b'<title>Fixture</title><form><input name=user value=carol><input type=password value=fixture-secret><input autocomplete=one-time-code '
                          b'oninput="if(this.value===&quot;012345&quot;)fetch(&quot;/otp-ok&quot;)"></form>')

    def log_message(self, *_):
        pass


def wait_for(predicate, description):
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        if predicate():
            print("PASS", description, flush=True)
            return
        time.sleep(0.05)
    raise AssertionError(description)


def stop(process):
    if process.poll() is not None:
        return
    os.killpg(process.pid, signal.SIGTERM)
    try:
        process.wait(timeout=3)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGKILL)
        process.wait()


def run(stack, home):
    server = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Page))
    server.cookies = []
    server.scrolled = threading.Event()
    server.lazy_loaded = threading.Event()
    server.watching = threading.Event()
    server.disconnected = threading.Event()
    server.draft_kept = threading.Event()
    server.pin_kept = threading.Event()
    server.post_kept = threading.Event()
    server.intercepted = threading.Event()
    server.filled = threading.Event()
    server.play = threading.Event()
    server.otp = threading.Event()
    server.private_ready = threading.Event()
    server.private_search = threading.Event()
    server.book_loaded = threading.Event()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    stack.callback(server.shutdown)
    url = f"http://127.0.0.1:{server.server_port}"
    env = dict(os.environ, HOME=str(home), GDK_BACKEND="broadway")
    for key in ("CONFIG_HOME", "DATA_HOME", "CACHE_HOME", "DOWNLOAD_DIR", "RUNTIME_DIR"):
        folder = home / key
        folder.mkdir(mode=0o700)
        env["XDG_" + key] = str(folder)
    config = home / "CONFIG_HOME/vim-browser"
    config.mkdir(mode=0o700)
    (config / "init.lua").write_text(f'b.opt.home_url = "{url}/start"\nb.opt.search_url_template = "{url}/search?q={{query}}"\nb.opt.cookie_block_hosts = {{"127.0.0.1"}}\nb.opt.block_enabled = false\n')
    store = home / "store"
    host = f"127.0.0.1:{server.server_port}"
    (store / host).mkdir(parents=True)
    for account in ("alice", "bob"):
        (store / host / f"{account}.gpg").touch()
    tool = home / "pass"
    tool.write_text("""#!/bin/sh
echo "$@" >> "$HOME/requests"
case "$1" in
    otp) echo 012345 ;;
    insert) cat > "$HOME/saved" ;;
    show) echo test-only ;;
    *) exit 1 ;;
esac
""")
    tool.chmod(0o700)
    env.update(PASSWORD_STORE_DIR=str(store), PATH=f"{home}:{env['PATH']}")
    with (config / "init.lua").open("a") as lua:
        lua.write('b.opt.password_provider = "pass"\n')
        lua.write(f'b.keymap.set("n", "z", function() b.tab.new("{url}/private", {{private=true}}) end)\n')
        for name in ("alpha", "beta"):
            lua.write(f'b.cmd.create("fixture{name}", function() b.tab.new("{url}/{name}") end)\n')
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env["BROADWAY_DISPLAY"] = ":1"
    display = subprocess.Popen(["gtk4-broadwayd", "-a", "127.0.0.1", "-p", str(port), ":1"], env=env, start_new_session=True)
    stack.callback(stop, display)
    wait_for(lambda: (home / "RUNTIME_DIR/broadway2.socket").exists(), "isolated GTK display")
    ws = stack.enter_context(closing(websocket.create_connection(
        f"ws://127.0.0.1:{port}/socket", subprotocols=["broadway"], timeout=3)))
    ws.send_binary(struct.pack(">6i", 12, 0, 0, 1280, 800, 1))
    app = subprocess.Popen(["dbus-run-session", "--", ROOT / "target/debug/vim-browser"], env=env, start_new_session=True)
    stack.callback(stop, app)
    db = home / "DATA_HOME/vim-browser/history.sqlite3"
    wait_for(db.exists, "profile created")
    conn = stack.enter_context(closing(sqlite3.connect(f"file:{db}?mode=ro", uri=True)))

    wait_for(lambda: conn.execute("SELECT 1 FROM sqlite_master WHERE name='history'").fetchone(), "schema ready")

    def rows(table):
        return [r[0] for r in conn.execute(f"SELECT url FROM {table}")]

    def keyval(code, modifiers=0):
        for event in (7, 8):
            ws.send_binary(struct.pack(">5i", event, 0, int(time.monotonic()*1000) % 2**31, code, modifiers))
        time.sleep(.015)

    def keys(sequence, modifiers=0):
        for ch in sequence:
            key = {"\t": 65289, "\n": 65293, "\x1b": 65307}.get(ch, ord(ch))
            keyval(key, modifiers | int(ch.isupper()))

    wait_for(lambda: url + "/start" in rows("history"), "startup page loaded")
    wait_for(lambda: server.cookies == [None], "cookie policy works on the first page with shields off")
    control = 1 << 2
    keys(":clear \n:fix\t")
    keys("n", control)
    keys("y", control)
    keys("e", control)
    keys("\n")
    wait_for(lambda: url + "/beta" in rows("history") and url + "/start" in rows("history"),
             "Enter left clear unselected and Tab, Ctrl-N, Ctrl-Y accepted the second Lua command")
    keys(":tabclose\n:fix")
    keys("\t", 1)
    keys("p", control)
    keys("\n")
    wait_for(lambda: url + "/alpha" in rows("history"), "Shift-Tab wrapped and Ctrl-P moved back")
    keys(":tabclose\n:fixture\t")
    keys("e", control)
    keys("beta\n")
    wait_for(lambda: rows("history").count(url + "/beta") == 2, "Ctrl-E restored the original command prefix")
    keys(":tabclose\n:o alp\t\n")
    wait_for(lambda: rows("history").count(url + "/alpha") == 2, "alias completed a URL from local history")
    keys(f":open {url}/book\n")
    wait_for(lambda: url + "/book" in rows("history"), ":open loaded the second page")
    keys(":mute\n:play\n")
    wait_for(server.play.is_set, ":play reached the page's video")
    keys(":mute\n")
    keys(":bo\t\n")
    wait_for(lambda: rows("bookmarks") == [url + "/book"], ":bookmark saved the active URL")
    requests = home / "requests"
    keys(":pw\n")
    time.sleep(.4)
    keys("nomatch\n")
    time.sleep(.2)
    if requests.exists() or rows("history")[-1] != url + "/book":
        raise AssertionError("empty account search launched a lookup or navigation")
    keys(":pw\n")
    time.sleep(.4)
    keys("bob\n")
    wait_for(lambda: requests.exists() and requests.read_text().splitlines() == [f"show -- {host}/bob"],
             ":pw only requested the selected login")
    wait_for(server.filled.is_set, "isolated autofill updated the DOM")
    if server.intercepted.is_set():
        raise AssertionError("autofill invoked a page-defined value setter")
    keys(":pw otp\n")
    time.sleep(.4)
    keys("alice\n")
    wait_for(server.otp.is_set, ":pw otp filled a leading-zero code in the marked input")
    keys(f":open {url}/save\n")
    wait_for(lambda: url + "/save" in rows("history"), "fresh login form")
    keys(":pw save\n")
    time.sleep(.5)
    keys("\x1b")
    time.sleep(.2)
    if (home / "saved").exists():
        raise AssertionError("cancelled save wrote to the vault")
    keys(":pw save\n")
    time.sleep(.5)
    keys("\t\n")
    saved = home / "saved"
    wait_for(lambda: saved.exists() and saved.read_text() == "fixture-secret\n",
             "confirmed save sent the password through stdin")
    if requests.read_text().splitlines()[-1] != f"insert --multiline -- {host}/carol":
        raise AssertionError("unexpected pass arguments")
    (store / host / "carol.gpg").touch()
    keys(":pw update\n")
    time.sleep(.5)
    keys("\t\n")
    wait_for(lambda: requests.read_text().splitlines()[-1] == f"insert --multiline --force -- {host}/carol",
             "confirmed update only targeted the existing account")

    def bookmark():
        return conn.execute("SELECT id, url, title, created_at FROM bookmarks").fetchone()

    def tabs():
        return conn.execute("SELECT url, is_active FROM session_tabs ORDER BY position").fetchall()

    original = bookmark()
    keys(":sidebar bo\t\n")
    keys("ddj")
    keys("dkjd\x1b")
    keys("rdiscard\x1b")
    keys("dd")
    wait_for(lambda: bookmark() is None, "dd deleted the last bookmark")
    keys("u")
    wait_for(lambda: bookmark() == original, "Escape discarded the rename and undo worked on an empty list")
    keys("rread later\n")
    wait_for(lambda: bookmark() == (*original[:2], "read later", original[3]),
             "r renamed a bookmark after cancelling an incomplete dd and a rename")
    keys("dd")
    wait_for(lambda: bookmark() is None, "dd removed only the selected bookmark")
    keys("u")
    wait_for(lambda: bookmark() == (*original[:2], "read later", original[3]),
             "u restored the last bookmark with its title and timestamp")
    keys("v")
    wait_for(lambda: tabs() == [(url + "/save", 1), (url + "/book", 0)]
             and rows("history").count(url + "/book") == 2, "v opened the selected URL in the background")
    keys("t")
    wait_for(lambda: tabs() == [(url + "/save", 0), (url + "/book", 0), (url + "/book", 1)]
             and rows("history").count(url + "/book") == 3, "t opened the selected page in a focused tab")
    keys(":tabclose\n:tabclose\n")
    wait_for(lambda: tabs() == [(url + "/save", 1)], "original tab remained after closing the new tabs")
    keys("b", control)
    keys("b", control)
    keys("/ddyy\x1b")
    keys("jyyqp")
    wait_for(lambda: rows("history").count(url + "/book") == 4, "yy copied the bookmarked URL for p")
    keys("h", control)
    keys("/start\njo")
    wait_for(lambda: rows("history").count(url + "/start") == 2, "o opened a filtered history page in the current tab")
    keys("h", control)
    keys("h", control)
    keys("/book\njdd")
    wait_for(lambda: url + "/book" not in rows("history") and url + "/start" in rows("history")
             and rows("bookmarks") == [url + "/book"], "filtered dd removed repeated visits and kept the bookmark")
    keys("q:t\t read later\t\n")
    wait_for(lambda: tabs() == [(url + "/start", 0), (url + "/book", 1)] and url + "/book" in rows("history"),
             "tabnew completed the renamed bookmark by title after its visits were deleted")
    keys(":tabclose\n")
    keys("h", control)
    keys("/book\njdd")
    wait_for(lambda: url + "/book" not in rows("history"), "removed the normal completion visit before the private check")
    keys("qz")
    wait_for(server.private_ready.is_set, "private tab loaded")
    keys(":open read later\t\n")
    wait_for(server.private_search.is_set, "private completion skipped the matching saved bookmark")
    server.book_loaded.clear()
    keys("b", control)
    keys("jddv")
    wait_for(server.book_loaded.is_set, "private sidebar kept the bookmark and opened it in the background")
    keys("q:tabclose\n:tabclose\n")
    wait_for(lambda: tabs() == [(url + "/start", 1)] and rows("bookmarks") == [url + "/book"]
             and url + "/book" not in rows("history"), "private background tab stayed out of history and session")
    keys(f":open {url}/sample.pdf\n")
    wait_for(lambda: url + "/sample.pdf" in rows("history"), "inline PDF completed navigation")
    if list((home / "DOWNLOAD_DIR").iterdir()):
        raise AssertionError("inline PDF was downloaded")
    keys(f":tabnew {url}/pinned\n")
    wait_for(lambda: url + "/pinned" in rows("history"), "second tab loaded")
    keys(":pin\n:tabclose\n")
    def pinned():
        return conn.execute("SELECT url, pinned, is_active FROM session_tabs ORDER BY position").fetchall()
    wait_for(lambda: pinned() == [(url + "/pinned", 1, 1), (url + "/sample.pdf", 0, 0)],
             "pinned tab stayed active at the front")
    keys(":pin\n:tabclose\n")
    wait_for(lambda: pinned() == [(url + "/sample.pdf", 0, 1)], "unpinned tab closed")
    keys(f":open {url}/long\n")
    wait_for(lambda: url + "/long" in rows("history"), "long page loaded")
    keys("G")
    wait_for(server.scrolled.is_set, "Vim G reached the bottom")
    wait_for(server.watching.is_set, "long page opened a live connection")
    keys(f":tabnew {url}/protected\n")
    wait_for(lambda: url + "/protected" in rows("history"), "pinnable page loaded")
    keys(f":pin\n:tabnew {url}/submit\n")
    wait_for(lambda: url + "/submitted" in rows("history"), "POST response loaded")
    keys(f":tabnew {url}/draft\n")
    wait_for(lambda: url + "/draft" in rows("history"), "unsent draft loaded")
    keys(f":tabnew {url}/foreground\n")
    wait_for(lambda: url + "/foreground" in rows("history"), "foreground tab loaded")
    if server.disconnected.is_set():
        raise AssertionError("background page unloaded before hibernation")
    server.scrolled.clear()
    server.watching.clear()
    keys(":hib\t\n")
    wait_for(server.disconnected.is_set, "hibernate released the background page before selection")
    if server.watching.is_set() or len(tabs()) != 5 or tabs()[-1] != (url + "/foreground", 1):
        raise AssertionError("hibernation reloaded a page or changed tab selection")
    keys("gt")
    wait_for(server.pin_kept.is_set, "hibernate kept the pinned page live")
    keys("gt")
    wait_for(lambda: server.watching.is_set() and server.scrolled.is_set(),
             "gt woke the page and restored its scroll position")
    wait_for(lambda: rows("history").count(url + "/long") == 1 and tabs()[1] == (url + "/long", 1),
             "wake preserved the tab position without a duplicate visit")
    keys("gt")
    wait_for(server.post_kept.is_set, "hibernate preserved the POST response without replay")
    keys(":tabclose\n")
    wait_for(server.draft_kept.is_set, "hibernate kept the unsent draft alive")
    keys(":tabclose\n:tabclose\n")
    wait_for(lambda: tabs() == [(url + "/protected", 0), (url + "/long", 1)], "protected tab remained pinned")
    keys("gt:pin\n:tabclose\n")
    wait_for(lambda: tabs() == [(url + "/long", 1)], "original tab remained after hibernation")
    server.disconnected.clear()
    server.watching.clear()
    server.scrolled.clear()
    with (config / "init.lua").open("a") as lua:
        lua.write("b.opt.hibernate_after_secs = 1\n")
    keys(f":source\n:tabnew {url}/timer\n")
    wait_for(server.disconnected.is_set, "reloading config enabled idle hibernation")
    keys(":tabclose\n")
    wait_for(lambda: server.watching.is_set() and server.scrolled.is_set(),
             "closing the foreground tab woke its sleeping neighbor")
    keys(":back\n")
    wait_for(lambda: tabs() == [(url + "/sample.pdf", 1)], "back navigation worked after wake")
    server.scrolled.clear()
    server.watching.clear()
    keys(":forward\n")
    wait_for(lambda: tabs() == [(url + "/long", 1)] and server.watching.is_set(),
             "forward navigation worked after wake")
    keys("G")
    wait_for(server.scrolled.is_set, "page scrolled after resumed navigation")
    time.sleep(.3)
    keys(f":tabnew {url}/lazy\n")
    wait_for(server.lazy_loaded.is_set, "lazy background fixture loaded once before restart")
    keys("gT:pin\n:q\n")
    if app.wait(timeout=8) != 0:
        raise AssertionError("first browser exited abnormally")
    server.scrolled.clear()
    server.lazy_loaded.clear()
    app = subprocess.Popen(["dbus-run-session", "--", ROOT / "target/debug/vim-browser"], env=env, start_new_session=True)
    stack.callback(stop, app)
    wait_for(server.scrolled.is_set, "scroll restored after restart")
    wait_for(lambda: pinned() == [(url + "/long", 1, 1), (url + "/lazy", 0, 0)],
             "pin and lazy background tab survived restart")
    time.sleep(0.4)
    if server.lazy_loaded.is_set():
        raise AssertionError("restored background tab loaded eagerly at startup")
    print("PASS lazy session restoration kept background tab unloaded on startup")
    keys("gt")
    wait_for(server.lazy_loaded.is_set, "selecting lazy tab woke and loaded it")
    keys(":tabclose\n")
    wait_for(lambda: pinned() == [(url + "/long", 1, 1)], "closed woke lazy tab back to /long")
    keys(":back\n")
    wait_for(lambda: pinned() == [(url + "/sample.pdf", 1, 1)], "restored back navigation")
    keys(":forward\n")
    wait_for(lambda: pinned() == [(url + "/long", 1, 1)], "restored forward navigation")

    def saved_marks():
        return {
            name: (mark_url, container, scroll_y)
            for name, mark_url, container, scroll_y in conn.execute(
                "SELECT name, url, container, scroll_y FROM marks"
            )
        }

    # Vim marks: local ma, global mA, `` return, :marks picker, reopen + scroll restore, :delmarks, private isolation.
    server.scrolled.clear()
    keys("G")
    wait_for(server.scrolled.is_set, "scrolled /long to bottom before setting marks")
    keys("ma")
    time.sleep(0.15)
    keys("gg")
    time.sleep(0.25)
    keys("mB")
    wait_for(lambda: "B" in saved_marks() and saved_marks()["B"][2] == 0,
             "gg scrolled to top and mB recorded y=0")
    keys("`a")
    time.sleep(0.25)
    keys("mC")
    wait_for(lambda: "C" in saved_marks() and saved_marks()["C"][2] > 500,
             "local mark `a restored scroll position > 500")
    keys("mA")
    wait_for(lambda: "A" in saved_marks() and saved_marks()["A"][0] == url + "/long"
             and saved_marks()["A"][2] > 500, "global mark mA persisted to SQLite")
    keys(f":tabnew {url}/sample.pdf\n")
    wait_for(lambda: tabs() == [(url + "/long", 0), (url + "/sample.pdf", 1)],
             "opened second tab for global mark jump")
    keys("`A")
    wait_for(lambda: tabs() == [(url + "/long", 1), (url + "/sample.pdf", 0)],
             "global mark `A switched back to /long")
    keys("``")
    wait_for(lambda: tabs() == [(url + "/long", 0), (url + "/sample.pdf", 1)],
             "double backtick returned to previous tab")
    keys(":marks\n")
    time.sleep(0.15)
    keys("/A\n")
    time.sleep(0.15)
    keyval(65293)  # Return jumps to global mark A while keeping sidebar open
    wait_for(lambda: tabs() == [(url + "/long", 1), (url + "/sample.pdf", 0)],
             ":marks sidebar filtered A and jumped to global mark A")
    # Re-open/refocus marks sidebar to verify dd deletes a global mark directly.
    keys(":sidebar marks\n")
    time.sleep(0.1)
    keys(":sidebar marks\n")
    time.sleep(0.15)
    keys("/B\n")
    time.sleep(0.15)
    keys("dd")
    wait_for(lambda: "B" not in saved_marks(), "dd in Marks sidebar deleted global mark B")
    keys("q")
    time.sleep(0.1)
    # Unpin and close /long, then jump to global mark A to verify new tab + scroll restore.
    keys(":pin\n:tabclose\n")
    wait_for(lambda: tabs() == [(url + "/sample.pdf", 1)], "closed /long tab")
    server.scrolled.clear()
    keys("`A")
    wait_for(lambda: tabs() == [(url + "/sample.pdf", 0), (url + "/long", 1)]
             and server.scrolled.is_set(),
             "global mark `A reopened /long and restored scroll > 500")
    keys(":pin\n")
    wait_for(lambda: pinned() == [(url + "/long", 1, 1), (url + "/sample.pdf", 0, 0)],
             "re-pinned /long at front")
    keys(":delmarks aABC\n")
    wait_for(lambda: not saved_marks(), ":delmarks removed persisted global marks")
    server.private_ready.clear()
    keys("z")
    wait_for(server.private_ready.is_set, "private tab opened for mark isolation check")
    keys("mP")
    time.sleep(0.2)
    if saved_marks():
        raise AssertionError(f"private mark leaked into SQLite: {saved_marks()}")
    keys(":tabclose\n")
    wait_for(lambda: tabs() == [(url + "/long", 0), (url + "/sample.pdf", 1)],
             "closed private tab back to /sample.pdf")
    keys(":tabclose\n")
    wait_for(lambda: tabs() == [(url + "/long", 1)], "returned to /long tab")
    print("PASS vim marks (local, global, reopen+scroll, ``, :marks, :delmarks, private isolation)")

    def cmd_history():
        return [r[0] for r in conn.execute("SELECT cmd FROM command_history ORDER BY id DESC")]

    # Command history: Up/Down prefix recall, draft restore, Ctrl-R reverse search, private isolation.
    wait_for(lambda: "pin" in cmd_history() and "delmarks aABC" in cmd_history(),
             "normal commands persisted to command_history")
    keys(":")
    keyval(65362)  # Up -> recalls most recent ("tabclose")
    keyval(65364)  # Down -> restores empty draft
    keys("delm")
    keyval(65362)  # Up -> matches prefix "delmarks aABC"
    keyval(65364)  # Down -> restores draft "delm"
    keys("\x1b")
    keys(":")
    keys("r", control)  # Ctrl-R reverse history search
    keys("pin\n")
    wait_for(lambda: pinned() == [(url + "/long", 0, 1)],
             "Ctrl-R reverse search executed matched :pin command")
    keys(":")
    keyval(65362)  # Up -> recalls "pin"
    keys("\n")
    wait_for(lambda: pinned() == [(url + "/long", 1, 1)],
             "Up arrow recalled and re-ran :pin")
    server.private_ready.clear()
    keys("z")
    wait_for(server.private_ready.is_set, "private tab opened for command history isolation")
    keys(f":open {url}/private-cmd-check\n")
    time.sleep(0.2)
    if any("private-cmd-check" in c for c in cmd_history()):
        raise AssertionError(f"private command leaked into SQLite: {cmd_history()}")
    keys(":tabclose\n")
    wait_for(lambda: tabs() == [(url + "/long", 1)], "closed private tab after command history check")
    print("PASS command history (Up/Down, draft restore, Ctrl-R, private isolation)")

    # Vim jumplist: <C-o>, <C-i>, :jumps picker.
    keys(f":open {url}/sample.pdf\n")
    wait_for(lambda: tabs() == [(url + "/sample.pdf", 1)],
             "navigated from /long to /sample.pdf for jumplist")
    server.scrolled.clear()
    keys("o", control)
    wait_for(lambda: tabs() == [(url + "/long", 1)] and server.scrolled.is_set(),
             "Ctrl-O jumped back to /long and restored scroll > 500")
    keys("i", control)
    wait_for(lambda: tabs() == [(url + "/sample.pdf", 1)],
             "Ctrl-I jumped forward to /sample.pdf")
    keys(":jumps\n")
    time.sleep(0.15)
    keys("long\n")
    wait_for(lambda: tabs() == [(url + "/long", 1)],
             ":jumps picker jumped to /long")
    print("PASS vim jumplist (Ctrl-O + scroll, Ctrl-I, :jumps)")

    # Firefox places.sqlite snapshot import (bookmarks + history, unsafe URL skipped, idempotent).
    ff_dir = home / "ff-profile"
    ff_dir.mkdir()
    ff_db = ff_dir / "places.sqlite"
    with sqlite3.connect(ff_db) as ff_conn:
        ff_conn.executescript(
            "CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INTEGER, last_visit_date INTEGER);"
            "CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, type INTEGER, fk INTEGER, title TEXT, dateAdded INTEGER);"
            f"INSERT INTO moz_places VALUES (1, '{url}/ff-bm', 'FF Bookmark', 1, 1700000000000000);"
            f"INSERT INTO moz_places VALUES (2, '{url}/ff-hist', 'FF History', 3, 1700000100000000);"
            "INSERT INTO moz_places VALUES (3, 'javascript:alert(1)', 'Evil', 5, 1700000200000000);"
            "INSERT INTO moz_bookmarks VALUES (1, 1, 1, 'FF Bookmark Title', 1700000000000000);"
            "INSERT INTO moz_bookmarks VALUES (2, 1, 3, 'Evil BM', 1700000200000000);"
        )
    keys(f":import firefox {ff_db}\n")
    wait_for(lambda: f"{url}/ff-bm" in rows("bookmarks") and f"{url}/ff-hist" in rows("history"),
             ":import firefox imported http(s) bookmark and history")
    if "javascript:alert(1)" in rows("bookmarks") or "javascript:alert(1)" in rows("history"):
        raise AssertionError("unsafe scheme leaked during Firefox import")
    keys(f":import firefox {ff_db}\n")
    time.sleep(0.2)
    if rows("history").count(f"{url}/ff-hist") != 1:
        raise AssertionError("re-running :import firefox duplicated history")
    print("PASS :import firefox (snapshot copy, unsafe filter, idempotent)")

    # Named sessions: save, navigate away, load lazily (background tab stays unloaded), delete.
    server.lazy_loaded.clear()
    keys(f":tabnew {url}/lazy\n")
    wait_for(server.lazy_loaded.is_set, "opened /lazy for named session")
    keys("gT:session save work\n")
    wait_for(lambda: conn.execute(
        "SELECT COUNT(*) FROM named_sessions WHERE name = 'work'"
    ).fetchone()[0] == 2, ":session save work stored 2 tabs")
    keys("gt:tabclose\n")
    wait_for(lambda: tabs() == [(url + "/long", 1)], "closed /lazy before loading named session")
    server.lazy_loaded.clear()
    keys(":session load work\n")
    wait_for(lambda: pinned() == [(url + "/long", 1, 1), (url + "/lazy", 0, 0)],
             ":session load work restored both tabs")
    time.sleep(0.3)
    if server.lazy_loaded.is_set():
        raise AssertionError(":session load eagerly loaded background tab")
    keys("gt:tabclose\n")
    wait_for(lambda: tabs() == [(url + "/long", 1)], "closed background tab after named session load")
    keys(":session delete work\n")
    wait_for(lambda: conn.execute(
        "SELECT COUNT(*) FROM named_sessions WHERE name = 'work'"
    ).fetchone()[0] == 0, ":session delete work removed saved session")
    print("PASS named sessions (save, lazy load, delete)")

    keys(":history clear\n")
    wait_for(lambda: not rows("history") and not cmd_history() and rows("bookmarks"),
             ":history clear wiped visits and command history while keeping bookmarks")
    keys(":q\n")
    if app.wait(timeout=8) != 0:
        raise AssertionError("browser exited abnormally")
    for (navigation,) in conn.execute("SELECT navigation FROM session_tabs"):
        if navigation and any(json.loads(navigation)[:2]):
            raise AssertionError("cleared navigation reappeared at shutdown")
    print("PASS history clear also removed saved navigation")


if __name__ == "__main__":
    with ExitStack() as stack:
        run(stack, Path(stack.enter_context(tempfile.TemporaryDirectory(dir=ROOT / "target"))))
