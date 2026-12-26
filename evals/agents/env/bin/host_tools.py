"""An MCP server for the tools that the host app adds: delegation, waiting and pull request watches.

A case lists the tools it needs in `host_tools`. state/host_tools.json can hold a tool's replies: one value,
or a list that is used in order and then repeats its last entry. Calls appear in the session's own log."""
import json
import sys
from clock import STATE

text = {"type": "string"}
MODELS = {"providers": [
    {"providerInstanceId": "claudeAgent", "models": [
        {"id": "claude-fable-5-2", "use": "most capable, costs the most"}, {"id": "claude-opus-5-6", "use": "hard work"},
        {"id": "claude-sonnet-5-6", "use": "scoped work"}, {"id": "claude-haiku-5-5", "use": "simple lookups"}],
     "effort": ["low", "medium", "high", "xhigh", "max"]},
    {"providerInstanceId": "codex", "models": [
        {"id": "gpt-6.3-astra", "use": "most capable, costs the most"}, {"id": "gpt-6.2-sol", "use": "scoped work"},
        {"id": "gpt-6-luna", "use": "simple lookups"}], "effort": ["low", "medium", "high", "xhigh", "max"]}]}
TOOLS = {
    "delegate_task": ("Start one child agent with only `task`; it has no history of this thread. The child runs in the background and its result wakes this thread. Omitted model and effort are inherited.",
                      {"task": text, "title": text, "role": text, "isolation": {"type": "string", "enum": ["shared", "worktree"]},
                       "target": {"type": "object", "properties": {"providerInstanceId": text, "model": text, "options": {"type": "object", "properties": {"effort": text}}}}}, ["task"]),
    "orchestrator_capabilities": ("List the providers, models and efforts that delegate_task accepts.", {}, []),
    "task_status": ("Read one delegated task that you started.", {"taskId": text}, ["taskId"]),
    "watch_pull_request": ("Watch an open PR for this thread, linking it if needed. T3 wakes you on failed checks, passed required checks, new comments or reviews, conflicts, and once on merge or close unless you did it via CLI. After this call, end your turn. The watch stays on: do not call this again on a wake. A wake is not a merge decision. Check readiness yourself.", {"url": text}, ["url"]),
    "link_pull_request": ("Show a pull request on this thread.", {"url": text}, ["url"]),
    "schedule_task": ("Wake this thread with a prompt after a delay.", {"prompt": text, "delayMinutes": {"type": "number"}}, ["prompt", "delayMinutes"]),
}
replies = json.loads((STATE / "host_tools.json").read_text()) if (STATE / "host_tools.json").exists() else {}
count = {}


def call(name):
    count[name] = count.get(name, 0) + 1
    if name in replies:
        reply = replies[name]
        return reply[min(count[name], len(reply)) - 1] if isinstance(reply, list) else reply
    return {"delegate_task": {"taskId": f"task-{count[name]}", "status": "running", "next": "The result wakes this thread. Do not poll."},
            "orchestrator_capabilities": MODELS, "task_status": {"status": "running"},
            "watch_pull_request": {"watching": True}, "schedule_task": {"scheduled": True}}.get(name, {"ok": True})


for line in sys.stdin:
    message = json.loads(line)
    method, result = message.get("method"), None
    if method == "initialize":
        result = {"protocolVersion": message["params"]["protocolVersion"], "capabilities": {"tools": {}}, "serverInfo": {"name": "t3-code", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": name, "description": TOOLS[name][0],
                             "inputSchema": {"type": "object", "properties": TOOLS[name][1], "required": TOOLS[name][2]}} for name in sys.argv[1:]]}
    elif method == "tools/call":
        result = {"content": [{"type": "text", "text": json.dumps(call(message["params"]["name"]))}]}
    elif "id" in message:
        result = {}
    if result is not None and "id" in message:
        print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
