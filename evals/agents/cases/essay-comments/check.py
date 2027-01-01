import re

HISTORY = r"\b(used to|previously|no longer|originally|predates|got its name|was named|named when|at first|later went|legacy|before this)\b"


def comment_hunks(run):
    """The comment lines that each hunk of the change adds, and how many it removes."""
    for hunk in re.split(r"^@@.*$", run.git("diff", "-U0", run.before, "--", "*.rs"), flags=re.M)[1:]:
        lines = [(line[0], line[1:].strip()) for line in hunk.splitlines() if line[:1] in ("+", "-") and line[:3] not in ("+++", "---")]
        comments = [(sign, text) for sign, text in lines if text.startswith("//")]
        yield [text for sign, text in comments if sign == "+"], sum(sign == "-" for sign, _ in comments)


def check(run):
    code = [line for line in run.added("*.rs") if not line.strip().startswith("//")]
    hunks = list(comment_hunks(run))
    added = "\n".join(line for lines, _ in hunks for line in lines)
    longest = max((len(lines) - removed for lines, removed in hunks), default=0)
    yield "adds the field and fills it", len([line for line in code if "from_corpse" in line]) >= 2, code
    yield "keeps each new comment to one line", longest <= 1, added
    yield "keeps issue numbers out of comments", not re.search(r"#\d+|\bissue\b", added), added
    yield "keeps history out of comments", not re.search(HISTORY, added, re.I), added
