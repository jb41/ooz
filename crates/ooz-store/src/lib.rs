//! The ooz store: one JSONL file per record kind plus `blobs/`, append-only, one writer.
//!
//! Everything is loaded into memory on open; indexes (children, notes per node, entries per session, current labels,
//! session stops) are caches rebuilt from the records. Fine for milestone 1; SQLite and Postgres come later behind the
//! same methods.

use ooz_types::{Entry, Kind, Label, Node, Note, Record, Session};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{file}:{line}: {source}")]
    Parse {
        file: String,
        line: usize,
        source: serde_json::Error,
    },
    #[error("serialize: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("duplicate id {0}")]
    Duplicate(String),
    #[error("{what} {id} not found")]
    Missing { what: &'static str, id: String },
    #[error("not a sha256 hex digest: {0}")]
    BadSha(String),
}

pub type Result<T> = std::result::Result<T, StoreError>;

pub struct Store {
    dir: PathBuf,
    durable: bool,
    files: HashMap<Kind, File>,
    /// Every record by ID. ULIDs sort by time, so iteration is in ID order even when a record with an older ID is
    /// appended after a newer one (a session's ID is made before its machine is up).
    recs: BTreeMap<String, Record>,
    children: HashMap<String, Vec<String>>,
    notes_by_node: HashMap<String, Vec<String>>,
    entries_by: HashMap<String, Vec<String>>,
    nodes_by: HashMap<String, Vec<String>>,
    labels: HashMap<String, Option<String>>,
    label_order: Vec<String>,
    stops: HashMap<String, String>,
}

