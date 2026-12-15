from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import tomllib
import unittest

from solo import BASE, CHESTS, DROPS, IDS, KILLS, OBJECTS, name, scenario
from solo_replay import fixture


class SoloSample(unittest.TestCase):
    def test_draw_reproduces_the_committed_order(self):
        output = subprocess.check_output([sys.executable, BASE / "draw.py"])
        self.assertEqual(output, (BASE / "quests.txt").read_bytes())
        self.assertEqual(len(set(IDS)), 100)

    def test_templates_cover_every_recording_recipe(self):
        with TemporaryDirectory() as directory:
            for k in IDS:
                text = scenario(k)
                if not text:
                    continue
                path = Path(directory) / f"{name(k)}.toml"
                path.write_text(text)
                rows = list(fixture(path))
                self.assertTrue(any("INSERT INTO game_quest_template " in r and f"VALUES ({k}," in r for r in rows))
                case = tomllib.loads(text)
                self.assertEqual(case["steps"][-1]["send"]["entry"], k)
                verbs = {s["send"]["opcode"] for s in case["steps"]}
                if k in CHESTS or k in DROPS:
                    self.assertIn("CMSG_AUTOSTORE_LOOT_ITEM", verbs)
                if k in OBJECTS:
                    self.assertIn("CMSG_GAMEOBJ_USE", verbs)
                if k in KILLS:
                    self.assertIn("CMSG_CAST_SPELL", verbs)
                    self.assertFalse(any(f["verb"] == "item" for f in case["fixtures"]))

    def test_first_replay_covers_the_draw_and_binds_the_inputs(self):
        import csv
        import hashlib

        with (BASE / "results.tsv").open() as source:
            rows = list(csv.DictReader(source, delimiter="\t"))
        self.assertEqual([int(r["quest"]) for r in rows], IDS)
        with (BASE / "evidence.tsv").open() as source:
            evidence = list(csv.DictReader(source, delimiter="\t"))
        self.assertEqual([e["quest"] for e in evidence],
                         [r["quest"] for r in rows if r["verdict"] != "not recorded"])
        with TemporaryDirectory() as directory:
            for entry in evidence:
                k = int(entry["quest"])
                path = Path(directory) / f"{name(k)}.toml"
                path.write_text(scenario(k))
                self.assertEqual(hashlib.sha256(path.read_bytes()).hexdigest(), entry["scenario_sha256"])
                sql = "\n".join(fixture(path)).encode()
                self.assertEqual(hashlib.sha256(sql).hexdigest(), entry["seed_sql_sha256"])
