#!/usr/bin/env python3
"""Reproducible loopback startup and memory benchmark for vim-browser (and Firefox if installed).

Runs entirely in disposable temp profiles under target/ with a local HTTP server
so user profiles and external networks are never touched.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import signal
import struct
import subprocess
import tempfile
import threading
import time
import urllib.request
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import websocket

ROOT = Path(__file__).resolve().parent.parent
RELEASE_BIN = ROOT / "target" / "release" / "vim-browser"
CTRL = 1 << 2


def process_tree_pids(root_pid: int) -> list[int]:
    children: dict[int, list[int]] = {}
    proc = Path("/proc")
    for entry in proc.iterdir():
        if not entry.name.isdigit():
            continue
        try:
            stat = (entry / "stat").read_text()
            rparen = stat.rfind(")")
            ppid = int(stat[rparen + 2 :].split()[1])
            children.setdefault(ppid, []).append(int(entry.name))
        except OSError:
            continue
    out = []
    stack = [root_pid]
    seen = set()
    while stack:
        pid = stack.pop()
        if pid in seen:
            continue
        seen.add(pid)
        out.append(pid)
        stack.extend(children.get(pid, []))
    return out


def tree_memory_mib(root_pid: int) -> dict[str, float]:
    rss_kb = 0
    pss_kb = 0
    pss_ok = True
    pids = process_tree_pids(root_pid)
    for pid in pids:
        try:
            for line in Path(f"/proc/{pid}/status").read_text().splitlines():
                if line.startswith("VmRSS:"):
                    rss_kb += int(line.split()[1])
                    break
        except OSError:
            continue
        try:
            found_pss = False
            for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
                if line.startswith("Pss:"):
                    pss_kb += int(line.split()[1])
                    found_pss = True
                    break
            if not found_pss:
                pss_ok = False
        except OSError:
            pss_ok = False
    return {
        "procs": len(pids),
        "rss_mib": round(rss_kb / 1024.0, 1),
        "pss_mib": round(pss_kb / 1024.0, 1) if pss_ok else -1.0,
    }


def make_handler(hits: dict[str, list[float]], lock: threading.Lock):
    class BenchHandler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            return

        def do_GET(self):
            now = time.monotonic()
            with lock:
                hits.setdefault(self.path, []).append(now)
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            # Realistic lightweight DOM with inline CSS and a small script (no external requests).
            body = (
                f"<!doctype html><title>Bench {self.path}</title>"
                "<style>body{font-family:sans-serif;max-width:720px;margin:2rem auto}</style>"
                f"<h1>Benchmark page {self.path}</h1>"
                + "<p>Sample content for startup and memory measurement.</p>" * 40
                + "<script>window.__benchData = new Array(2000).fill('x').join('');</script>"
            )
            self.wfile.write(body.encode())

    return BenchHandler


def stop_group(proc: subprocess.Popen) -> None:
    if proc.poll() is not None:
        return
    try:
        os.killpg(proc.pid, signal.SIGTERM)
        proc.wait(timeout=4)
    except (ProcessLookupError, subprocess.TimeoutExpired):
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        try:
            proc.wait(timeout=2)
        except subprocess.TimeoutExpired:
            pass


def wait_for(pred, desc: str, timeout: float = 15.0) -> None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if pred():
            return
        time.sleep(0.02)
    raise AssertionError(f"Timed out waiting for: {desc}")


def start_broadway(stack: ExitStack, runtime_dir: Path, port: int) -> str:
    env = os.environ.copy()
    env["XDG_RUNTIME_DIR"] = str(runtime_dir)
    proc = subprocess.Popen(
        ["gtk4-broadwayd", "--port", str(port), ":2"],
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    )
    stack.callback(stop_group, proc)
    origin = f"http://127.0.0.1:{port}"
    wait_for(lambda: _http_ok(origin), "broadway ready", timeout=5.0)
    return origin


def _http_ok(url: str) -> bool:
    try:
        with urllib.request.urlopen(url, timeout=0.5):
            return True
    except Exception:
        return False


def connect_broadway_ws(stack: ExitStack, origin: str):
    ws = websocket.create_connection(
        origin.replace("http://", "ws://") + "/socket",
        subprotocols=["broadway"],
        origin=origin,
        timeout=5,
    )
    stack.callback(ws.close)
    ws.settimeout(0.05)

    def drain():
        try:
            while True:
                ws.recv()
        except Exception:
            pass

    def send_keys(seq: str, modifiers: int = 0):
        for ch in seq:
            code = {"\n": 65293, "\t": 65289, "\x1b": 65307}.get(ch, ord(ch))
            mods = modifiers | int(ch.isupper())
            for event in (7, 8):
                ws.send_binary(
                    struct.pack(">5i", event, 0, int(time.monotonic() * 1000) % 2**31, code, mods)
                )
            time.sleep(0.015)
        drain()

    return send_keys


def bench_vim_browser(port: int, tab_count: int) -> dict:
    with ExitStack() as stack:
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory(dir=ROOT / "target", prefix="bench-vb-")))
        runtime_dir = tmp / "run"
        config_dir = tmp / "config"
        data_dir = tmp / "data"
        cache_dir = tmp / "cache"
        for d in (runtime_dir, config_dir / "vim-browser", data_dir, cache_dir):
            d.mkdir(parents=True, exist_ok=True)
        runtime_dir.chmod(0o700)

        hits: dict[str, list[float]] = {}
        lock = threading.Lock()
        server = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), make_handler(hits, lock)))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        base = f"http://127.0.0.1:{server.server_address[1]}"

        (config_dir / "vim-browser" / "init.lua").write_text(
            f'b.opt.home_url = "{base}/bench/0"\n'
            "b.opt.restore_session = true\n"
        )

        broadway_origin = start_broadway(stack, runtime_dir, port)
        env = {
            "HOME": str(tmp),
            "PATH": os.environ["PATH"],
            "XDG_RUNTIME_DIR": str(runtime_dir),
            "XDG_CONFIG_HOME": str(config_dir),
            "XDG_DATA_HOME": str(data_dir),
            "XDG_CACHE_HOME": str(cache_dir),
            "GDK_BACKEND": "broadway",
            "BROADWAY_DISPLAY": ":2",
            "NO_AT_BRIDGE": "1",
            "GIO_USE_VFS": "local",
        }

        def hit_count(path: str) -> int:
            with lock:
                return len(hits.get(path, []))

        def total_hits() -> int:
            with lock:
                return sum(len(v) for v in hits.values())

        def launch() -> tuple[subprocess.Popen, float]:
            t0 = time.monotonic()
            proc = subprocess.Popen(
                ["dbus-run-session", "--", str(RELEASE_BIN)],
                env=env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
            )
            stack.callback(stop_group, proc)
            return proc, t0

        # 1. Cold start (empty filter cache)
        proc, t0 = launch()
        wait_for(lambda: hit_count("/bench/0") >= 1, "vim-browser cold load")
        cold_ms = round((hits["/bench/0"][0] - t0) * 1000.0, 1)
        time.sleep(0.8)
        single_mem = tree_memory_mib(proc.pid)
        stop_group(proc)

        # 2. Warm start (cached filters)
        with lock:
            hits.clear()
        proc, t0 = launch()
        send_keys = connect_broadway_ws(stack, broadway_origin)
        wait_for(lambda: hit_count("/bench/0") >= 1, "vim-browser warm load")
        warm_ms = round((hits["/bench/0"][0] - t0) * 1000.0, 1)
        time.sleep(0.5)

        # 3. Open N total tabs
        for i in range(1, tab_count):
            send_keys(f":tabnew {base}/bench/{i}\n")
            wait_for(lambda idx=i: hit_count(f"/bench/{idx}") >= 1, f"tab {i} loaded")
        time.sleep(0.8)
        multi_mem = tree_memory_mib(proc.pid)

        # 4. Hibernate background tabs
        send_keys(":hibernate\n")
        time.sleep(1.0)
        hib_mem = tree_memory_mib(proc.pid)

        # 5. Quit with N saved tabs and verify lazy restore
        send_keys(":q\n")
        proc.wait(timeout=8)
        with lock:
            hits.clear()
        proc2, t0 = launch()
        wait_for(lambda: total_hits() >= 1, "vim-browser lazy restore first load")
        lazy_ms = round((min(ts[0] for ts in hits.values()) - t0) * 1000.0, 1)
        time.sleep(0.8)
        lazy_hits = total_hits()
        lazy_mem = tree_memory_mib(proc2.pid)
        stop_group(proc2)

        return {
            "cold_start_ms": cold_ms,
            "warm_start_ms": warm_ms,
            "lazy_restore_ms": lazy_ms,
            "lazy_restore_http_hits": lazy_hits,
            "single_tab": single_mem,
            f"{tab_count}_tabs_live": multi_mem,
            f"{tab_count}_tabs_hibernated": hib_mem,
            f"{tab_count}_tabs_lazy_restore": lazy_mem,
            "hibernation_rss_saved_mib": round(multi_mem["rss_mib"] - hib_mem["rss_mib"], 1),
        }


def bench_firefox() -> dict | None:
    ff = shutil.which("firefox")
    if not ff:
        return None
    with ExitStack() as stack:
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory(dir=ROOT / "target", prefix="bench-ff-")))
        profile = tmp / "profile"
        profile.mkdir(parents=True, exist_ok=True)
        hits: dict[str, list[float]] = {}
        lock = threading.Lock()
        server = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), make_handler(hits, lock)))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        base = f"http://127.0.0.1:{server.server_address[1]}"

        def launch() -> tuple[subprocess.Popen, float]:
            env = os.environ.copy()
            env["HOME"] = str(tmp)
            env["MOZ_HEADLESS"] = "1"
            t0 = time.monotonic()
            proc = subprocess.Popen(
                [ff, "--headless", "--no-remote", "--profile", str(profile), f"{base}/bench/0"],
                env=env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
            )
            stack.callback(stop_group, proc)
            return proc, t0

        def hit_count() -> int:
            with lock:
                return len(hits.get("/bench/0", []))

        # Cold start
        proc, t0 = launch()
        wait_for(lambda: hit_count() >= 1, "firefox cold load", timeout=30.0)
        cold_ms = round((hits["/bench/0"][0] - t0) * 1000.0, 1)
        time.sleep(1.5)
        single_mem = tree_memory_mib(proc.pid)
        stop_group(proc)

        # Warm start
        with lock:
            hits.clear()
        proc, t0 = launch()
        wait_for(lambda: hit_count() >= 1, "firefox warm load", timeout=30.0)
        warm_ms = round((hits["/bench/0"][0] - t0) * 1000.0, 1)
        time.sleep(1.0)
        stop_group(proc)

        return {
            "cold_start_ms": cold_ms,
            "warm_start_ms": warm_ms,
            "single_tab": single_mem,
        }


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--tabs", type=int, default=5)
    parser.add_argument("--port", type=int, default=8091)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()

    if not RELEASE_BIN.is_file():
        raise SystemExit(f"Missing release binary: {RELEASE_BIN} (run cargo build --release --workspace)")

    results = {
        "vim_browser": bench_vim_browser(args.port, args.tabs),
        "firefox": bench_firefox(),
        "brave": None,
    }
    if args.json:
        print(json.dumps(results, indent=2))
        return

    vb = results["vim_browser"]
    t = args.tabs
    print("Browser benchmark (disposable local profiles, loopback HTTP)")
    print(f"vim-browser (release): cold={vb['cold_start_ms']}ms  warm={vb['warm_start_ms']}ms  lazy_restore={vb['lazy_restore_ms']}ms (hits={vb['lazy_restore_http_hits']}/{t})")
    print(f"  1 tab:           RSS={vb['single_tab']['rss_mib']} MiB  PSS={vb['single_tab']['pss_mib']} MiB  procs={vb['single_tab']['procs']}")
    print(f"  {t} tabs live:     RSS={vb[f'{t}_tabs_live']['rss_mib']} MiB  PSS={vb[f'{t}_tabs_live']['pss_mib']} MiB  procs={vb[f'{t}_tabs_live']['procs']}")
    print(f"  {t} tabs hib:      RSS={vb[f'{t}_tabs_hibernated']['rss_mib']} MiB  PSS={vb[f'{t}_tabs_hibernated']['pss_mib']} MiB  procs={vb[f'{t}_tabs_hibernated']['procs']}  saved={vb['hibernation_rss_saved_mib']} MiB")
    print(f"  {t} tabs lazy:     RSS={vb[f'{t}_tabs_lazy_restore']['rss_mib']} MiB  PSS={vb[f'{t}_tabs_lazy_restore']['pss_mib']} MiB  procs={vb[f'{t}_tabs_lazy_restore']['procs']}")
    ff = results["firefox"]
    if ff:
        print(f"firefox (headless):    cold={ff['cold_start_ms']}ms  warm={ff['warm_start_ms']}ms")
        print(f"  1 tab:           RSS={ff['single_tab']['rss_mib']} MiB  PSS={ff['single_tab']['pss_mib']} MiB  procs={ff['single_tab']['procs']}")
    else:
        print("firefox: not installed")
    print("brave: not installed")


if __name__ == "__main__":
    main()
