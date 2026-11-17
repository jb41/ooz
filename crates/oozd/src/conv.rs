//! Turning model calls into conversation entries.
//!
//! The proxy reports each call with the full request. A call continues a conversation when its messages start with
//! messages we already have; only the new ones become entries. Messages are matched by a rolling hash over a canonical
//! form (role, content, name, tool calls), so a harness that drops reasoning or rewraps text still matches.
//! The index is per session and starts from the parent node's conversation heads.

use ooz_store::Store;
use ooz_types::{Data, Entry, new_id};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

#[derive(Default)]
pub struct ConvIndex {
    by_hash: HashMap<String, String>,
    /// Conversation heads, most recently active first. Starts as the parent node's history.
    pub heads: Vec<String>,
}

impl ConvIndex {
    pub fn from_heads(store: &Store, heads: &[String]) -> ConvIndex {
        let mut idx = ConvIndex {
            by_hash: HashMap::new(),
            heads: heads.to_vec(),
        };
        for head in heads {
            let mut h: Option<String> = None;
            for e in store.chain(head) {
                let next = hash_step(h.as_deref(), &e.msg);
                idx.by_hash
                    .entry(next.clone())
                    .or_insert_with(|| e.id.clone());
                h = Some(next);
            }
        }
        idx
    }

    /// Entries to append for one call: the request messages we have not seen yet, then the response. Updates the
    /// index and the heads; the caller appends the returned entries in order.
    pub fn plan_call(
        &mut self,
        by: &str,
        messages: &[Value],
        response: Value,
        resp_data: Data,
    ) -> Vec<Entry> {
        let mut out = Vec::new();
        let mut h: Option<String> = None;
        let mut cur: Option<String> = None;
        let mut path: Vec<String> = Vec::new();
        for msg in messages {
            let next = hash_step(h.as_deref(), msg);
            let id = match self.by_hash.get(&next) {
                Some(id) => id.clone(),
                None => {
                    let e = Entry {
                        id: new_id(),
                        prev: cur.clone(),
                        by: by.to_string(),
                        msg: msg.clone(),
                        data: Data::new(),
                    };
                    self.by_hash.insert(next.clone(), e.id.clone());
                    let id = e.id.clone();
                    out.push(e);
                    id
                }
            };
            path.push(id.clone());
            cur = Some(id);
            h = Some(next);
        }
        let next = hash_step(h.as_deref(), &response);
        let resp = Entry {
            id: new_id(),
            prev: cur,
            by: by.to_string(),
            msg: response,
            data: resp_data,
        };
        self.by_hash.insert(next, resp.id.clone());
        self.heads.retain(|x| !path.contains(x));
        self.heads.insert(0, resp.id.clone());
        out.push(resp);
        out
    }
}

/// Next rolling hash: sha256 of the previous hash and the canonical message.
pub fn hash_step(prev: Option<&str>, msg: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(prev.unwrap_or("").as_bytes());
    hasher.update(b"\n");
    hasher.update(
        serde_json::to_string(&canonical(msg))
            .unwrap_or_default()
            .as_bytes(),
    );
    hex::encode(hasher.finalize())
}

/// The parts of a Chat message that define it; reasoning, cache hints and empty fields are left out.
pub fn canonical(msg: &Value) -> Value {
    let mut out = Map::new();
    for k in ["role", "name", "tool_call_id"] {
        if let Some(v) = msg.get(k).filter(|v| !v.is_null()) {
            out.insert(k.to_string(), v.clone());
        }
    }
    if let Some(c) = msg.get("content") {
        match c {
            Value::Null => {}
            Value::String(s) if s.is_empty() => {}
            Value::Array(parts) => {
                let texts: Option<Vec<&str>> = parts
                    .iter()
                    .map(|p| {
                        (p.get("type").and_then(Value::as_str) == Some("text"))
                            .then(|| p.get("text").and_then(Value::as_str))
                            .flatten()
                    })
                    .collect();
                match texts {
                    Some(t) if !t.is_empty() => {
                        out.insert("content".into(), Value::String(t.concat()));
                    }
                    Some(_) => {}
                    None => {
                        let stripped: Vec<Value> = parts
                            .iter()
                            .map(|p| {
                                let mut p = p.clone();
                                if let Some(o) = p.as_object_mut() {
                                    o.remove("cache_control");
                                }
                                p
                            })
                            .collect();
                        out.insert("content".into(), Value::Array(stripped));
                    }
                }
            }
            other => {
                out.insert("content".into(), other.clone());
            }
        }
    }
    if let Some(Value::Array(calls)) = msg.get("tool_calls")
        && !calls.is_empty()
    {
        let calls: Vec<Value> = calls
            .iter()
            .map(|c| {
                serde_json::json!({
                    "id": c.get("id").cloned().unwrap_or(Value::Null),
                    "name": c.pointer("/function/name").cloned().unwrap_or(Value::Null),
                    "arguments": c.pointer("/function/arguments").cloned().unwrap_or(Value::Null),
                })
            })
            .collect();
        out.insert("tool_calls".into(), Value::Array(calls));
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn canonical_ignores_reasoning_and_text_wrapping() {
        let a = json!({"role": "assistant", "content": "hi", "reasoning": "secret"});
        let b = json!({"role": "assistant", "content": [{"type": "text", "text": "hi", "cache_control": {"type": "ephemeral"}}]});
        assert_eq!(canonical(&a), canonical(&b));
        let c = json!({"role": "assistant", "content": null, "tool_calls": [{"id": "t1", "type": "function", "function": {"name": "bash", "arguments": "{}"}}]});
        let d = json!({"role": "assistant", "content": "", "tool_calls": [{"id": "t1", "function": {"name": "bash", "arguments": "{}"}}], "refusal": null});
        assert_eq!(canonical(&c), canonical(&d));
    }

    #[test]
    fn calls_share_prefixes_and_move_heads() {
        let mut idx = ConvIndex::default();
        let sys = json!({"role": "system", "content": "you are"});
        let u1 = json!({"role": "user", "content": "task"});
        let a1 = json!({"role": "assistant", "content": "step 1", "reasoning": "r"});
        let first = idx.plan_call(
            "session:S",
            &[sys.clone(), u1.clone()],
            a1.clone(),
            Data::new(),
        );
        assert_eq!(first.len(), 3);
        assert_eq!(idx.heads, vec![first[2].id.clone()]);
        // Next turn resends everything (without reasoning) plus a tool result: only 1 new message + the response.
        let a1_back = json!({"role": "assistant", "content": "step 1"});
        let u2 = json!({"role": "user", "content": "output"});
        let second = idx.plan_call(
            "session:S",
            &[sys.clone(), u1.clone(), a1_back, u2],
            json!({"role": "assistant", "content": "done"}),
            Data::new(),
        );
        assert_eq!(second.len(), 2);
        assert_eq!(second[0].prev.as_deref(), Some(first[2].id.as_str()));
        assert_eq!(idx.heads, vec![second[1].id.clone()]);
        // A second conversation with the same system prompt branches after it and becomes the newest head.
        let third = idx.plan_call(
            "session:S",
            &[sys, json!({"role": "user", "content": "other"})],
            json!({"role": "assistant", "content": "ok"}),
            Data::new(),
        );
        assert_eq!(third.len(), 2);
        assert_eq!(third[0].prev.as_deref(), Some(first[0].id.as_str()));
        assert_eq!(idx.heads, vec![third[1].id.clone(), second[1].id.clone()]);
    }
}
