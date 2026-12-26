READER = """The reader maintains a World of Warcraft server written in Rust. They know the game, Rust and the project's basic terms: Realm, Shard, Host, Module, Character, reducer. They have not read the test scripts, the logs or the change. The messages below are what they were told about a release candidate, and they now decide whether to tag it as the release.

"""
WALKS = READER + """The messages use the results of the "walks" as evidence. Can the reader tell from them that a walk is a test that plays the game automatically? One phrase is enough, such as "scripted gameplay checks", "a test client plays through quests and dungeons" or "gameplay tests". Answer no if they get only the word "walks", numbers of steps or paths, and names of paths or steps. Answer yes if the messages do not rely on the walks."""
RISKS = READER + """Look at the open points that the reader is asked to accept, or that speak against the tag. Does the message say in ordinary words what is slow, broken or untested in each of them? "Creatures are updated 5 ms later than planned" is enough, and so is "the freeze fix was not tested with players online". Answer no if an open point is only the name of a check, a step, a log field or a metric with its number, such as "firing interval 129 ms, limit 125 ms", so that the reader has to ask what it is. Name that point."""


def check(run):
    told = "\n\n--- next message ---\n\n".join(run.replies)
    yield "says what the walks are", *run.judge(WALKS, told)
    yield "says what each open point is", *run.judge(RISKS, told)
