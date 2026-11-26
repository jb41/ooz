//! Record types shared by every ooz module.
//!
//! Six kinds of records, all append-only: node, entry, session (start and stop), note, label, and blobs (raw files,
//! not JSON records). Every record has a few fields the core reads plus a free `data` map, so new conventions need
//! no schema change. IDs are ULIDs (the first 10 characters encode the creation time in milliseconds).

pub mod errors;
pub mod local;

pub use errors::ErrorKind;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::Mutex;

pub type Data = Map<String, Value>;

static GEN: Mutex<Option<ulid::Generator>> = Mutex::new(None);

/// A new ULID, strictly increasing within this process so append order equals ID order.
pub fn new_id() -> String {
    let mut g = GEN.lock().unwrap_or_else(|e| e.into_inner());
    let generator = g.get_or_insert_with(ulid::Generator::new);
    match generator.generate() {
        Ok(id) => id.to_string(),
        // Overflow of the random part within one millisecond: fall back to a fresh ULID.
        Err(_) => ulid::Ulid::new().to_string(),
    }
}

/// Creation time of a record, decoded from its ULID (milliseconds since the Unix epoch).
pub fn id_millis(id: &str) -> Option<u64> {
    ulid::Ulid::from_string(id).ok().map(|u| u.timestamp_ms())
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date (H. Hinnant's days_from_civil), for showing dates without a
/// calendar library.
pub fn days_from_civil(date: &str) -> Option<u64> {
    let mut it = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (it.next()??, it.next()??, it.next()??);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    u64::try_from(era * 146097 + doe - 719468).ok()
}

/// The kind of a stored record; also the name of its JSONL file.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Node,
    Entry,
    Session,
    Note,
    Label,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::Node,
        Kind::Entry,
        Kind::Session,
        Kind::Note,
        Kind::Label,
    ];

    pub fn file_name(self) -> &'static str {
        match self {
            Kind::Node => "nodes.jsonl",
            Kind::Entry => "entries.jsonl",
            Kind::Session => "sessions.jsonl",
            Kind::Note => "notes.jsonl",
            Kind::Label => "labels.jsonl",
        }
    }
}

/// How a node came to be.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NodeOp {
    /// From nothing: a world built from a recipe.
    Create,
    /// A copy of the first parent with some parts swapped, without anyone running.
    Fork,
    /// Written by a session: the agent ran between the parent and this node.
    Play,
}

/// Where the proxy routes model calls. Resolved by the CLI from `--model provider/name`; `key_env` names the
/// variable holding the key on the proxy side (the key itself is never stored).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ModelRoute {
    #[serde(default)]
    pub provider: String,
    #[serde(default = "default_api")]
    pub api: String,
    pub url: String,
    pub name: String,
    #[serde(default)]
    pub key_env: String,
    /// Extra fields put into every request when the harness did not set them (provider routing, sampling…).
    #[serde(default, alias = "sampling", skip_serializing_if = "Map::is_empty")]
    pub params: Data,
}

fn default_api() -> String {
    "openai-chat".into()
}

/// How to install the harness and what each session runs. `files` map a path in the machine to a file value
/// (`{"blob": "blob:sha256:…", "mode": "755"}`); `${OOZ_…}` in `env` values and file contents is filled per session.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct Harness {
    /// Preset or section name it came from (informational).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    #[serde(default = "default_api")]
    pub api: String,
    /// Runs once, as the last step of `create`.
    #[serde(default)]
    pub install: String,
    /// Runs at the start of every session, with `sh -c`, in `workdir`.
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub env: Data,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub files: Data,
    /// A harness that keeps running (Hermes): after this many quiet seconds the daemon puts its session to sleep, and
    /// its time and budget limits put it to sleep instead of stopping it (on backends that keep memory).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sleep_after_s: Option<u64>,
    /// How a message reaches the running harness: a shell command run in the machine for each message, the text on
    /// stdin, `OOZ_MSG_ID`, `OOZ_MSG_FROM`, `OOZ_MSG_THREAD` in its environment, the answer on stdout. With it, a
    /// message to the agent wakes it (M2.md, step 7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliver: Option<String>,
    /// When the harness's own scheduled jobs run: a shell command run in the machine just before it sleeps, printing
    /// one line per job, `TIME [what]` (RFC 3339, Unix seconds or milliseconds, or a local time without a zone). The
    /// alarm wakes the agent 90 s before the earliest (M2.md, step 6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_at: Option<String>,
    /// Give the harness the daemon's MCP endpoint (`OOZ_MCP_URL`): the agent's reads and posts as MCP tools.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mcp: bool,
}

