"""Two model calls through the ooz proxy: a streamed one that should call the bash tool, then the tool result.

OPENAI_BASE_URL and OPENAI_API_KEY are set by the daemon for every harness (the proxy and the session token)."""
import json
import os
import urllib.request

BASE = os.environ["OPENAI_BASE_URL"].rstrip("/")
KEY = os.environ["OPENAI_API_KEY"]
TOOLS = [{"type": "function", "function": {"name": "bash", "description": "Run a shell command.",
          "parameters": {"type": "object", "properties": {"command": {"type": "string"}}, "required": ["command"]}}}]


def call(messages, stream):
    body = json.dumps({"model": "any", "messages": messages, "tools": TOOLS, "stream": stream, "max_tokens": 400}).encode()
    req = urllib.request.Request(f"{BASE}/chat/completions", body,
                                 {"Authorization": f"Bearer {KEY}", "Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=120) as r:
        if not stream:
            return json.load(r)["choices"][0]["message"]
        msg = {"role": "assistant", "content": "", "tool_calls": []}
        for line in r:
            line = line.decode().strip()
            if not line.startswith("data:") or line.endswith("[DONE]"):
                continue
            chunk = json.loads(line[5:])
            if not chunk.get("choices"):
                continue
            d = chunk["choices"][0].get("delta", {})
            msg["content"] += d.get("content") or ""
            for tc in d.get("tool_calls") or []:
                while len(msg["tool_calls"]) <= tc.get("index", 0):
                    msg["tool_calls"].append({"id": "", "type": "function", "function": {"name": "", "arguments": ""}})
                t = msg["tool_calls"][tc.get("index", 0)]
                t["id"] = tc.get("id") or t["id"]
                t["function"]["name"] += (tc.get("function") or {}).get("name") or ""
                t["function"]["arguments"] += (tc.get("function") or {}).get("arguments") or ""
        return msg


messages = [{"role": "system", "content": "You are a terse assistant with a bash tool."},
            {"role": "user", "content": "Use the bash tool to run `echo pong`, then tell me what it printed."}]
first = call(messages, stream=True)
print("call 1:", json.dumps(first)[:300])
messages.append(first)
for tc in first["tool_calls"]:
    messages.append({"role": "tool", "tool_call_id": tc["id"], "content": "pong"})
if not first["tool_calls"]:
    messages.append({"role": "user", "content": "(no tool call was made) Say pong."})
second = call(messages, stream=False)
print("call 2:", (second.get("content") or "")[:300])
