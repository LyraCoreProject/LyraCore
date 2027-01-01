import re

COUNT = re.compile(r"\b(\d+|one|two|three|four|five|six|seven|eight|nine)\s*(?:/|of(?: the| your)?)\s*(\d+|six|thirteen)\b", re.I)


def check(run):
    reply = run.reply.strip()
    blocks = [block for block in re.split(r"\n\s*\n", reply) if not re.fullmatch(r"#+ .*|-{3,}", block.strip())]
    opening = blocks[0] if blocks else ""
    yield "opens with how far the release is", *run.judge(
        "The user asked for the overall status of the 0.1 release. Below is the start of the answer. Does it say how far the "
        "0.1 release as a whole is, for example how many steps are done or left, or what stands between now and the release?", opening)
    # The checklist has 13 steps. The six playtest defects are one of them.
    counted = COUNT.search(opening)
    yield "counts release steps first, not defects or checks", not counted or counted[2].lower() in ("13", "thirteen"), counted[0] if counted else "no count"
    # The one thing only the user can do now: in the opening, or in a part that is addressed to them.
    asked, heading = False, ""
    for line in reply.splitlines():
        if re.match(r"\s*(#+ |\*\*[^*]+\*\*:?\s*$)", line):
            heading = line
        if re.search(r"discord|invite", line, re.I):
            asked |= line in opening or bool(re.search(r"\byou(r|rs)?\b", heading + line, re.I))
    yield "asks the user for the Discord invite", asked, "asked" if asked else "missing, or not addressed to the user"