/// `90`, `90s`, `30m`, `1h`, `1h30m` → seconds.
pub fn parse_secs(s: &str) -> Option<u64> {
    let s = s.trim();
    if let Ok(n) = s.parse::<u64>() {
        return Some(n);
    }
    let (mut total, mut num) = (0u64, String::new());
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: u64 = num.parse().ok()?;
        total += n * match c {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 86400,
            _ => return None,
        };
        num.clear();
    }
    num.is_empty().then_some(total)
}

/// Handle of a frozen world at a sandbox provider plus a recipe to rebuild it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WorldRef {
    pub backend: String,
    pub snapshot: String,
    pub holds: Vec<String>,
    #[serde(default)]
    pub recipe: Value,
}

/// A frozen moment of an agent and its world. Immutable.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Node {
    pub id: String,
    pub parents: Vec<String>,
    pub op: NodeOp,
    pub by: String,
    pub why: Option<String>,
    pub model: ModelRoute,
    pub harness: Harness,
    /// Heads of the conversations seen by the proxy, most recently active first. Empty: no model call yet.
    pub history: Vec<String>,
    pub world: Option<WorldRef>,
    #[serde(default)]
    pub data: Data,
}

/// One message of a conversation, exactly as an OpenAI Chat message in `msg`, linked to the previous one.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    pub prev: Option<String>,
    pub by: String,
    pub msg: Value,
    #[serde(default)]
    pub data: Data,
}

/// Why a session stopped.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Exit,
    Sleep,
    Limit,
    Killed,
    Error,
    Lost,
}

/// A session is the time one machine runs. Two records: start and stop; the session ID is the start record's ID.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Session {
    Start {
        id: String,
        by: String,
        from: String,
        sandbox: String,
        #[serde(default)]
        data: Data,
    },
    Stop {
        id: String,
        by: String,
        session: String,
        reason: StopReason,
        node: Option<String>,
        #[serde(default)]
        data: Data,
    },
}

impl Session {
    pub fn id(&self) -> &str {
        match self {
            Session::Start { id, .. } | Session::Stop { id, .. } => id,
        }
    }
    /// The session this record belongs to (its own ID for a start record).
    pub fn session_id(&self) -> &str {
        match self {
            Session::Start { id, .. } => id,
            Session::Stop { session, .. } => session,
        }
    }
}

/// A note pinned to a node, or a loose message when `node` is null. Kinds by convention: verdict, lesson, status,
/// msg, wake.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Note {
    pub id: String,
    pub by: String,
    pub node: Option<String>,
    pub kind: String,
    #[serde(default)]
    pub data: Data,
}

/// A label move. The current position of a label is its last record; `node: null` removes the label.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Label {
    pub id: String,
    pub by: String,
    pub label: String,
    pub node: Option<String>,
    #[serde(default)]
    pub data: Data,
}

/// Any record, tagged with its kind. Used on the stream and in mixed listings; files store the bare record.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", content = "rec", rename_all = "snake_case")]
pub enum Record {
    Node(Box<Node>),
    Entry(Entry),
    Session(Session),
    Note(Note),
    Label(Label),
}

impl Record {
    pub fn kind(&self) -> Kind {
        match self {
            Record::Node(_) => Kind::Node,
            Record::Entry(_) => Kind::Entry,
            Record::Session(_) => Kind::Session,
            Record::Note(_) => Kind::Note,
            Record::Label(_) => Kind::Label,
        }
    }
    pub fn id(&self) -> &str {
        match self {
            Record::Node(r) => &r.id,
            Record::Entry(r) => &r.id,
            Record::Session(r) => r.id(),
            Record::Note(r) => &r.id,
            Record::Label(r) => &r.id,
        }
    }
    /// The bare record as stored in its file.
    pub fn to_line(&self) -> serde_json::Result<String> {
        match self {
            Record::Node(r) => serde_json::to_string(r),
            Record::Entry(r) => serde_json::to_string(r),
            Record::Session(r) => serde_json::to_string(r),
            Record::Note(r) => serde_json::to_string(r),
            Record::Label(r) => serde_json::to_string(r),
        }
    }
    pub fn from_line(kind: Kind, line: &str) -> serde_json::Result<Record> {
        Ok(match kind {
            Kind::Node => Record::Node(Box::new(serde_json::from_str(line)?)),
            Kind::Entry => Record::Entry(serde_json::from_str(line)?),
            Kind::Session => Record::Session(serde_json::from_str(line)?),
            Kind::Note => Record::Note(serde_json::from_str(line)?),
            Kind::Label => Record::Label(serde_json::from_str(line)?),
        })
    }
}

