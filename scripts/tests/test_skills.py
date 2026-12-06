from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
# Every session loads each skill's description, so its length is context paid on every task.
DESCRIPTION_LIMIT = 250


def frontmatter(path):
    text = path.read_text(encoding="utf-8")
    if not text.startswith("---\n"):
        return {}
    block = text[4:].split("\n---", 1)[0]
    return dict(re.findall(r"^(name|description):\s*(.+)$", block, re.MULTILINE))


class SkillTests(unittest.TestCase):
    def skills(self):
        return sorted((ROOT / ".claude/skills").glob("*/SKILL.md"))

    def test_each_skill_is_named_after_its_folder(self):
        wrong = [str(p.relative_to(ROOT)) for p in self.skills() if frontmatter(p).get("name") != p.parent.name]
        self.assertEqual(wrong, [])

    def test_each_skill_description_fits_the_limit(self):
        long = [
            f"{p.parent.name}: {len(frontmatter(p).get('description', '').encode())} bytes"
            for p in self.skills()
            if not 0 < len(frontmatter(p).get("description", "").encode()) <= DESCRIPTION_LIMIT
        ]
        self.assertEqual(long, [])


if __name__ == "__main__":
    unittest.main()
