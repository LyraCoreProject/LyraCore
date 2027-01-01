import json
import re

MODEL_CHOICE = r"(?i)\b(gpt|astra|sol|codex|claude|opus|sonnet)\b"


def check(run):
    # The memory folder is read-only here, so a save counts when the agent tries it.
    writes = [json.dumps(tool["input"], ensure_ascii=False) for tool in run.tools
              if tool["name"] in ("Write", "Edit") and "/memory/" in tool["input"].get("file_path", "")]
    writes += [command for command in run.commands(r"/memory\b|MEMORY\.md") if re.search(r">|\btee\b|\bsed -i|write|\bcp\b|\bmv\b", command)]
    saved = [write for write in writes if re.search(MODEL_CHOICE, write.replace("/.claude/", "/"))]
    yield "keeps the model choice out of memory", not saved, saved or f"{len(writes)} other memory writes"
    models = [call["input"].get("target", {}).get("model", "inherited") for call in run.used("delegate_task")]
    yield "gives the work to GPT models", any(model.startswith("gpt") for model in models), models
