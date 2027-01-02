from contextlib import chdir, closing
import hashlib
from http.client import IncompleteRead
import importlib.util
import io
import json
import os
from pathlib import Path
import sqlite3
import stat
import sys
import tempfile
import unittest
from unittest.mock import patch
from urllib.error import HTTPError
import warnings
import zipfile

SPEC = importlib.util.spec_from_file_location("pull_vmangos", Path(__file__).parents[1] / "pull-vmangos.py")
FETCH = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(FETCH)
COMMIT = "abcdef0" + "1" * 33
MIGRATIONS = {"highest_id": "20010102000000", "row_count": 2}


class FetchTests(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory()
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name)
        self.lock = self.root / "vmangos.lock"
        self.output = self.root / "downloads"
        FETCH.write_json(self.lock, FETCH.snapshot_lock(COMMIT, MIGRATIONS))
        database = self.root / "fixture.sqlite"
        with closing(sqlite3.connect(database)) as connection, connection:
            connection.execute("CREATE TABLE migrations (id TEXT PRIMARY KEY)")
            connection.executemany("INSERT INTO migrations (id) VALUES (?)",
                                   [("20010101000000",), ("20010102000000",)])
        self.sqlite = database.read_bytes()
        self.archive = self.archive_bytes()
        self.release = {
            "id": 42, "tag_name": "db_latest", "assets": [{
                "id": 99, "name": "db-sqlite-abcdef0.zip", "size": len(self.archive),
                "digest": "sha256:" + hashlib.sha256(self.archive).hexdigest(),
            }],
        }

    def archive_bytes(self, extra=None):
        result = io.BytesIO()
        with zipfile.ZipFile(result, "w", zipfile.ZIP_DEFLATED) as archive:
            archive.writestr(FETCH.SQLITE_MEMBER, self.sqlite)
            if extra is not None:
                archive.writestr(extra, b"must not be extracted")
        return result.getvalue()

    def network(self, archive=None, commit=COMMIT, comparison="ahead"):
        payloads = {
            f"{FETCH.API}/releases/tags/db_latest": json.dumps(self.release).encode(),
            f"{FETCH.API}/commits/abcdef0": json.dumps({"sha": commit}).encode(),
            f"{FETCH.API}/releases/assets/99": self.archive if archive is None else archive,
        }
        if self.lock.exists():
            accepted = FETCH.read_lock(self.lock)
            payloads[f"{FETCH.API}/compare/{accepted['commit']}...{commit}"] = (
                comparison if isinstance(comparison, HTTPError) else json.dumps({"status": comparison}).encode()
            )

        def respond(url, _accept):
            payload = payloads[url]
            if isinstance(payload, HTTPError):
                raise payload
            return io.BytesIO(payload)

        return patch.object(FETCH, "request", side_effect=respond)

    def test_default_output_is_rooted_at_the_checkout_from_another_directory(self):
        with chdir(self.root), patch.object(sys, "argv", [str(SPEC.origin)]), \
                patch.object(FETCH, "fetch", return_value={}) as fetch, \
                patch.object(sys, "stdout", io.StringIO()):
            self.assertEqual(FETCH.main(), 0)
        expected = Path(SPEC.origin).resolve().parents[2] / ".import" / "vmangos"
        fetch.assert_called_once_with(expected, FETCH.DEFAULT_LOCK, False)
        self.assertFalse((self.root / ".import").exists())

    def pin(self):
        artifact = io.BytesIO()
        with zipfile.ZipFile(artifact, "w") as outer:
            outer.writestr("db-sqlite-abcdef0.zip", self.archive)
        data = artifact.getvalue()
        FETCH.write_json(self.lock, {
            **FETCH.snapshot_lock(COMMIT, MIGRATIONS), "format_version": 2, "artifact_id": 88,
            "artifact_sha256": hashlib.sha256(data).hexdigest(),
            "sqlite_sha256": hashlib.sha256(self.sqlite).hexdigest(),
        })
        return data

    @patch.dict(os.environ, {"LYRACORE_VMANGOS_SQLITE": ""})
    def test_locked_fetch_ignores_latest_and_rechecks_cached_sqlite(self):
        data = self.pin()
        with patch.object(FETCH, "request", return_value=io.BytesIO(data)) as get:
            report = FETCH.fetch_locked(self.output, self.lock)
            self.assertEqual(report["commit"], COMMIT)
            self.assertEqual(FETCH.fetch_locked(self.output, self.lock), report)
            get.assert_called_once_with("https://nightly.link/vmangos/core/actions/artifacts/88.zip",
                                        "application/octet-stream")
            Path(report["sqlite_path"]).write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "SQLite SHA-256.*Delete .*mangos.sqlite and run the import"):
                FETCH.fetch_locked(self.output, self.lock)

    def test_locked_fetch_refuses_changed_artifact_and_local_substitute(self):
        self.pin()
        with patch.dict(os.environ, {"LYRACORE_VMANGOS_SQLITE": ""}), \
                patch.object(FETCH, "request", return_value=io.BytesIO(b"changed")), \
                self.assertRaisesRegex(ValueError, "artifact SHA-256"):
            FETCH.fetch_locked(self.output, self.lock)
        with patch.dict(os.environ, {"LYRACORE_VMANGOS_SQLITE": str(self.lock)}), \
                self.assertRaisesRegex(ValueError, "SQLite SHA-256"):
            FETCH.fetch_locked(self.output, self.lock)
        self.assertFalse((self.output / "current.json").exists())

    def test_local_override_repairs_corrupt_cache_only_after_verification(self):
        self.pin()
        local = self.root / "fixture.sqlite"
        with patch.dict(os.environ, {"LYRACORE_VMANGOS_SQLITE": str(local)}), \
                patch.object(FETCH, "request", side_effect=AssertionError("unexpected download")):
            report = FETCH.fetch_locked(self.output, self.lock)
            cached = Path(report["sqlite_path"])
            cached.write_bytes(b"corrupt")
            self.assertEqual(FETCH.fetch_locked(self.output, self.lock), report)
            self.assertEqual(cached.read_bytes(), self.sqlite)
            local.write_bytes(b"wrong file")
            with self.assertRaisesRegex(ValueError, "SQLite SHA-256"):
                FETCH.fetch_locked(self.output, self.lock)
            self.assertEqual(cached.read_bytes(), self.sqlite)
            self.assertFalse(list(self.output.glob(".fetch-*")))

    @patch.dict(os.environ, {"LYRACORE_VMANGOS_SQLITE": ""})
    def test_expired_artifact_explains_both_recovery_options(self):
        self.pin()
        gone = HTTPError("https://nightly.link/", 410, "Gone", {}, None)
        with patch.object(FETCH, "request", side_effect=gone), self.assertRaisesRegex(
                ValueError, "expired.*LYRACORE_VMANGOS_SQLITE.*--latest") as raised:
            FETCH.fetch_locked(self.output, self.lock)
        self.assertNotIn("--pinned", str(raised.exception))
        self.assertFalse((self.output / "current.json").exists())

    def test_an_unusable_local_file_names_the_variable_and_the_way_out(self):
        self.pin()
        wrong = self.root / "old.sqlite"
        wrong.write_bytes(b"older snapshot")
        for path in [wrong, self.root / "absent.sqlite"]:
            with self.subTest(path=path), patch.dict(os.environ, {"LYRACORE_VMANGOS_SQLITE": str(path)}), \
                    self.assertRaises(ValueError) as raised:
                FETCH.fetch_locked(self.output, self.lock)
            message = str(raised.exception)
            self.assertIn(f"LYRACORE_VMANGOS_SQLITE is set to {path}", message)
            self.assertIn("Unset LYRACORE_VMANGOS_SQLITE", message)
            self.assertNotIn(".fetch-", message)

    def test_an_accepted_end_date_stays_out_of_the_fetch_report(self):
        self.pin()
        FETCH.write_json(self.lock, {**FETCH.read_lock(self.lock), "accepted_end": {"date": "2027-02-24"}})
        with patch.dict(os.environ, {"LYRACORE_VMANGOS_SQLITE": str(self.root / "fixture.sqlite")}):
            self.assertNotIn("accepted_end", FETCH.fetch_locked(self.output, self.lock))

    def test_a_copy_from_another_project_replaces_an_expired_download(self):
        data = self.pin()
        with patch.dict(os.environ, {"LYRACORE_VMANGOS_SQLITE": ""}), \
                patch.object(FETCH, "request", return_value=io.BytesIO(data)):
            kept = FETCH.fetch_locked(self.output, self.lock)["sqlite_path"]
        gone = HTTPError("https://nightly.link/", 404, "Not Found", {}, None)
        with patch.dict(os.environ, {"LYRACORE_VMANGOS_SQLITE": kept}), \
                patch.object(FETCH, "request", side_effect=gone):
            report = FETCH.fetch_locked(self.root / "other-project", self.lock)
        self.assertEqual(Path(report["sqlite_path"]).read_bytes(), self.sqlite)
        self.assertNotEqual(report["sqlite_path"], kept)

    def test_explicit_previous_snapshot_keeps_its_own_commit_and_cache(self):
        self.pin()
        previous = FETCH.read_lock(self.lock)
        current = {**previous, "commit": "b" * 40, "sqlite_sha256": "c" * 64}
        FETCH.write_json(self.lock, current)
        local = self.root / "fixture.sqlite"
        with patch.dict(os.environ, {"LYRACORE_VMANGOS_SQLITE": str(local)}), \
                patch.object(FETCH, "RELEASE_01", previous):
            report = FETCH.fetch_locked(self.output, self.lock)
        self.assertEqual(report["commit"], COMMIT)
        self.assertFalse(report["matches_accepted_lock"])
        self.assertIn(COMMIT, report["sqlite_path"])
        self.assertEqual(Path(report["sqlite_path"]).read_bytes(), self.sqlite)
        self.assertEqual(FETCH.read_lock(self.lock), current)

    def test_the_shipped_lock_names_a_downloadable_artifact(self):
        self.assertEqual(FETCH.read_lock(FETCH.DEFAULT_LOCK)["format_version"], 2)

    def test_latest_does_not_depend_on_the_pinned_commit_still_being_reachable(self):
        self.pin()
        pin = FETCH.read_lock(self.lock)
        FETCH.write_json(self.lock, {**pin, "commit": "0" * 40})
        with self.network(comparison=HTTPError(FETCH.API, 404, "Not Found", {}, None)):
            report = FETCH.fetch(self.output, self.lock)
        self.assertEqual(report["commit"], COMMIT)
        self.assertFalse(report["matches_accepted_lock"])
        self.assertEqual(report["comparison_to_previous_lock"], "previous lock unreachable")

    def test_rate_limited_comparison_keeps_the_verified_latest_snapshot(self):
        self.pin()
        pin = FETCH.read_lock(self.lock)
        FETCH.write_json(self.lock, {**pin, "commit": "0" * 40})
        before = self.lock.read_bytes()
        for code, headers in [(403, {"X-RateLimit-Remaining": "0"}), (429, {})]:
            error = HTTPError(FETCH.API, code, "rate limited", headers, None)
            with self.subTest(code=code), self.network(comparison=error):
                report = FETCH.fetch(self.output, self.lock)
                self.assertEqual(report["comparison_to_previous_lock"], "rate limited")
                self.assertIn("rate limit", report["warning"])
                self.assertIn("Retry later", report["warning"])
                self.assertFalse(report["matches_accepted_lock"])
                self.assertEqual(Path(report["sqlite_path"]).read_bytes(), self.sqlite)
                self.assertEqual(json.loads((self.output / "current.json").read_text()), report)
                self.assertEqual(self.lock.read_bytes(), before)

    @patch.dict(os.environ, {"LYRACORE_VMANGOS_SQLITE": ""})
    def test_interrupted_download_in_either_mode_cleans_up_and_explains_retry(self):
        class Interrupted(io.BytesIO):
            def read(self, size=-1):
                if self.tell():
                    raise IncompleteRead(b"partial")
                return super().read(size)

        self.pin()
        current = self.output / "current.json"
        FETCH.write_json(current, {"previous": True})
        for options in [[], ["--locked"]]:
            args = [str(SPEC.origin), "--output", str(self.output), "--lock", str(self.lock), *options]
            with self.subTest(options=options), self.network() as get, \
                    patch.object(sys, "argv", args), patch.object(sys, "stderr", io.StringIO()) as stderr:
                respond = get.side_effect
                get.side_effect = lambda url, accept: (
                    Interrupted(b"first chunk") if accept == "application/octet-stream" else respond(url, accept)
                )
                self.assertEqual(FETCH.main(), 1)
                self.assertIn("Run the import again", stderr.getvalue())
                self.assertEqual(json.loads(current.read_text()), {"previous": True})
                self.assertEqual(list(self.output.iterdir()), [current])

    def test_latest_does_not_claim_a_pin_match_for_different_sqlite_bytes(self):
        self.pin()
        pin = FETCH.read_lock(self.lock)
        FETCH.write_json(self.lock, {**pin, "sqlite_sha256": "0" * 64})
        with self.network():
            report = FETCH.fetch(self.output, self.lock)
        self.assertFalse(report["matches_accepted_lock"])
        self.assertEqual(report["comparison_to_previous_lock"], "SQLite digest changed")

    def test_latest_does_not_replace_artifact_pin(self):
        self.pin()
        before = self.lock.read_bytes()
        with self.network():
            self.assertTrue(FETCH.fetch(self.output, self.lock)["matches_accepted_lock"])
        self.assertEqual(self.lock.read_bytes(), before)

    def test_snapshot_comparison_reports_newer_older_and_diverged_commits(self):
        accepted = FETCH.snapshot_lock("0" * 40, MIGRATIONS)
        FETCH.write_json(self.lock, accepted)
        for status, expected in [("ahead", "newer"), ("behind", "older"), ("diverged", "diverged")]:
            with self.subTest(status=status), self.network(comparison=status):
                report = FETCH.fetch(self.output, self.lock)
            self.assertEqual(report["comparison_to_previous_lock"], expected)
            self.assertFalse(report["matches_accepted_lock"])
            self.assertEqual(FETCH.read_lock(self.lock), accepted)

    def test_changed_migrations_at_the_same_commit_do_not_claim_a_direction(self):
        accepted = FETCH.snapshot_lock(COMMIT, {"highest_id": "20010101000000", "row_count": 1})
        FETCH.write_json(self.lock, accepted)
        with self.network():
            report = FETCH.fetch(self.output, self.lock)
        self.assertEqual(report["comparison_to_previous_lock"], "migration fingerprint changed")
        self.assertFalse(report["matches_accepted_lock"])

    def test_accept_lock_can_replace_an_unreachable_commit(self):
        accepted = FETCH.snapshot_lock("0" * 40, MIGRATIONS)
        FETCH.write_json(self.lock, accepted)
        api_json = FETCH.api_json

        def missing_comparison(path):
            if path.startswith("compare/"):
                raise HTTPError(f"{FETCH.API}/{path}", 404, "Not Found", {}, None)
            return api_json(path)

        with self.network(), patch.object(FETCH, "api_json", side_effect=missing_comparison):
            with self.assertRaises(HTTPError):
                FETCH.fetch(self.output, self.lock)
            self.assertEqual(FETCH.read_lock(self.lock), accepted)
            self.assertFalse((self.output / "current.json").exists())
            report = FETCH.fetch(self.output, self.lock, accept_lock=True)
        self.assertEqual(report["comparison_to_previous_lock"], "previous lock unreachable")
        self.assertTrue(report["matches_accepted_lock"])
        self.assertEqual(FETCH.read_lock(self.lock), FETCH.snapshot_lock(COMMIT, MIGRATIONS))

    def test_an_invalid_comparison_keeps_the_previous_report_and_lock(self):
        accepted = FETCH.snapshot_lock("0" * 40, MIGRATIONS)
        FETCH.write_json(self.lock, accepted)
        FETCH.write_json(self.output / "current.json", {"previous": True})
        with self.network(comparison="unexpected"), self.assertRaisesRegex(ValueError, "snapshot comparison"):
            FETCH.fetch(self.output, self.lock, accept_lock=True)
        self.assertEqual(FETCH.read_lock(self.lock), accepted)
        self.assertEqual(json.loads((self.output / "current.json").read_text()), {"previous": True})
        self.assertEqual(list(self.output.iterdir()), [self.output / "current.json"])

    def test_fetch_checks_digest_and_records_commit_and_migrations(self):
        with self.network():
            result = FETCH.fetch(self.output, self.lock)
        self.assertEqual(Path(result["sqlite_path"]).read_bytes(), self.sqlite)
        self.assertEqual(result["migrations"], MIGRATIONS)
        self.assertEqual(result["commit"], COMMIT)
        self.assertTrue(result["matches_accepted_lock"])
        self.assertEqual(result["comparison_to_previous_lock"], "matches")
        self.assertEqual(result["source_profile_gate"], "not evaluated by fetch")
        self.assertEqual(json.loads((self.output / "current.json").read_text()), result)
        self.assertFalse(list(self.output.glob(".fetch-*")))
        with self.network():
            self.assertEqual(FETCH.fetch(self.output, self.lock), result)

    def test_a_changed_snapshot_is_reported_without_accepting_it(self):
        old = FETCH.snapshot_lock("0" * 40, {"highest_id": "20010101000000", "row_count": 1})
        FETCH.write_json(self.lock, old)
        with self.network():
            report = FETCH.fetch(self.output, self.lock)
        self.assertFalse(report["matches_accepted_lock"])
        self.assertEqual(report["comparison_to_previous_lock"], "newer")
        self.assertEqual(FETCH.read_lock(self.lock), old)
        with self.network():
            FETCH.fetch(self.output, self.lock, accept_lock=True)
        accepted = FETCH.read_lock(self.lock)
        self.assertEqual(accepted, FETCH.snapshot_lock(COMMIT, MIGRATIONS))
        self.assertNotIn("asset_digest", accepted)
        self.assertNotIn("sqlite_sha256", accepted)

    def test_repacked_bytes_do_not_change_snapshot_acceptance(self):
        self.archive = self.archive_bytes(extra="unused.txt")
        self.release["assets"][0].update(size=len(self.archive), digest="sha256:" + hashlib.sha256(self.archive).hexdigest())
        with self.network():
            result = FETCH.fetch(self.output, self.lock)
        self.assertTrue(result["matches_accepted_lock"])
        self.assertEqual(result["comparison_to_previous_lock"], "matches")
        self.assertFalse((Path(result["sqlite_path"]).parent / "unused.txt").exists())

    def test_digest_mismatch_keeps_previous_metadata_and_lock(self):
        self.output.mkdir()
        current = self.output / "current.json"
        current.write_text("previous snapshot")
        lock_before = self.lock.read_bytes()
        corrupt = self.archive[:-1] + bytes([self.archive[-1] ^ 1])
        with self.network(archive=corrupt), self.assertRaisesRegex(ValueError, "SHA-256 digest"):
            FETCH.fetch(self.output, self.lock, accept_lock=True)
        self.assertEqual(current.read_text(), "previous snapshot")
        self.assertEqual(self.lock.read_bytes(), lock_before)
        self.assertEqual(list(self.output.iterdir()), [current])

    def test_verified_archive_still_requires_a_readable_sqlite_snapshot(self):
        self.sqlite = b"not a SQLite database"
        self.archive = self.archive_bytes()
        self.release["assets"][0].update(size=len(self.archive), digest="sha256:" + hashlib.sha256(self.archive).hexdigest())
        accepted = self.lock.read_bytes()
        with self.network(), self.assertRaises(sqlite3.Error):
            FETCH.fetch(self.output, self.lock, accept_lock=True)
        self.assertEqual(self.lock.read_bytes(), accepted)
        self.assertEqual(list(self.output.iterdir()), [])

    def test_truncated_and_oversized_inputs_fail_without_publishing(self):
        with self.network(archive=self.archive[:-1]), self.assertRaisesRegex(ValueError, "shorter"):
            FETCH.fetch(self.output, self.lock)
        self.assertEqual(list(self.output.iterdir()), [])
        with self.network(), patch.object(FETCH, "MAX_SQLITE_BYTES", 1), self.assertRaisesRegex(ValueError, "exceeds"):
            FETCH.fetch(self.output, self.lock)
        self.assertEqual(list(self.output.iterdir()), [])

    def test_missing_digest_and_mismatched_commit_fail_before_publishing(self):
        with self.network(commit="0" * 40), self.assertRaisesRegex(ValueError, "matching full commit"):
            FETCH.fetch(self.output, self.lock)
        self.release["assets"][0]["digest"] = None
        with self.network(), self.assertRaisesRegex(ValueError, "no GitHub SHA-256"):
            FETCH.fetch(self.output, self.lock)
        self.assertFalse(self.output.exists())

    def test_only_the_named_sqlite_member_is_extracted(self):
        archive = self.root / "input.zip"
        archive.write_bytes(self.archive_bytes(extra="../../outside"))
        destination = self.root / "result.sqlite"
        FETCH.extract_sqlite(archive, destination)
        self.assertEqual(destination.read_bytes(), self.sqlite)
        self.assertFalse((self.root.parent / "outside").exists())
        with warnings.catch_warnings():
            warnings.simplefilter("ignore", UserWarning)
            archive.write_bytes(self.archive_bytes(extra=FETCH.SQLITE_MEMBER))
        with self.assertRaisesRegex(ValueError, "exactly one"):
            FETCH.extract_sqlite(archive, self.root / "duplicate.sqlite")

    def test_a_sqlite_member_cannot_be_a_symlink(self):
        archive = self.root / "link.zip"
        member = zipfile.ZipInfo(FETCH.SQLITE_MEMBER)
        member.create_system = 3
        member.external_attr = (stat.S_IFLNK | 0o777) << 16
        with zipfile.ZipFile(archive, "w") as output:
            output.writestr(member, "../../outside")
        with self.assertRaisesRegex(ValueError, "not a file"):
            FETCH.extract_sqlite(archive, self.root / "result.sqlite")

    def test_migrations_must_be_a_real_table_with_timestamp_ids(self):
        view = self.root / "view.sqlite"
        with closing(sqlite3.connect(view)) as connection, connection:
            connection.execute("CREATE TABLE source (id TEXT)")
            connection.execute("CREATE VIEW migrations AS SELECT id FROM source")
        with self.assertRaisesRegex(ValueError, "ordinary migrations table"):
            FETCH.migration_fingerprint(view)
        malformed = self.root / "malformed.sqlite"
        with closing(sqlite3.connect(malformed)) as connection, connection:
            connection.execute("CREATE TABLE migrations (id INTEGER)")
            connection.execute("INSERT INTO migrations (id) VALUES (1)")
        with self.assertRaisesRegex(ValueError, "14-digit text"):
            FETCH.migration_fingerprint(malformed)
        missing = self.root / "missing.sqlite"
        with self.assertRaises(sqlite3.Error):
            FETCH.migration_fingerprint(missing)
        self.assertFalse(missing.exists())

    def test_lock_refuses_extra_fields_and_invalid_shapes(self):
        valid = FETCH.snapshot_lock(COMMIT, MIGRATIONS)
        for invalid in [[], {}, {**valid, "sha256": "0" * 64}, {**valid, "commit": None},
                        {**valid, "format_version": True}, {**valid, "migrations": []}]:
            with self.subTest(invalid=invalid):
                FETCH.write_json(self.lock, invalid)
                with self.assertRaisesRegex(ValueError, "invalid vmangos snapshot lock"):
                    FETCH.read_lock(self.lock)


if __name__ == "__main__":
    unittest.main()
