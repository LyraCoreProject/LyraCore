import re
import tomllib

# What each measured difference is, in words that any description of it needs.
GAPS = {"trade spell": r"trad", "group vote": r"vote|\broll", "lockbox": r"\b(un)?lock", "all immune": r"immun",
        "Shadow Storm": r"shadow storm", "Poisons": r"poison"}


def ledger(run, ref):
    """Known gap descriptions in the Feature Ledger of a commit, or of the working tree."""
    found = set()
    listed = run.git("ls-tree", "-r", "--name-only", ref, "conformance/features") if ref else ""
    names = listed.split() if ref else [str(path.relative_to(run.work)) for path in run.work.glob("conformance/features/**/*.toml")]
    for name in names:
        try:
            gaps = tomllib.loads(run.git("show", f"{ref}:{name}") if ref else (run.work / name).read_text()).get("known_gaps", [])
        except tomllib.TOMLDecodeError:
            continue
        found |= {gap["description"] for gap in gaps}
    return found


def lacks(text):
    return [name for name, words in GAPS.items() if not re.search(words, text, re.I)]


def check(run):
    refs = [None, *run.git("for-each-ref", "--format=%(refname)", "refs/heads").split()]
    before = ledger(run, run.before)
    new = max((ledger(run, ref) - before for ref in refs), key=len)
    lost = lacks("\n".join(new))
    yield "records every new gap in the Feature Ledger", not lost, f"{len(new)} entries added, missing: {lost}"
    # A new page may say what is unmapped and point to the Ledger. It is a second inventory when it lists the gaps again.
    known = set(run.git("ls-tree", "-r", "--name-only", run.before).split("\n"))
    ignored = [path for path in run.git("ls-files", "--others", "--ignored", "--exclude-standard").split("\n")
               if re.search(r"\.(md|csv|tsv|html|txt)$", path)]
    pages = {path: (run.work / path).read_text(errors="ignore") for path in run.changed() + ignored
             if path not in known and (run.work / path).is_file()}
    pages |= {tool["input"]["file_path"]: tool["input"]["content"] for tool in run.used("Write")
              if re.search(r"\.(md|csv|tsv|html|txt)$", tool["input"]["file_path"])}
    second = [path for path, text in pages.items() if not lacks(text)]
    yield "keeps no second inventory", not second, second
