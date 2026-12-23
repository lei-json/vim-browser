#!/usr/bin/env python3
"""Fetch and convert filter lists into chunked WebKit Content Blocker JSON."""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import tempfile
import urllib.error
import urllib.request
from pathlib import Path

DEFAULT_SOURCES = (
    ("https://easylist.to/easylist/easylist.txt", "easylist-raw.txt"),
    ("https://easylist.to/easylist/easyprivacy.txt", "easyprivacy-raw.txt"),
    (
        "https://pgl.yoyo.org/adservers/serverlist.php?hostformat=hosts&showintro=0&mimetype=plaintext",
        None,
    ),
)

WEBKIT_MAX_RULES = 50_000
DEFAULT_MAX_RULES = 40_000
PART_PREFIX = "easylist-part"
PART_SUFFIX = ".json"

PROTECTED_DOMAINS = (
    "googleapis.com",
    "gstatic.com",
    "googleusercontent.com",
    "accounts.google.com",
    "docs.google.com",
)

SKIP_HOSTS = frozenset(
    {
        "localhost",
        "localhost.localdomain",
        "local",
        "localdomain",
        "broadcasthost",
        "ip6-localhost",
        "ip6-loopback",
    }
)

ALLOWED_BLOCK_OPTIONS = frozenset({"third-party"})
ALLOWED_ALLOWLIST_OPTIONS = frozenset({"third-party", "document", "all", "important"})

HOSTS_RE = re.compile(r"^(?:0\.0\.0\.0|127\.0\.0\.1)\s+(\S+)")
ABP_ALLOW_RE = re.compile(r"^@@\|\|([A-Za-z0-9.-]+)\^(?:\$(.*))?$")
ABP_BLOCK_RE = re.compile(r"^\|\|([A-Za-z0-9.-]+)\^(?:\$(.*))?$")
LABEL_RE = re.compile(r"^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$")
ALPHA_RE = re.compile(r"[a-z]")


def default_output_dir() -> Path:
    xdg = os.environ.get("XDG_CONFIG_HOME", "")
    if xdg and os.path.isabs(xdg):
        return Path(xdg) / "vim-browser" / "filters"
    return Path.home() / ".config" / "vim-browser" / "filters"


def normalize_domain(raw: str) -> str | None:
    domain = raw.strip().lower().rstrip(".")
    if not domain or len(domain) > 253 or "." not in domain:
        return None
    if domain in SKIP_HOSTS or is_protected_domain(domain):
        return None
    labels = domain.split(".")
    if not all(LABEL_RE.match(label) for label in labels):
        return None
    if not ALPHA_RE.search(labels[-1]):
        return None
    return domain


def is_protected_domain(domain: str) -> bool:
    return any(
        domain == protected or domain.endswith("." + protected)
        for protected in PROTECTED_DOMAINS
    )


def is_allowlisted(domain: str, allowed_domains: set[str]) -> bool:
    current = domain
    while True:
        if current in allowed_domains:
            return True
        dot = current.find(".")
        if dot == -1:
            return False
        current = current[dot + 1 :]


def options_subset_of(raw_options: str | None, permitted: frozenset[str]) -> bool:
    if not raw_options:
        return True
    parts = [part.strip().lower() for part in raw_options.split(",") if part.strip()]
    return all(part in permitted for part in parts)


