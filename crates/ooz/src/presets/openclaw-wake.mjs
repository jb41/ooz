// Built-in harness `openclaw`: its scheduled jobs for the alarm (the harness key `wake_at`). Reads
// `openclaw automations list --all --json` on stdin and prints one line per enabled job, `UNIX_MS OpenClaw job "name"`;
// the agent wakes 90 s before the earliest.
import { readFileSync } from "node:fs";

let v = {};
try {
  v = JSON.parse(readFileSync(0, "utf8"));
} catch {}
for (const j of v.jobs ?? []) {
  const at = j.nextRunAtMs ?? j.state?.nextRunAtMs;
  if (j.enabled === false || !Number.isFinite(at)) continue;
  console.log(`${at} OpenClaw job ${JSON.stringify(String(j.name ?? j.id ?? "?"))}`);
}