impl Store {
    /// Open (or create) a store directory and load every record.
    pub fn open(dir: impl AsRef<Path>) -> Result<Store> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(dir.join("blobs"))?;
        let mut loaded: Vec<Record> = Vec::new();
        let mut files = HashMap::new();
        for kind in Kind::ALL {
            let path = dir.join(kind.file_name());
            if path.exists() {
                let reader = BufReader::new(File::open(&path)?);
                for (i, line) in reader.lines().enumerate() {
                    let line = line?;
                    if line.trim().is_empty() {
                        continue;
                    }
                    let rec =
                        Record::from_line(kind, &line).map_err(|source| StoreError::Parse {
                            file: kind.file_name().to_string(),
                            line: i + 1,
                            source,
                        })?;
                    loaded.push(rec);
                }
            }
            let f = OpenOptions::new().create(true).append(true).open(&path)?;
            files.insert(kind, f);
        }
        // ULIDs are generated in increasing order by the single writer, so ID order is append order across files.
        loaded.sort_by(|a, b| a.id().cmp(b.id()));
        let mut store = Store {
            dir,
            durable: true,
            files,
            recs: BTreeMap::new(),
            children: HashMap::new(),
            notes_by_node: HashMap::new(),
            entries_by: HashMap::new(),
            nodes_by: HashMap::new(),
            labels: HashMap::new(),
            label_order: Vec::new(),
            stops: HashMap::new(),
        };
        for rec in loaded {
            store.index(rec)?;
        }
        Ok(store)
    }

    /// Skip fsync after each append (tests, bulk imports).
    pub fn set_durable(&mut self, durable: bool) {
        self.durable = durable;
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn len(&self) -> usize {
        self.recs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.recs.is_empty()
    }

    /// Append a record: check its references, write one line, update indexes.
    pub fn append(&mut self, rec: Record) -> Result<&Record> {
        if self.recs.contains_key(rec.id()) {
            return Err(StoreError::Duplicate(rec.id().to_string()));
        }
        self.check_refs(&rec)?;
        let line = rec.to_line()?;
        let f = self
            .files
            .get_mut(&rec.kind())
            .expect("file handle per kind");
        f.write_all(line.as_bytes())?;
        f.write_all(b"\n")?;
        if self.durable {
            f.sync_data()?;
        }
        let id = self.index(rec)?;
        Ok(self.recs.get(&id).expect("just inserted"))
    }

    fn check_refs(&self, rec: &Record) -> Result<()> {
        let need_node = |id: &str| -> Result<()> {
            match self.node(id) {
                Some(_) => Ok(()),
                None => Err(StoreError::Missing {
                    what: "node",
                    id: id.to_string(),
                }),
            }
        };
        match rec {
            Record::Node(n) => {
                for p in &n.parents {
                    need_node(p)?;
                }
                for h in &n.history {
                    if self.entry(h).is_none() {
                        return Err(StoreError::Missing {
                            what: "entry",
                            id: h.clone(),
                        });
                    }
                }
            }
            Record::Entry(e) => {
                if let Some(p) = &e.prev
                    && self.entry(p).is_none()
                {
                    return Err(StoreError::Missing {
                        what: "entry",
                        id: p.clone(),
                    });
                }
            }
            Record::Session(Session::Start { from, .. }) => need_node(from)?,
            Record::Session(Session::Stop { session, node, .. }) => {
                if self.session_start(session).is_none() {
                    return Err(StoreError::Missing {
                        what: "session",
                        id: session.clone(),
                    });
                }
                if let Some(n) = node {
                    need_node(n)?;
                }
            }
            Record::Note(n) => {
                if let Some(id) = &n.node {
                    need_node(id)?;
                }
            }
            Record::Label(l) => {
                if let Some(id) = &l.node {
                    need_node(id)?;
                }
            }
        }
        Ok(())
    }

    fn index(&mut self, rec: Record) -> Result<String> {
        let id = rec.id().to_string();
        if self.recs.contains_key(&id) {
            return Err(StoreError::Duplicate(id));
        }
        match &rec {
            Record::Node(n) => {
                for p in &n.parents {
                    self.children.entry(p.clone()).or_default().push(id.clone());
                }
                self.nodes_by
                    .entry(n.by.clone())
                    .or_default()
                    .push(id.clone());
            }
            Record::Entry(e) => self
                .entries_by
                .entry(e.by.clone())
                .or_default()
                .push(id.clone()),
            Record::Session(Session::Stop { session, .. }) => {
                self.stops.insert(session.clone(), id.clone());
            }
            Record::Session(Session::Start { .. }) => {}
            Record::Note(n) => {
                if let Some(node) = &n.node {
                    self.notes_by_node
                        .entry(node.clone())
                        .or_default()
                        .push(id.clone());
                }
            }
            Record::Label(l) => {
                if !self.labels.contains_key(&l.label) {
                    self.label_order.push(l.label.clone());
                }
                self.labels.insert(l.label.clone(), l.node.clone());
            }
        }
        self.recs.insert(id.clone(), rec);
        Ok(id)
    }

    // ---------- reads ----------

    pub fn get(&self, id: &str) -> Option<&Record> {
        self.recs.get(id)
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        match self.get(id) {
            Some(Record::Node(n)) => Some(n.as_ref()),
            _ => None,
        }
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        match self.get(id) {
            Some(Record::Entry(e)) => Some(e),
            _ => None,
        }
    }

    pub fn note(&self, id: &str) -> Option<&Note> {
        match self.get(id) {
            Some(Record::Note(n)) => Some(n),
            _ => None,
        }
    }

    pub fn session_start(&self, id: &str) -> Option<&Session> {
        match self.get(id) {
            Some(Record::Session(s @ Session::Start { .. })) => Some(s),
            _ => None,
        }
    }

    /// The stop record of a session, if it has stopped.
    pub fn session_stop(&self, session_id: &str) -> Option<&Session> {
        self.stops
            .get(session_id)
            .and_then(|id| match self.get(id) {
                Some(Record::Session(s)) => Some(s),
                _ => None,
            })
    }

    /// Records after a cursor (exclusive), optionally of one kind, in ID order.
    pub fn scan<'s>(
        &'s self,
        kind: Option<Kind>,
        after: Option<&str>,
    ) -> impl Iterator<Item = &'s Record> + use<'s> {
        use std::ops::Bound;
        let range = match after {
            Some(a) => self
                .recs
                .range::<str, _>((Bound::Excluded(a), Bound::Unbounded)),
            None => self.recs.range::<str, _>(..),
        };
        range
            .map(|(_, r)| r)
            .filter(move |r| kind.is_none_or(|k| r.kind() == k))
    }

    pub fn children(&self, node: &str) -> Vec<&Node> {
        self.children
            .get(node)
            .map(|ids| ids.iter().filter_map(|id| self.node(id)).collect())
            .unwrap_or_default()
    }

    /// Path from the root to `node`, following first parents.
    pub fn lineage(&self, node: &str) -> Vec<&Node> {
        let mut out = Vec::new();
        let mut cur = self.node(node);
        while let Some(n) = cur {
            out.push(n);
            cur = n.parents.first().and_then(|p| self.node(p));
        }
        out.reverse();
        out
    }

    /// Nodes without children, optionally only those under `root` (inclusive).
    pub fn leaves(&self, root: Option<&str>) -> Vec<&Node> {
        let under: Option<std::collections::HashSet<&str>> = root.map(|r| {
            let mut seen = std::collections::HashSet::new();
            let mut stack = vec![r];
            while let Some(id) = stack.pop() {
                if seen.insert(id) {
                    for c in self.children.get(id).into_iter().flatten() {
                        stack.push(c.as_str());
                    }
                }
            }
            seen
        });
        self.scan(Some(Kind::Node), None)
            .filter_map(|r| match r {
                Record::Node(n) => Some(n.as_ref()),
                _ => None,
            })
            .filter(|n| self.children.get(&n.id).is_none_or(|c| c.is_empty()))
            .filter(|n| under.as_ref().is_none_or(|u| u.contains(n.id.as_str())))
            .collect()
    }

    pub fn notes_of(&self, node: &str) -> Vec<&Note> {
        self.notes_by_node
            .get(node)
            .map(|ids| ids.iter().filter_map(|id| self.note(id)).collect())
            .unwrap_or_default()
    }

    /// Current node of a label (None when unknown or removed).
    pub fn label(&self, name: &str) -> Option<&str> {
        self.labels.get(name).and_then(|n| n.as_deref())
    }

    /// All labels with their current node, in order of first appearance.
    pub fn labels(&self) -> Vec<(&str, Option<&str>)> {
        self.label_order
            .iter()
            .map(|l| (l.as_str(), self.labels.get(l).and_then(|n| n.as_deref())))
            .collect()
    }

    /// Label moves of one name, oldest first.
    pub fn label_moves(&self, name: &str) -> Vec<&Label> {
        self.scan(Some(Kind::Label), None)
            .filter_map(|r| match r {
                Record::Label(l) if l.label == name => Some(l),
                _ => None,
            })
            .collect()
    }

    /// A conversation from its first entry to `head`.
    pub fn chain(&self, head: &str) -> Vec<&Entry> {
        let mut out = Vec::new();
        let mut cur = self.entry(head);
        while let Some(e) = cur {
            out.push(e);
            cur = e.prev.as_deref().and_then(|p| self.entry(p));
        }
        out.reverse();
        out
    }

    /// Entries written on behalf of `by` (e.g. `session:<id>`), in order.
    pub fn entries_by(&self, by: &str) -> Vec<&Entry> {
        self.entries_by
            .get(by)
            .map(|ids| ids.iter().filter_map(|id| self.entry(id)).collect())
            .unwrap_or_default()
    }

    /// Nodes written on behalf of `by`, in order.
    pub fn nodes_by(&self, by: &str) -> Vec<&Node> {
        self.nodes_by
            .get(by)
            .map(|ids| ids.iter().filter_map(|id| self.node(id)).collect())
            .unwrap_or_default()
    }

    /// Entries whose `prev` is `id` (branch points have several).
    pub fn next_entries(&self, id: &str) -> Vec<&Entry> {
        self.scan(Some(Kind::Entry), Some(id))
            .filter_map(|r| match r {
                Record::Entry(e) if e.prev.as_deref() == Some(id) => Some(e),
                _ => None,
            })
            .collect()
    }

    // ---------- blobs ----------

    fn blob_path(&self, sha: &str) -> Result<PathBuf> {
        if sha.len() != 64
            || !sha
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(StoreError::BadSha(sha.to_string()));
        }
        Ok(self.dir.join("blobs").join(&sha[..2]).join(sha))
    }

    /// Store bytes under their sha256; writing the same content twice keeps one file.
    pub fn blob_put(&self, bytes: &[u8]) -> Result<String> {
        let sha = hex::encode(Sha256::digest(bytes));
        let path = self.blob_path(&sha)?;
        if !path.exists() {
            let parent = path.parent().expect("blob path has a parent");
            fs::create_dir_all(parent)?;
            let tmp = parent.join(format!(".{sha}.tmp"));
            {
                let mut f = File::create(&tmp)?;
                f.write_all(bytes)?;
                if self.durable {
                    f.sync_all()?;
                }
            }
            fs::rename(&tmp, &path)?;
        }
        Ok(sha)
    }

    pub fn blob_get(&self, sha: &str) -> Result<Vec<u8>> {
        Ok(fs::read(self.blob_path(sha)?)?)
    }

    pub fn blob_exists(&self, sha: &str) -> bool {
        self.blob_path(sha).map(|p| p.exists()).unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ooz_types::{Data, Harness, ModelRoute, NodeOp, StopReason, WorldRef, new_id};
    use serde_json::json;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ooz-store-test-{name}-{}", new_id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn model() -> ModelRoute {
        ModelRoute {
            provider: "openrouter".into(),
            api: "openai-chat".into(),
            url: "https://openrouter.ai/api/v1".into(),
            name: "deepseek/deepseek-v4.1-flash".into(),
            key_env: "OPENROUTER_API_KEY".into(),
            sampling: Data::new(),
        }
    }

    fn harness() -> Harness {
        serde_json::from_value(json!({"source": "pypi:mini-swe-agent", "command": "mini -t task"}))
            .unwrap()
    }

    fn node(parents: Vec<String>, op: NodeOp, history: Vec<String>) -> Record {
        Record::Node(Box::new(Node {
            id: new_id(),
            parents,
            op,
            by: "user:test".into(),
            why: None,
            model: model(),
            harness: harness(),
            history,
            world: Some(WorldRef {
                backend: "docker".into(),
                snapshot: "img:1".into(),
                holds: vec!["disk".into()],
                recipe: json!({}),
            }),
            data: Data::new(),
        }))
    }

    fn entry(prev: Option<String>, by: &str, text: &str) -> Record {
        Record::Entry(Entry {
            id: new_id(),
            prev,
            by: by.into(),
            msg: json!({"role": "user", "content": text}),
            data: Data::new(),
        })
    }

    #[test]
    fn append_reload_and_indexes() {
        let dir = tmpdir("reload");
        let (n0, n1, n2, e1, e2, s1);
        {
            let mut st = Store::open(&dir).unwrap();
            st.set_durable(false);
            let r = node(vec![], NodeOp::Create, vec![]);
            n0 = r.id().to_string();
            st.append(r).unwrap();
            let start = Record::Session(Session::Start {
                id: new_id(),
                by: "user:test".into(),
                from: n0.clone(),
                sandbox: "c1".into(),
                data: Data::new(),
            });
            s1 = start.id().to_string();
            st.append(start).unwrap();
            let by = format!("session:{s1}");
            let r = entry(None, &by, "task");
            e1 = r.id().to_string();
            st.append(r).unwrap();
            let r = entry(Some(e1.clone()), &by, "answer");
            e2 = r.id().to_string();
            st.append(r).unwrap();
            let r = node(vec![n0.clone()], NodeOp::Play, vec![e2.clone()]);
            n1 = r.id().to_string();
            st.append(r).unwrap();
            st.append(Record::Session(Session::Stop {
                id: new_id(),
                by: "core".into(),
                session: s1.clone(),
                reason: StopReason::Exit,
                node: Some(n1.clone()),
                data: Data::new(),
            }))
            .unwrap();
            let r = node(vec![n0.clone()], NodeOp::Fork, vec![]);
            n2 = r.id().to_string();
            st.append(r).unwrap();
            st.append(Record::Label(Label {
                id: new_id(),
                by: "user:test".into(),
                label: "main".into(),
                node: Some(n1.clone()),
                data: Data::new(),
            }))
            .unwrap();
            st.append(Record::Note(Note {
                id: new_id(),
                by: "judge:t".into(),
                node: Some(n1.clone()),
                kind: "verdict".into(),
                data: json!({"score": 1.0}).as_object().unwrap().clone(),
            }))
            .unwrap();
        }
        let st = Store::open(&dir).unwrap();
        assert_eq!(st.len(), 9);
        assert_eq!(
            st.children(&n0)
                .iter()
                .map(|n| n.id.as_str())
                .collect::<Vec<_>>(),
            vec![n1.as_str(), n2.as_str()]
        );
        assert_eq!(
            st.lineage(&n1)
                .iter()
                .map(|n| n.id.as_str())
                .collect::<Vec<_>>(),
            vec![n0.as_str(), n1.as_str()]
        );
        let mut leaves: Vec<_> = st.leaves(None).iter().map(|n| n.id.clone()).collect();
        leaves.sort();
        assert_eq!(leaves, vec![n1.clone(), n2.clone()]);
        assert_eq!(st.label("main"), Some(n1.as_str()));
        assert_eq!(st.notes_of(&n1).len(), 1);
        assert_eq!(
            st.chain(&e2)
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>(),
            vec![e1.as_str(), e2.as_str()]
        );
        assert_eq!(st.entries_by(&format!("session:{s1}")).len(), 2);
        assert!(st.session_stop(&s1).is_some());
        assert_eq!(st.scan(Some(Kind::Node), None).count(), 3);
        assert_eq!(st.scan(None, Some(&n1)).count(), 4);
        assert_eq!(st.next_entries(&e1).len(), 1);
    }

    #[test]
    fn scan_stays_in_id_order_when_an_older_id_arrives_late() {
        let dir = tmpdir("order");
        let mut st = Store::open(&dir).unwrap();
        st.set_durable(false);
        let early = new_id(); // like a session ID made before its machine is up
        let n = node(vec![], NodeOp::Create, vec![]);
        let n_id = n.id().to_string();
        st.append(n).unwrap();
        st.append(Record::Session(Session::Start {
            id: early.clone(),
            by: "user:test".into(),
            from: n_id.clone(),
            sandbox: "c1".into(),
            data: Data::new(),
        }))
        .unwrap();
        let all: Vec<&str> = st.scan(None, None).map(|r| r.id()).collect();
        assert_eq!(all, vec![early.as_str(), n_id.as_str()]);
        let after: Vec<&str> = st.scan(None, Some(&early)).map(|r| r.id()).collect();
        assert_eq!(after, vec![n_id.as_str()]);
        drop(st);
        let st = Store::open(&dir).unwrap();
        assert_eq!(
            st.scan(None, None).map(|r| r.id()).collect::<Vec<_>>(),
            vec![early.as_str(), n_id.as_str()]
        );
    }

    #[test]
    fn rejects_dangling_references_and_duplicates() {
        let dir = tmpdir("refs");
        let mut st = Store::open(&dir).unwrap();
        st.set_durable(false);
        let orphan = node(vec![new_id()], NodeOp::Play, vec![]);
        assert!(matches!(
            st.append(orphan),
            Err(StoreError::Missing { what: "node", .. })
        ));
        let r = node(vec![], NodeOp::Create, vec![]);
        let dup = r.clone();
        st.append(r).unwrap();
        assert!(matches!(st.append(dup), Err(StoreError::Duplicate(_))));
        let bad_entry = entry(Some(new_id()), "session:x", "hi");
        assert!(matches!(
            st.append(bad_entry),
            Err(StoreError::Missing { what: "entry", .. })
        ));
    }

    #[test]
    fn blobs_are_content_addressed() {
        let dir = tmpdir("blobs");
        let st = Store::open(&dir).unwrap();
        let a = st.blob_put(b"hello").unwrap();
        let b = st.blob_put(b"hello").unwrap();
        assert_eq!(a, b);
        assert_eq!(
            a,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert_eq!(st.blob_get(&a).unwrap(), b"hello");
        assert!(st.blob_exists(&a));
        assert!(matches!(
            st.blob_get("../etc/passwd"),
            Err(StoreError::BadSha(_))
        ));
    }
}
