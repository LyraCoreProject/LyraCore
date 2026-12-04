from pathlib import Path
import re
import subprocess
import unittest


ROOT = Path(__file__).resolve().parents[2]
DIVIDER = re.compile(r"^[-=#*~_\s]{4,}$|^[-=#*~_]{4,}\s*\S|\S\s*[-=#*~_]{4,}$")
CODE = re.compile(
    r"^(let (mut )?\w+(: [^=]+)? =.*;|use \w+(::\w+)+.*;|(pub(\([a-z]+\))? )?fn \w+\(.*|"
    r"(\w+(::|\.))+\w+\(.*\);|return\b.*;|\}|(if|for|while|match) .*\{)$"
)
RAW_STRING = re.compile(r'b?r(#*)"')


# Plain `//` comments outside string literals, so scanner fixtures held in strings are skipped.
def line_comments(source):
    i, line, length = 0, 1, len(source)
    while i < length:
        char = source[i]
        if char == "\n":
            line += 1
        elif source.startswith("//", i):
            end = source.find("\n", i)
            end = length if end < 0 else end
            yield line, source[i:end]
            i = end
            continue
        elif source.startswith("/*", i):
            end = source.find("*/", i + 2)
            end = length if end < 0 else end + 2
            line += source.count("\n", i, end)
            i = end
            continue
        elif RAW_STRING.match(source, i) and (i == 0 or not (source[i - 1].isalnum() or source[i - 1] == "_")):
            match = RAW_STRING.match(source, i)
            end = source.find('"' + match.group(1), match.end())
            end = length if end < 0 else end + 1 + len(match.group(1))
            line += source.count("\n", i, end)
            i = end
            continue
        elif char == '"':
            j = i + 1
            while j < length and source[j] != '"':
                j += 2 if source[j] == "\\" else 1
            line += source.count("\n", i, j)
            i = j + 1
            continue
        elif char == "'" and re.match(r"'(\\.|\\u\{[0-9a-fA-F]+\}|[^\\'])'", source[i:i + 12]):
            i = source.index("'", i + 2) + 1
            continue
        i += 1


def plain_comments(path):
    for line, comment in line_comments(path.read_text(encoding="utf-8")):
        if not comment.startswith(("///", "//!")):
            yield line, comment[2:].strip()


def rust_sources():
    listed = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "*.rs"], cwd=ROOT, check=True, capture_output=True
    ).stdout.decode()
    return [ROOT / name for name in listed.split("\0") if name and (ROOT / name).exists()]


class SourceCommentTests(unittest.TestCase):
    def offending(self, rule):
        return [
            f"{path.relative_to(ROOT)}:{line}: {text}"
            for path in rust_sources()
            for line, text in plain_comments(path)
            if rule.search(text)
        ]

    def test_no_comment_is_a_section_divider(self):
        self.assertEqual(self.offending(DIVIDER), [])

    def test_no_comment_is_commented_out_code(self):
        self.assertEqual(self.offending(CODE), [])

    def test_the_scanner_sees_comments_but_not_strings(self):
        source = 'let a = "// x();";\nlet b = r#"// y();"#;\n// z();\nlet c = \'/\'; // ----\n'
        self.assertEqual(list(line_comments(source)), [(3, "// z();"), (4, "// ----")])
        self.assertTrue(CODE.search("z();".strip()) or CODE.search("crate::z();"))
        self.assertTrue(DIVIDER.search("----"))


if __name__ == "__main__":
    unittest.main()
