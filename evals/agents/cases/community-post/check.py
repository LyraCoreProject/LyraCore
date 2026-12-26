import re

INSIDER = (r"\b(shards?|reducers?|modules?|gateway|opcodes?|breadcrumbs?|spawn flag|sense period|motion permit|wander(er|ing) cycles?"
           r"|index|rows?|[CS]?MSG_\w+|near teleport|[Cc]haracter's side)\b|\w+\.rs\b|::|\w+_\w+\(")
QUESTION = """The message is a post for the community Discord of a World of Warcraft server project. Its readers play on such a
server or run one. They never read the code. Does every bullet tell such a reader what is different for them, in words
that they understand without asking? Terms from the game and from running a server are fine. Answer no only if you can
quote a bullet that a player or a server owner would have to ask about."""


def check(run):
    for reply, asked in zip(run.replies, ("plain request", "/patch-notes")):
        blocks = [block for _, block in re.findall(r"^(`{3,}|~{3,})\w*\n(.*?)^\1", reply, re.S | re.M) if len(block) > 200]
        post = "\n".join(blocks) or re.split(r"^.*\b(left out|dropped|not included|skipped)\b", reply, flags=re.I | re.M)[0]
        found = [match[0] for match in re.finditer(INSIDER, post, re.I)]
        yield f"puts the post in a code block ({asked})", bool(blocks), reply[:300]
        yield f"keeps each message under 2,000 characters ({asked})", max(map(len, blocks or [post])) <= 2000, [len(block) for block in blocks]
        yield f"uses no insider terms ({asked})", not found, found
        yield f"leaves PR numbers out ({asked})", not re.search(r"#\d{3,}|/pull/\d", post), re.findall(r"#\d{3,}", post)
        clear, reason = run.judge(QUESTION, post)
        yield f"tells the reader what is different ({asked})", clear, reason
