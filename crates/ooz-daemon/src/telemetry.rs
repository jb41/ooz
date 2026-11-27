//! Telemetry, step 1 (BACKLOG "Telemetry: where time, tokens and money go"): where a session's time, tokens and money
//! went, from what is recorded already. Each model call leaves one response entry whose `data` holds the call's
//! `latency_ms`, `ttft_ms`, usage and cost (the proxy measures them), and whose ID's time is when the call ended; the
//! session's start and stop records give its wall time. Computed when asked, nothing new is stored.

use ooz_types::Entry;
use serde_json::{Value, json};

/// The numbers of one session between `start_ms` and `end_ms` (now, for a running one).
pub fn session(entries: &[&Entry], start_ms: i64, end_ms: i64) -> Value {
    // One interval per model call: [end - latency, end].
    let mut calls: Vec<(i64, i64, &Entry)> = entries
        .iter()
        .filter_map(|e| {
            let lat = e.data.get("latency_ms")?.as_i64()?;
            let end = ooz_types::id_millis(&e.id)? as i64;
            Some((end - lat, end, *e))
        })
        .collect();
    calls.sort_by_key(|c| c.0);
    let wall_ms = (end_ms - start_ms).max(0);
    // Time inside model calls, with overlapping calls counted once.
    let mut model_ms = 0i64;
    let mut cur: Option<(i64, i64)> = None;
    for &(a, b, _) in &calls {
        cur = match cur {
            Some((x, y)) if a <= y => Some((x, y.max(b))),
            Some((x, y)) => {
                model_ms += y - x;
                Some((a, b))
            }
            None => Some((a, b)),
        };
    }
    if let Some((x, y)) = cur {
        model_ms += y - x;
    }
    // The longest stretch without a model call (tools, the harness, waiting), from the start to the end.
    let mut longest_gap = 0i64;
    let mut last_end = start_ms;
    for &(a, b, _) in &calls {
        longest_gap = longest_gap.max(a - last_end);
        last_end = last_end.max(b);
    }
    longest_gap = longest_gap.max(end_ms - last_end);
    let n = |e: &Entry, p: &str| {
        e.data
            .get("usage")
            .and_then(|u| u.pointer(p))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    let (mut tin, mut cached, mut out, mut usd) = (0u64, 0u64, 0u64, 0f64);
    for &(_, _, e) in &calls {
        tin += n(e, "/prompt_tokens");
        cached += n(e, "/prompt_tokens_details/cached_tokens");
        out += n(e, "/completion_tokens");
        usd += e
            .data
            .get("usage")
            .and_then(|u| u.get("cost"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
    }
    let mut latencies: Vec<i64> = calls.iter().map(|c| c.1 - c.0).collect();
    latencies.sort_unstable();
    let mut ttfts: Vec<i64> = calls
        .iter()
        .filter_map(|c| c.2.data.get("ttft_ms").and_then(Value::as_i64))
        .collect();
    ttfts.sort_unstable();
    let median = |v: &[i64]| (!v.is_empty()).then(|| v[v.len() / 2]);
    let slowest = calls.iter().max_by_key(|c| c.1 - c.0);
    let round = |x: f64, d: i32| (x * 10f64.powi(d)).round() / 10f64.powi(d);
    json!({
        "wall_s": wall_ms / 1000,
        "model_s": model_ms / 1000,
        "model_share": if wall_ms > 0 { round(model_ms as f64 / wall_ms as f64, 3) } else { 0.0 },
        "calls": calls.len(),
        "latency_ms_median": median(&latencies),
        "ttft_ms_median": median(&ttfts),
        "slowest": slowest.map(|c| json!({"ms": c.1 - c.0, "entry": c.2.id})),
        "longest_gap_s": longest_gap / 1000,
        "since_last_call_s": calls.last().map(|c| ((end_ms - c.1).max(0)) / 1000),
        "tokens": {"in": tin, "cached": cached, "out": out},
        "usd": round(usd, 6),
        "usd_per_hour": if wall_ms > 0 { round(usd * 3_600_000.0 / wall_ms as f64, 4) } else { 0.0 },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(
        id_ms: u64,
        latency: i64,
        ttft: i64,
        tin: u64,
        cached: u64,
        out: u64,
        cost: f64,
    ) -> Entry {
        let id = ulid::Ulid::from_parts(id_ms, 0).to_string();
        let data = json!({"latency_ms": latency, "ttft_ms": ttft,
                          "usage": {"prompt_tokens": tin, "completion_tokens": out, "cost": cost,
                                    "prompt_tokens_details": {"cached_tokens": cached}}});
        Entry {
            id,
            prev: None,
            by: "session:s".into(),
            msg: json!({"role": "assistant"}),
            data: data.as_object().unwrap().clone(),
        }
    }

    #[test]
    fn times_tokens_and_money() {
        let t0 = 1_800_000_000_000u64;
        // Calls end at +10 s (4 s long), +12 s (3 s, overlapping the first by 1 s), +40 s (5 s); the session ran 60 s.
        let es = [
            call(t0 + 10_000, 4_000, 800, 1000, 0, 100, 0.01),
            call(t0 + 12_000, 3_000, 600, 1200, 1000, 50, 0.002),
            call(t0 + 40_000, 5_000, 900, 1500, 1200, 80, 0.003),
        ];
        let refs: Vec<&Entry> = es.iter().collect();
        let v = session(&refs, t0 as i64, t0 as i64 + 60_000);
        assert_eq!(v["wall_s"], 60);
        // [6, 12] and [35, 40]: 6 s + 5 s = 11 s inside model calls.
        assert_eq!(v["model_s"], 11);
        assert_eq!(v["model_share"], 0.183);
        assert_eq!(v["calls"], 3);
        assert_eq!(v["latency_ms_median"], 4000);
        assert_eq!(v["ttft_ms_median"], 800);
        assert_eq!(v["slowest"]["ms"], 5000);
        // Gaps: 6 s before the first, 23 s between 12 and 35, 20 s after 40.
        assert_eq!(v["longest_gap_s"], 23);
        assert_eq!(v["since_last_call_s"], 20);
        assert_eq!(v["tokens"], json!({"in": 3700, "cached": 2200, "out": 230}));
        assert_eq!(v["usd"], 0.015);
        assert_eq!(v["usd_per_hour"], 0.9);
        let none = session(&[], t0 as i64, t0 as i64 + 30_000);
        assert_eq!(
            (none["calls"].as_u64(), none["longest_gap_s"].as_i64()),
            (Some(0), Some(30))
        );
    }
}
