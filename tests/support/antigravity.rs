//! Synthetic agy 1.5.21 metadata. The schema deliberately contains only
//! columns the collector may read.
use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};
use std::path::PathBuf;

pub const ROOT: &str = "00000000-0000-4000-8000-000000000001";
pub const CHILD: &str = "00000000-0000-4000-8000-000000000002";

fn varint(mut n: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    while n >= 128 {
        bytes.push((n as u8) | 128);
        n >>= 7;
    }
    bytes.push(n as u8);
    bytes
}

pub fn number(field: u32, n: u64) -> Vec<u8> {
    [varint(u64::from(field) << 3), varint(n)].concat()
}

pub fn bytes(field: u32, b: &[u8]) -> Vec<u8> {
    [
        varint((u64::from(field) << 3) | 2),
        varint(b.len() as u64),
        b.to_vec(),
    ]
    .concat()
}

pub fn encode_usage(response: &str, fields: &[(u32, u64)]) -> Vec<u8> {
    let mut usage = bytes(7, response.as_bytes());
    for &(field, n) in fields {
        usage.extend(number(field, n));
    }
    usage
}

pub fn at(minute: i64) -> DateTime<Utc> {
    "2026-07-17T12:00:00Z".parse::<DateTime<Utc>>().unwrap() + chrono::Duration::minutes(minute)
}

pub fn step(minute: i64, usage: &[u8], gen_idx: u64) -> Vec<u8> {
    [
        bytes(1, &number(1, at(minute).timestamp() as u64)),
        bytes(9, usage),
        bytes(20, &number(3, gen_idx)),
    ]
    .concat()
}

pub struct Fixture {
    pub dir: tempfile::TempDir,
    pub summaries: Connection,
}

impl Fixture {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("conversations")).unwrap();
        let summaries = Connection::open(dir.path().join("conversation_summaries.db")).unwrap();
        summaries.execute_batch("CREATE TABLE conversation_summaries(conversation_id TEXT PRIMARY KEY, parent_conversation_id TEXT, workspace_uris TEXT, last_modified_time TEXT, last_user_input_time TEXT, status TEXT, killed INTEGER, nesting_depth INTEGER)").unwrap();
        Self { dir, summaries }
    }
    pub fn path(&self, id: &str) -> PathBuf {
        self.dir
            .path()
            .join("conversations")
            .join(format!("{id}.db"))
    }
    pub fn conversation(&self, id: &str, parent: Option<&str>) -> Connection {
        self.summaries
            .execute(
                "INSERT INTO conversation_summaries VALUES(?1,?2,?3,?4,NULL,'CASCADE_RUN_STATUS_IDLE',0,?5)",
                params![
                    id,
                    parent,
                    r#"["file:///private/projects/demo"]"#,
                    at(0).to_rfc3339(), u8::from(parent.is_some())
                ],
            )
            .unwrap();
        let db = Connection::open(self.path(id)).unwrap();
        db.execute_batch(
            "CREATE TABLE steps(idx INTEGER PRIMARY KEY, step_type INTEGER, metadata BLOB);
            CREATE TABLE gen_metadata(idx INTEGER PRIMARY KEY, data BLOB);
             CREATE TABLE trajectory_meta(trajectory_id TEXT, cascade_id TEXT);",
        )
        .unwrap();
        db.execute(
            "INSERT INTO trajectory_meta VALUES('synthetic-trajectory',?1)",
            [id],
        )
        .unwrap();
        db
    }
}

pub fn insert(db: &Connection, idx: i64, kind: i64, data: &[u8]) {
    db.execute(
        "INSERT OR REPLACE INTO steps VALUES(?1,?2,?3)",
        params![idx, kind, data],
    )
    .unwrap();
}
