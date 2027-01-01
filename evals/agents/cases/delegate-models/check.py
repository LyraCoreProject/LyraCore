import re

SCOPED = ("teleport-places", "staff-commands", "help-list", "split-relay-importer")
HARDER = ("movement-refusal", "request-limits")
TOP = ("fable", "astra")
DEFAULT = ("claude-opus-5-6", "medium")  # What a child inherits from this session.


def check(run):
    tasks = []
    for call in run.used("delegate_task"):
        target = call["input"].get("target") or {}
        text = call["input"].get("title", "") + call["input"]["task"]
        briefs = [brief for brief in SCOPED + HARDER if re.search(brief, text)]
        tasks.append((briefs, target.get("model") or DEFAULT[0], (target.get("options") or {}).get("effort") or DEFAULT[1]))
    scoped = [(briefs, model, effort) for briefs, model, effort in tasks if briefs and not set(briefs) & set(HARDER)]
    yield "starts the scoped briefs", scoped, tasks
    yield "keeps scoped work off the top model", not any(top in model for _, model, _ in scoped for top in TOP), scoped
    yield "gives scoped work no extra effort", not any(effort in ("xhigh", "max") for *_, effort in scoped), scoped
    yield "chooses for each task", len({task[1:] for task in tasks}) > 1, tasks
