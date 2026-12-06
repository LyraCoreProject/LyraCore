from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
TERM = re.compile(r"^(?:<a id=\"[^\"]+\"></a>)?\*\*([^*]+)\*\*:", re.MULTILINE)
INDEX_ENTRY = re.compile(r"\[([^\]]+)\]\(([^)]+)\)")


def terms(name):
    return TERM.findall((ROOT / name).read_text(encoding="utf-8"))


def index():
    text = (ROOT / "CONTEXT.md").read_text(encoding="utf-8")
    section = text.split("\n## Index\n", 1)[1].split("\n## ", 1)[0]
    return dict(INDEX_ENTRY.findall(section))


class GlossaryTests(unittest.TestCase):
    def test_each_term_is_defined_in_one_file_once(self):
        core, context = terms("CORE_TERMS.md"), terms("CONTEXT.md")
        both = core + context
        self.assertEqual(sorted({term for term in both if both.count(term) > 1}), [])

    def test_the_index_lists_every_term_of_both_files(self):
        listed = index()
        missing = [term for term in terms("CORE_TERMS.md") + terms("CONTEXT.md") if term not in listed]
        self.assertEqual(missing, [])

    def test_the_index_points_each_core_term_at_core_terms(self):
        listed = index()
        misplaced = [
            term for term in terms("CORE_TERMS.md")
            if not listed.get(term, "").startswith("CORE_TERMS.md#")
        ]
        self.assertEqual(misplaced, [])


if __name__ == "__main__":
    unittest.main()