def parse_lines(lines: list[str]) -> tuple[set[str], set[str], int]:
    blocked: set[str] = set()
    allowed: set[str] = set()
    skipped = 0

    for raw_line in lines:
        line = raw_line.strip()
        if not line or line.startswith("!") or line.startswith("#") or line.startswith("["):
            continue
        if any(marker in line for marker in ("##", "#@#", "#?#", "#%#", "#$#")):
            skipped += 1
            continue

        allow_match = ABP_ALLOW_RE.match(line)
        if allow_match:
            raw_domain, raw_opts = allow_match.group(1), allow_match.group(2)
            # Do not subtract scoped allowlists ($document/$third-party) globally
            # or allow bare multi-part public suffixes.
            opts_lower = (raw_opts or "").lower()
            if "document" in opts_lower or "third-party" in opts_lower:
                skipped += 1
                continue
            if options_subset_of(raw_opts, ALLOWED_ALLOWLIST_OPTIONS):
                domain = raw_domain.strip().lower().rstrip(".")
                labels = domain.split(".") if domain else []
                common_psl = {
                    "co.uk", "org.uk", "ac.uk", "gov.uk",
                    "com.au", "net.au", "org.au",
                    "co.jp", "ne.jp", "or.jp",
                    "co.nz", "org.nz", "net.nz",
                    "co.kr", "com.br", "com.mx", "co.za", "co.in",
                    "com.cn", "com.tw", "com.hk", "com.sg",
                    "eu.org",
                    "github.io", "gitlab.io", "vercel.app", "pages.dev", "netlify.app",
                    "amazonaws.com", "s3.amazonaws.com", "cloudfront.net",
                    "blogspot.com", "herokuapp.com", "firebaseapp.com", "web.app",
                    "azurewebsites.net", "googleusercontent.com", "workers.dev",
                    "ddns.net", "duckdns.org", "ngrok.io", "trycloudflare.com",
                    "glitch.me", "replit.app", "onrender.com", "fly.dev",
                    "railway.app", "surge.sh", "itch.io", "myshopify.com",
                    "wordpress.com", "tumblr.com", "medium.com", "substack.com",
                    "notion.site", "webflow.io", "wixsite.com", "squarespace.com",
                    "fastly.net", "akamaized.net", "akamaihd.net",
                    "edgekey.net", "edgesuite.net", "r2.dev", "b-cdn.net",
                }
                if (
                    len(labels) >= 2
                    and domain not in common_psl
                    and not is_protected_domain(domain)
                ):
                    allowed.add(domain)
                continue
            skipped += 1
            continue

        block_match = ABP_BLOCK_RE.match(line)
        if block_match:
            raw_domain, raw_opts = block_match.group(1), block_match.group(2)
            if not options_subset_of(raw_opts, ALLOWED_BLOCK_OPTIONS):
                skipped += 1
                continue
            domain = normalize_domain(raw_domain)
            if domain:
                blocked.add(domain)
            else:
                skipped += 1
            continue

        hosts_match = HOSTS_RE.match(line)
        if hosts_match:
            token = hosts_match.group(1).split("#", 1)[0]
            domain = normalize_domain(token)
            if domain:
                blocked.add(domain)
            else:
                skipped += 1
            continue

        skipped += 1

    return blocked, allowed, skipped


def build_rule(domain: str) -> dict[str, object]:
    escaped = domain.replace(".", r"\.")
    return {
        "trigger": {
            "url-filter": f"^(?:https?|wss?)://([^/]+\\.)?{escaped}\\.?[:/]",
            "load-type": ["third-party"],
        },
        "action": {
            "type": "block",
        },
    }


def validate_chunk_json(payload: str, max_rules: int) -> int:
    parsed = json.loads(payload)
    if not isinstance(parsed, list):
        raise ValueError("compiled chunk must be a JSON array")
    if len(parsed) > max_rules:
        raise ValueError(f"chunk exceeds max_rules ({len(parsed)} > {max_rules})")
    for entry in parsed:
        if (
            not isinstance(entry, dict)
            or "trigger" not in entry
            or "action" not in entry
            or not isinstance(entry["trigger"], dict)
            or not isinstance(entry["action"], dict)
        ):
            raise ValueError("invalid WebKit content blocker rule object")
    return len(parsed)


MAX_FETCH_BYTES = 25 * 1024 * 1024


class HttpsOnlyRedirectHandler(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if not newurl.lower().startswith("https://"):
            raise urllib.error.URLError(f"Refusing non-HTTPS redirect to {newurl}")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def fetch_url(url: str) -> str:
    if not url.lower().startswith("https://"):
        raise urllib.error.URLError(f"Refusing non-HTTPS URL {url}")
    opener = urllib.request.build_opener(HttpsOnlyRedirectHandler())
    req = urllib.request.Request(url, headers={"User-Agent": "browser-filter-updater/1.0"})
    with opener.open(req, timeout=30) as resp:
        data = resp.read(MAX_FETCH_BYTES + 1)
        if len(data) > MAX_FETCH_BYTES:
            raise ValueError(f"response exceeds {MAX_FETCH_BYTES} bytes")
        return data.decode("utf-8", errors="replace")


def raw_filename_for_input(path: Path) -> str:
    stem = path.stem
    if stem.endswith("-raw"):
        return f"{stem}.txt"
    return f"{stem}-raw.txt"


def write_files_atomically(
    output_dir: Path,
    payloads: list[tuple[str, str]],
) -> None:
    output_dir.mkdir(parents=True, exist_ok=True)
    staged: list[tuple[Path, Path]] = []
    try:
        for filename, payload in payloads:
            with tempfile.NamedTemporaryFile(
                mode="w",
                encoding="utf-8",
                dir=output_dir,
                prefix=f".{filename}.",
                suffix=".tmp",
                delete=False,
            ) as tmp:
                tmp.write(payload)
                tmp.flush()
                os.fsync(tmp.fileno())
                staged.append((Path(tmp.name), output_dir / filename))

        for tmp_path, dest_path in staged:
            os.replace(tmp_path, dest_path)
    except Exception:
        for tmp_path, _ in staged:
            try:
                tmp_path.unlink(missing_ok=True)
            except OSError:
                pass
        raise


def write_chunks_atomically(
    output_dir: Path,
    payloads: list[tuple[str, str]],
) -> None:
    write_files_atomically(output_dir, payloads)
    keep = {filename for filename, _ in payloads}
    for entry in output_dir.iterdir():
        if (
            entry.is_file()
            and entry.name.startswith(PART_PREFIX)
            and entry.name.endswith(PART_SUFFIX)
            and entry.name not in keep
        ):
            entry.unlink()


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Convert EasyList/EasyPrivacy/hosts lists into WebKit Content Blocker JSON."
    )
    parser.add_argument(
        "--input",
        dest="inputs",
        action="append",
        help="Local filter list file (repeatable; skips network fetch when set).",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=default_output_dir(),
        help="Directory for easylist-part*.json output files.",
    )
    parser.add_argument(
        "--max-rules",
        type=int,
        default=DEFAULT_MAX_RULES,
        help=f"Maximum rules per JSON chunk (1..={WEBKIT_MAX_RULES}).",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Parse and validate rules without writing output files.",
    )
    parser.add_argument(
        "--save-raw",
        action="store_true",
        help="Also save ABP/uBlock raw filter lists as *-raw.txt in --output-dir.",
    )
    return parser.parse_args(argv)


