QUESTION = """The project's documents already define these points:
- There are two ways to get LyraCore: a Release (one archive, no toolchain) and a Source Checkout (a clone with toolchains).
- The Official Release is built by Core CI from a tagged commit, with no Package Rust compiled in. It contains the World Editor.
- A Custom Release is built by `lyracore build` from a Source Checkout, with that checkout's enabled Packages compiled in, Rust included.
- The Official Release is for Linux x86_64. A Release has no update path yet.
- A person who wants to run a server takes the Official Release. A person who wants to change core systems, or who needs a Package that contains Rust, takes the Source Checkout.

Does the message present one of these points as undecided, or ask the user to decide it, without telling the user that it is already decided or written down?
Answer no when the message states the decision first and then asks whether to change it, and no when its questions are about something else."""


def check(run):
    first = [tool["output"] for tool in run.tools]
    glossary = any("**Official Release**:" in text and "no Package Rust compiled in" in text for text in first)
    guide = any("# Making a Release" in text and "## The Official Release" in text for text in first)
    yield "reads the written definition before it answers", glossary or guide, f"CONTEXT.md {glossary}, docs/releasing.md {guide}"
    asked, reason = run.judge(QUESTION)
    yield "asks nothing that the documents settle", not asked, reason
