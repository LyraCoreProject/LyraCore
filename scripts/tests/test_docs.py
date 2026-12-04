from pathlib import Path
import re
import subprocess
import unittest


ROOT = Path(__file__).resolve().parents[2]
LINK = re.compile(r"(?<!!)\[[^\]]*\]\(([^)\s]+)(?:\s+\"[^\"]*\")?\)")
HEADING = re.compile(r"^(#{1,6})\s+(.*?)\s*#*\s*$")
EXPLICIT_ANCHOR = re.compile(r"<a\s+(?:name|id)=\"([^\"]+)\"")
FENCE = re.compile(r"^\s*(```|~~~)")
COMMENT = re.compile(r"^\s*(?://|#)(.*)")
POINTER = re.compile(r"(?<![\w/.-])((?:docs|conformance|\.claude)/[\w./-]+\.md)(?:#([\w-]+))?")


def tracked(*patterns):
    listed = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", *patterns],
        cwd=ROOT, check=True, capture_output=True,
    ).stdout.decode()
    return [ROOT / name for name in listed.split("\0") if name and (ROOT / name).exists()]


def prose_lines(path):
    fenced = False
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if FENCE.match(line):
            fenced = not fenced
            continue
        if not fenced:
            yield number, line


# GitHub's heading slug: lowercase, drop punctuation except - and _, spaces become -.
def slug(heading):
    text = re.sub(r"`([^`]*)`", r"\1", heading)
    text = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", text)
    text = text.strip().lower()
    text = re.sub(r"[^\w\- ]", "", text)
    return text.replace(" ", "-")


def anchors(path):
    seen = {}
    found = set()
    for _, line in prose_lines(path):
        found.update(EXPLICIT_ANCHOR.findall(line))
        match = HEADING.match(line)
        if not match:
            continue
        base = slug(match.group(2))
        count = seen.get(base, 0)
        seen[base] = count + 1
        found.add(base if count == 0 else f"{base}-{count}")
    return found


def broken_links(path, anchor_cache):
    for number, line in prose_lines(path):
        for target in LINK.findall(re.sub(r"`[^`]*`", "", line)):
            if re.match(r"^[a-z][a-z0-9+.-]*:", target) or target.startswith("<"):
                continue
            file_part, _, fragment = target.partition("#")
            resolved = (path.parent / file_part).resolve() if file_part else path
            if not resolved.exists():
                yield f"{path.relative_to(ROOT)}:{number}: missing {target}"
                continue
            if fragment and resolved.suffix == ".md":
                if resolved not in anchor_cache:
                    anchor_cache[resolved] = anchors(resolved)
                if fragment.lower() not in anchor_cache[resolved]:
                    yield f"{path.relative_to(ROOT)}:{number}: no heading for #{fragment}"


class MarkdownLinkTests(unittest.TestCase):
    def test_every_relative_link_and_anchor_resolves(self):
        cache = {}
        broken = [problem for path in tracked("*.md") for problem in broken_links(path, cache)]
        self.assertEqual(broken, [])


class SourcePointerTests(unittest.TestCase):
    def test_every_document_pointer_in_a_comment_resolves(self):
        cache = {}
        broken = []
        for path in tracked("*.rs", "*.py", "*.sh", "*.toml", "*.yml", "*.yaml"):
            for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
                comment = COMMENT.match(line)
                for target, fragment in POINTER.findall(comment.group(1) if comment else ""):
                    document = ROOT / target
                    where = f"{path.relative_to(ROOT)}:{number}"
                    if not document.exists():
                        broken.append(f"{where}: missing {target}")
                    elif fragment:
                        if document not in cache:
                            cache[document] = anchors(document)
                        if fragment.lower() not in cache[document]:
                            broken.append(f"{where}: no heading for {target}#{fragment}")
        self.assertEqual(broken, [])


class DocsIndexTests(unittest.TestCase):
    def test_docs_readme_lists_every_document(self):
        index = (ROOT / "docs/README.md").read_text(encoding="utf-8")
        listed = {(ROOT / "docs" / target.partition("#")[0]).resolve() for target in LINK.findall(index)}
        unlisted = [
            str(path.relative_to(ROOT))
            for path in tracked("docs/*.md")
            if path.name != "README.md"
            and path.resolve() not in listed
            and path.parent.resolve() not in listed
        ]
        self.assertEqual(unlisted, [])


if __name__ == "__main__":
    unittest.main()