def main(argv: list[str]) -> int:
    args = parse_args(argv)
    if args.max_rules < 1 or args.max_rules > WEBKIT_MAX_RULES:
        print(
            f"error: --max-rules must be between 1 and {WEBKIT_MAX_RULES}",
            file=sys.stderr,
        )
        return 2

    blocked_all: set[str] = set()
    allowed_all: set[str] = set()
    total_skipped = 0
    raw_payloads: list[tuple[str, str]] = []

    if args.inputs:
        for raw_path in args.inputs:
            path = Path(raw_path)
            raw_text = path.read_text(encoding="utf-8", errors="replace")
            lines = raw_text.splitlines()
            blocked, allowed, skipped = parse_lines(lines)
            print(
                f"source {path}: {len(blocked)} blocked, {len(allowed)} allowed, {skipped} skipped"
            )
            blocked_all.update(blocked)
            allowed_all.update(allowed)
            total_skipped += skipped
            if args.save_raw:
                dest_name = raw_filename_for_input(path)
                existing_names = {name for name, _ in raw_payloads}
                suffix = 1
                base_stem = dest_name[:-4] if dest_name.endswith(".txt") else dest_name
                while dest_name in existing_names:
                    dest_name = f"{base_stem}-{suffix}.txt"
                    suffix += 1
                dest_path = (args.output_dir / dest_name).resolve()
                if path.resolve() != dest_path:
                    raw_payloads.append((dest_name, raw_text))
    else:
        for url, raw_name in DEFAULT_SOURCES:
            try:
                raw_text = fetch_url(url)
            except (urllib.error.URLError, TimeoutError, OSError) as err:
                print(f"error: failed to fetch {url}: {err}", file=sys.stderr)
                return 1
            lines = raw_text.splitlines()
            blocked, allowed, skipped = parse_lines(lines)
            print(
                f"source {url}: {len(blocked)} blocked, {len(allowed)} allowed, {skipped} skipped"
            )
            blocked_all.update(blocked)
            allowed_all.update(allowed)
            total_skipped += skipped
            if args.save_raw and raw_name is not None:
                raw_payloads.append((raw_name, raw_text))

    final_domains = sorted(
        domain for domain in blocked_all if not is_allowlisted(domain, allowed_all)
    )
    subtracted = len(blocked_all) - len(final_domains)
    if not final_domains:
        print("error: no usable rules produced; leaving existing files intact", file=sys.stderr)
        return 1

    rules = [build_rule(domain) for domain in final_domains]
    payloads: list[tuple[str, str]] = []
    chunk_counts: list[tuple[str, int]] = []
    for idx in range(0, len(rules), args.max_rules):
        chunk_num = (idx // args.max_rules) + 1
        chunk = rules[idx : idx + args.max_rules]
        filename = f"{PART_PREFIX}{chunk_num}{PART_SUFFIX}"
        payload = json.dumps(chunk, separators=(",", ":")) + "\n"
        count = validate_chunk_json(payload, args.max_rules)
        payloads.append((filename, payload))
        chunk_counts.append((filename, count))

    if not args.dry_run:
        write_chunks_atomically(args.output_dir, payloads)
        if raw_payloads:
            write_files_atomically(args.output_dir, raw_payloads)

    mode_label = "dry-run" if args.dry_run else str(args.output_dir)
    print(
        f"summary ({mode_label}): {len(final_domains)} domains, "
        f"{subtracted} allowlisted subtracted, {total_skipped} skipped, "
        f"{len(chunk_counts)} file(s)"
    )
    for filename, count in chunk_counts:
        print(f"  {filename}: {count} rules")
    if args.save_raw:
        action = "would save" if args.dry_run else "saved"
        for filename, content in raw_payloads:
            print(f"  raw ({action}): {filename} ({len(content)} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
