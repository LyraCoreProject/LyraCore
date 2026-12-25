import importlib.util
import io
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch
from urllib.error import HTTPError

SPEC = importlib.util.spec_from_file_location(
    "check_snapshot_expiry", Path(__file__).parents[1] / "check-snapshot-expiry.py")
EXPIRY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(EXPIRY)
LIVE = {"expired": False, "expires_at": "2027-02-24T01:17:03Z"}


class ExpiryTests(unittest.TestCase):
    def run_check(self, response, *options):
        answer = {"side_effect": response} if isinstance(response, Exception) else {
            "return_value": io.BytesIO(json.dumps(response).encode())}
        with patch.object(EXPIRY, "urlopen", **answer) as get, \
                patch.object(sys, "argv", [str(SPEC.origin), *options]), \
                patch.object(sys, "stdout", io.StringIO()) as out, \
                patch.object(sys, "stderr", io.StringIO()) as err:
            code = EXPIRY.main()
        lock = json.loads(EXPIRY.DEFAULT_LOCK.read_text())
        self.assertTrue(get.call_args.args[0].full_url.endswith(f"/{lock['artifact_id']}"))
        return code, out.getvalue() + err.getvalue()

    def test_the_limit_is_the_last_day_that_passes(self):
        code, text = self.run_check(LIVE, "--today", "2027-01-25")
        self.assertEqual(code, 0)
        self.assertIn("2027-02-24, in 30 days", text)
        code, text = self.run_check(LIVE, "--today", "2027-01-26")
        self.assertEqual(code, 1)
        self.assertIn("in 29 days", text)
        self.assertIn("docs/releasing.md", text)

    def test_a_release_can_ask_for_more_days(self):
        self.assertEqual(self.run_check(LIVE, "--today", "2027-01-20", "--days", "60")[0], 1)
        self.assertEqual(self.run_check(LIVE, "--today", "2026-12-25", "--days", "60")[0], 0)

    def test_a_snapshot_that_is_gone_fails_with_the_remedy(self):
        gone = HTTPError("https://api.github.com/", 404, "Not Found", {}, None)
        for response in [{**LIVE, "expired": True}, gone]:
            with self.subTest(response=response):
                code, text = self.run_check(response, "--today", "2026-12-25")
                self.assertEqual(code, 1)
                self.assertIn("is gone from GitHub", text)

    def test_a_refused_request_is_not_reported_as_an_expired_snapshot(self):
        code, text = self.run_check(HTTPError("https://api.github.com/", 403, "rate limited", {}, None))
        self.assertEqual(code, 1)
        self.assertNotIn("gone", text)


if __name__ == "__main__":
    unittest.main()
