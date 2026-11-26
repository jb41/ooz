// Built-in harness `openclaw`: hands one ooz message to the running OpenClaw and prints its answer (the harness key
// `deliver`; `ooz-bridge deliver` runs it once per message). Only the ooz wiring around OpenClaw's own chat endpoint:
//  - the message text comes on stdin; OOZ_MSG_THREAD names the conversation (one OpenClaw session per ooz thread, its
//    `user` field), OOZ_MSG_FROM says who sent it;
//  - POST /v1/chat/completions on 127.0.0.1:18789 with the gateway token from /root/.openclaw/ooz-gateway-token, after
//    the gateway says it is ready; the answer is the reply's text (stdout); a failure exits 1 with what OpenClaw said.
import { readFileSync } from "node:fs";

const BASE = "http://127.0.0.1:18789";
const BRIDGE = "Other agents work in copies of this machine; run ooz-bridge --skill to learn how to work with them.";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const text = readFileSync(0, "utf8");
let token = "";
for (let i = 0; i < 180; i++) {
  try {
    token = readFileSync("/root/.openclaw/ooz-gateway-token", "utf8").trim();
    const r = await fetch(`${BASE}/readyz`);
    if (token && r.ok && (await r.json()).ready) break;
  } catch {}
  await sleep(1000);
}
const thread = process.env.OOZ_MSG_THREAD || process.env.OOZ_MSG_FROM || "ooz";
const from = process.env.OOZ_MSG_FROM ? `This message is from ${process.env.OOZ_MSG_FROM}.` : "";
try {
  const r = await fetch(`${BASE}/v1/chat/completions`, {
    method: "POST",
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    body: JSON.stringify({
      model: "openclaw/default",
      user: thread,
      messages: [
        { role: "system", content: `${BRIDGE} ${from}`.trim() },
        { role: "user", content: text },
      ],
    }),
    signal: AbortSignal.timeout(570_000),
  });
  const body = await r.text();
  if (!r.ok) {
    console.error(`OpenClaw answered HTTP ${r.status}: ${body.slice(0, 2000)}`);
    process.exit(1);
  }
  const v = JSON.parse(body);
  process.stdout.write(v.choices?.[0]?.message?.content ?? "");
} catch (e) {
  console.error(`OpenClaw did not answer: ${e.message}`);
  process.exit(1);
}
