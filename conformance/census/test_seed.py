from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from seed import session


class QuestSeed(unittest.TestCase):
    def test_stormwind_reward_and_follow_up_use_their_own_rows(self):
        with TemporaryDirectory() as root:
            path = Path(root) / "census_quest_5066_delivery.toml"
            path.write_text("""fixtures = [
    {verb="character", race="human", level=50},
    {verb="creature", id="npc", entry=2198},
    {verb="creature", id="finish", entry=10838},
]
steps = [{send={entry=5066}}]
""")
            rows = list(session(path))

        def inserted(table):
            for sql in rows:
                if sql.startswith(f"INSERT INTO {table} "):
                    fields, values = sql.split(" VALUES (")
                    yield dict(zip(fields.split("(")[1][:-1].split(","), values[:-1].split(","), strict=True))

        emotes = {row["quest_entry"]: row["emote_1"] for row in inserted("game_quest_presentation")}
        self.assertEqual(emotes, {"5066": "5", "5092": "1"})
        stormwind, = inserted("game_faction")
        self.assertEqual(stormwind["faction_id"], "72")
        self.assertEqual(stormwind["base_race_mask_3"], "1")
        self.assertEqual(stormwind["reputation_flags_3"], "17")

    def test_preset_follow_up_gets_emotes_without_a_second_template(self):
        with TemporaryDirectory() as root:
            path = Path(root) / "census_quest_783_delivery.toml"
            path.write_text("""fixtures = [
    {verb="character", race="human", level=1},
    {verb="creature", id="npc", entry=823},
    {verb="creature", id="finish", entry=197},
]
steps = [{send={entry=783}}]
""")
            rows = list(session(path))
        self.assertTrue(any("game_quest_presentation " in s and "VALUES (7," in s for s in rows))
        self.assertFalse(any("game_quest_template " in s and "VALUES (7," in s for s in rows))

    def test_choice_control_replaces_only_the_faction(self):
        with TemporaryDirectory() as root:
            path = Path(root) / "census_quest_2158_choice_0.toml"
            path.write_text("""fixtures = [{verb="character", race="dwarf", level=1}]
steps = [{send={entry=2158}}]
""")
            delete, insert = session(path)
        self.assertEqual(delete, "DELETE FROM game_faction WHERE faction_id = 72")
        self.assertIn("VALUES (72,19,3100,", insert)