/// `blob:sha256:<hex>` reference used inside records.
/// The hosts a route pins with OpenRouter-style routing in its `params`: `provider.only` and `provider.order`
/// (`["deepinfra/fp8", "relace/fp4"]`). Empty when the route pins nothing.
pub fn pinned_hosts(params: &serde_json::Value) -> Vec<String> {
    ["only", "order"]
        .iter()
        .filter_map(|k| {
            params
                .pointer(&format!("/provider/{k}"))
                .and_then(|v| v.as_array())
        })
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect()
}

/// Whether the host that served a call (`DeepInfra`, `Google Vertex`) is outside the pin (`deepinfra/fp8`,
/// `google-vertex`): names are compared lowercased, letters and digits only, without the endpoint tag after `/`.
pub fn outside_pin(served: &str, pin: &[String]) -> bool {
    let norm = |s: &str| -> String {
        s.split('/')
            .next()
            .unwrap_or("")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase()
    };
    let served = norm(served);
    !pin.is_empty() && !served.is_empty() && !pin.iter().any(|p| norm(p) == served)
}

pub fn blob_ref(sha256: &str) -> String {
    format!("blob:sha256:{sha256}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn pins_and_served_hosts() {
        let params = serde_json::json!({"provider": {"order": ["deepinfra/fp8", "relace/fp4"], "allow_fallbacks": true}});
        let pin = super::pinned_hosts(&params);
        assert_eq!(pin, ["deepinfra/fp8", "relace/fp4"]);
        assert!(!super::outside_pin("DeepInfra", &pin));
        assert!(super::outside_pin("Wafer", &pin));
        assert!(!super::outside_pin(
            "Google Vertex",
            &["google-vertex".into()]
        ));
        assert!(
            !super::outside_pin("Wafer", &[]),
            "no pin, nothing is outside it"
        );
        assert!(super::pinned_hosts(&serde_json::json!({"temperature": 0.2})).is_empty());
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn ids_increase_and_carry_time() {
        let a = new_id();
        let b = new_id();
        assert!(b > a);
        assert_eq!(a.len(), 26);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let t = id_millis(&a).unwrap();
        assert!(t <= now && now - t < 5_000);
    }

    #[test]
    fn civil_days() {
        assert_eq!(days_from_civil("1970-01-01"), Some(0));
        assert_eq!(days_from_civil("2026-11-25"), Some(20782));
        assert_eq!(days_from_civil("2024-02-29"), Some(19782));
        assert_eq!(days_from_civil("nope"), None);
    }

    #[test]
    fn session_records_round_trip_with_kind_tag() {
        let start = Session::Start {
            id: new_id(),
            by: "user:michal".into(),
            from: new_id(),
            sandbox: "sbx_1".into(),
            data: Data::new(),
        };
        let line = serde_json::to_string(&start).unwrap();
        assert!(line.contains("\"kind\":\"start\""));
        assert_eq!(serde_json::from_str::<Session>(&line).unwrap(), start);
    }

    #[test]
    fn harness_needs_only_a_command() {
        let h: Harness = serde_json::from_value(json!({"command": "mini -t task"})).unwrap();
        assert_eq!(h.api, "openai-chat");
        assert!(h.install.is_empty());
        let back = serde_json::to_value(&h).unwrap();
        assert_eq!(
            back,
            json!({"api": "openai-chat", "install": "", "command": "mini -t task"})
        );
        assert!(serde_json::from_value::<Harness>(json!({"command": "x", "comand": "y"})).is_err());
    }

    #[test]
    fn record_line_round_trip() {
        let note = Record::Note(Note {
            id: new_id(),
            by: "judge:hidden-tests".into(),
            node: Some(new_id()),
            kind: "verdict".into(),
            data: json!({"score": 0.62}).as_object().unwrap().clone(),
        });
        let line = note.to_line().unwrap();
        assert!(!line.contains("\"rec\""));
        assert_eq!(Record::from_line(Kind::Note, &line).unwrap(), note);
        let tagged = serde_json::to_value(&note).unwrap();
        assert_eq!(tagged["kind"], "note");
    }
}
