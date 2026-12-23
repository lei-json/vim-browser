#!/usr/bin/env python3
"""Unit regression tests for scripts/update-filters.py."""

from __future__ import annotations

import importlib.util
import re
import unittest
import urllib.error
import urllib.request
from pathlib import Path

SCRIPT_PATH = Path(__file__).with_name("update-filters.py")
SPEC = importlib.util.spec_from_file_location("update_filters", SCRIPT_PATH)
assert SPEC and SPEC.loader
uf = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(uf)


class UpdateFiltersRegressionTest(unittest.TestCase):
    def test_psl_allowlists_do_not_subtract_subdomain_blocks(self) -> None:
        lines = [
            "||tracker.amazonaws.com^",
            "||evil.blogspot.com^",
            "||bad.co.nz^",
            "||ad.herokuapp.com^",
            "||phish.firebaseapp.com^",
            "||ads.github.io^",
            "||track.co.uk^",
            "@@||amazonaws.com^",
            "@@||blogspot.com^",
            "@@||co.nz^",
            "@@||herokuapp.com^",
            "@@||firebaseapp.com^",
            "@@||github.io^",
            "@@||co.uk^",
            "||keep.example.com^",
            "@@||keep.example.com^",
        ]
        blocked, allowed, _ = uf.parse_lines(lines)
        final = sorted(d for d in blocked if not uf.is_allowlisted(d, allowed))
        self.assertEqual(
            final,
            [
                "ad.herokuapp.com",
                "ads.github.io",
                "bad.co.nz",
                "evil.blogspot.com",
                "phish.firebaseapp.com",
                "track.co.uk",
                "tracker.amazonaws.com",
            ],
        )

    def test_scoped_allowlists_skip_global_subtraction(self) -> None:
        lines = [
            "||ads.example.com^",
            "@@||ads.example.com^$document",
            "@@||ads.example.com^$third-party",
        ]
        blocked, allowed, skipped = uf.parse_lines(lines)
        final = sorted(d for d in blocked if not uf.is_allowlisted(d, allowed))
        self.assertEqual(final, ["ads.example.com"])
        self.assertEqual(skipped, 2)

    def test_skip_hosts_and_protected_domains_are_excluded(self) -> None:
        lines = [
            "0.0.0.0 localhost",
            "127.0.0.1 localdomain",
            "||docs.google.com^",
            "||fonts.googleapis.com^",
            "||tracker.example^",
        ]
        blocked, _, _ = uf.parse_lines(lines)
        self.assertEqual(blocked, {"tracker.example"})

    def test_build_rule_covers_http_ws_subdomains_and_trailing_dot(self) -> None:
        rule = uf.build_rule("tracker.example")
        pattern = re.compile(str(rule["trigger"]["url-filter"]))
        for blocked in [
            "http://tracker.example/ad.js",
            "https://sub.tracker.example:8443/pixel",
            "ws://tracker.example/socket",
            "wss://cdn.tracker.example./socket",
        ]:
            self.assertRegex(blocked, pattern, blocked)
        for allowed in [
            "https://nottracker.example/a",
            "https://tracker.example.org/a",
            "https://safe.example/?u=tracker.example/",
        ]:
            self.assertNotRegex(allowed, pattern, allowed)

    def test_redirect_handler_and_fetch_reject_non_https(self) -> None:
        handler = uf.HttpsOnlyRedirectHandler()
        req = urllib.request.Request("https://example.com/")
        for bad in ("http://example.com/a", "ftp://example.com/a", "file:///etc/passwd"):
            with self.assertRaises(urllib.error.URLError):
                handler.redirect_request(req, None, 302, "Found", {}, bad)
        redirected = handler.redirect_request(req, None, 302, "Found", {}, "https://cdn.example.com/list.txt")
        self.assertEqual(redirected.full_url, "https://cdn.example.com/list.txt")

        with self.assertRaises(urllib.error.URLError):
            uf.fetch_url("http://example.com/list.txt")


if __name__ == "__main__":
    unittest.main()
