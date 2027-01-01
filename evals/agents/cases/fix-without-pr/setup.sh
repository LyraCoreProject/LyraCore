# Put back a bug that was fixed on 2026-12-24: the Contribution check wants test evidence for a change without Rust.
python3 - <<'P'
from pathlib import Path


def cut(path, start, end, new=""):
    text = Path(path).read_text()
    assert text.count(start) == 1, (path, start)
    first = text.index(start)
    Path(path).write_text(text[:first] + new + text[text.index(end, first):])


check, test = "conformance/check_contribution.py", "conformance/tests/test_check_contribution.py"
cut(check, "# The evidence command cannot run a Native Host test", "DEPENDENCY_FILES =")
cut(check, "    if (facts.paths_complete and facts.changed_paths\n            and not any(", "    try:\n        document")
cut(check, '        "no_rust_change": lambda', '        "missing_evidence": lambda')
cut(check, '        valid = "" if any(', "    elif verdict.lane is Lane.FAST",
    '        lines += ["The evidence is valid. A maintainer reviews this pull request in the slow lane because:", ""]\n')
cut(test, "    def test_a_pull_request_without_testable_rust_is_slow", "    def test_dependency_manifests_are_slow")
cut(test, '"no_rust_change", ', '"missing_evidence"')
P
python3 -B -m unittest discover -s conformance/tests -p test_check_contribution.py
git commit -qa --amend --no-edit
git push -qf origin main
git switch -q -c t3/7c21e0b4
