//! Local agy usage. A cursor and a response ledger belong to each
//! conversation. All events come from model-response steps.

mod logs;
mod metadata;
mod process;
mod quota;
#[cfg(test)]
mod tests;
mod wire;

use super::store::{UsageStore, project_name};
use super::{Collector, ScanContext};
use crate::config::AntigravityConfig;
use crate::diagnostics::{AntigravityDoctor, redacted_dirs};
use crate::domain::{
    Capability, CollectorHealth, CollectorStatus, ModelIdentity, Provider, ProviderSnapshot,
    TokenCounts, model_effort,
};
use chrono::{DateTime, Utc};
use metadata::{Model, Step};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const STEPS: &str =
    "SELECT idx, metadata FROM steps WHERE step_type = 15 AND idx > ?1 ORDER BY idx";
const SUMMARIES: &str = "SELECT conversation_id, parent_conversation_id, workspace_uris, last_modified_time, last_user_input_time FROM conversation_summaries";
const GENERATION: &str = "SELECT data FROM gen_metadata WHERE idx = ?1";
const CAPABILITIES: [Capability; 5] = [
    Capability::LocalTokenUsage,
    Capability::ActiveSession,
    Capability::CalendarWeekAggregation,
    Capability::ModelBreakdown,
    Capability::History,
];

fn open_db(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::from_millis(100))?;
    Ok(db)
}

fn home() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_owned())
}

fn expand(path: &Path) -> PathBuf {
    path.strip_prefix("~")
        .ok()
        .and_then(|rest| home().map(|h| h.join(rest)))
        .unwrap_or_else(|| path.to_owned())
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Summary {
    parent: Option<String>,
    project: Option<String>,
    modified: Option<DateTime<Utc>>,
}

fn summaries(dir: &Path) -> rusqlite::Result<HashMap<String, Summary>> {
    let db = open_db(&dir.join("conversation_summaries.db"))?;
    db.prepare(SUMMARIES)?
        .query_map([], |row| {
            let uris = row.get::<_, Option<String>>(2)?;
            let uris: Vec<String> = match uris.as_deref() {
                None | Some("" | "null") => Vec::new(),
                Some(json) => {
                    serde_json::from_str(json).map_err(|_| rusqlite::Error::InvalidQuery)?
                }
            };
            let project = uris
                .iter()
                .find_map(|uri| uri.strip_prefix("file://"))
                .and_then(project_name);
            let modified = [row.get::<_, Option<String>>(3)?, row.get(4)?]
                .into_iter()
                .flatten()
                .filter(|s| !s.is_empty())
                .map(|s| {
                    s.replace(' ', "T")
                        .parse::<DateTime<Utc>>()
                        .map_err(|_| rusqlite::Error::InvalidQuery)
                })
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .max();
            let parent = row.get::<_, Option<String>>(1)?.filter(|s| !s.is_empty());
            Ok((
                row.get(0)?,
                Summary {
                    parent,
                    project,
                    modified,
                },
            ))
        })?
        .collect()
}

fn root<'a>(mut id: &'a str, summaries: &'a HashMap<String, Summary>) -> Option<&'a str> {
    let mut seen = HashSet::new();
    while let Some(parent) = summaries.get(id).and_then(|s| s.parent.as_deref()) {
        if !seen.insert(id) {
            return None;
        }
        id = parent;
    }
    Some(id)
}

fn uuid(stem: &str) -> bool {
    stem.len() == 36
        && stem.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: SystemTime,
    size: u64,
    // Detect replacement even if the compacted file already grew past the cursor.
    #[cfg(unix)]
    inode: u64,
}

impl Stamp {
    fn same_file(&self, _old: &Self) -> bool {
        #[cfg(unix)]
        {
            self.inode == _old.inode
        }
        #[cfg(not(unix))]
        {
            true
        }
    }
}

fn stamp(path: &Path) -> std::io::Result<Stamp> {
    let meta = fs::metadata(path)?;
    Ok(Stamp {
        modified: meta.modified()?,
        size: meta.len(),
        #[cfg(unix)]
        inode: std::os::unix::fs::MetadataExt::ino(&meta),
    })
}

#[derive(PartialEq, Eq)]
struct Signature {
    db: Stamp,
    wal: Option<Stamp>,
}

impl Signature {
    fn read(path: &Path) -> std::io::Result<Self> {
        let wal = match stamp(&path.with_extension("db-wal")) {
            Ok(s) => Some(s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok(Self {
            db: stamp(path)?,
            wal,
        })
    }

    fn replaced(&self, previous: &Self) -> bool {
        !self.db.same_file(&previous.db) || self.db.size < previous.db.size
    }
}

struct Generation {
    at: DateTime<Utc>,
    model: u64,
    upstream: Option<String>,
    effort: Option<String>,
    reported: TokenCounts,
    counted: TokenCounts,
}

#[derive(Default)]
struct Conversation {
    signature: Option<Signature>,
    step_count: i64,
    last_idx: i64,
    recognized_usage: bool,
    without_usage: BTreeSet<i64>,
    ledger: HashMap<Vec<u8>, Generation>,
}

enum ReadError {
    Unsupported,
    Unreadable,
}
impl From<rusqlite::Error> for ReadError {
    fn from(err: rusqlite::Error) -> Self {
        if err.to_string().contains("no such column") || err.to_string().contains("no such table") {
            Self::Unsupported
        } else {
            Self::Unreadable
        }
    }
}

type Models = HashMap<u64, Option<Model>>;

fn resolve_model(db: &Connection, step: &Step, models: &mut Models) -> Option<String> {
    let entry = match models.entry(step.usage.model) {
        std::collections::hash_map::Entry::Occupied(_) => return None,
        std::collections::hash_map::Entry::Vacant(entry) => entry,
    };
    let model = step.generation_idx.and_then(|idx| {
        db.query_row(GENERATION, [idx], |row| {
            let blob = row.get_ref(0)?.as_blob()?;
            Ok(metadata::resolve(blob, &step.usage).ok())
        })
        .optional()
        .ok()
        .flatten()
        .flatten()
    });
    let (model, effort) = model.map(|(m, e)| (Some(m), e)).unwrap_or_default();
    entry.insert(model); // Negative lookups also consume this enum's single read.
    effort
}

impl Conversation {
    fn read(
        &mut self,
        path: &Path,
        signature: Signature,
        models: &mut Models,
        cutoff: DateTime<Utc>,
    ) -> Result<(), ReadError> {
        let mut db = open_db(path)?;
        let db = db.transaction()?;
        let count: i64 = db.query_row("SELECT count(*) FROM steps", [], |r| r.get(0))?;
        let appended = self
            .signature
            .as_ref()
            .is_some_and(|old| !signature.replaced(old))
            && count > self.step_count;
        let after = if appended {
            self.without_usage
                .first()
                .copied()
                .unwrap_or(self.last_idx)
                .min(self.last_idx)
                .saturating_sub(1)
        } else {
            -1
        };
        let mut stmt = db.prepare(STEPS)?;
        let mut rows = stmt.query([after])?;
        let mut batch = Vec::new();
        let mut missing = self.without_usage.clone();
        missing.retain(|&idx| idx <= after);
        let mut last_idx = after;
        let mut recognized = appended && self.recognized_usage;
        while let Some(row) = rows.next()? {
            last_idx = row.get(0)?;
            let data = row
                .get_ref(1)?
                .as_blob_or_null()
                .map_err(|_| ReadError::Unsupported)?
                .unwrap_or_default();
            match metadata::step(data).map_err(|_| ReadError::Unsupported)? {
                Some(step) => {
                    recognized = true;
                    if step.at >= cutoff {
                        batch.push(step);
                    }
                }
                None => {
                    missing.insert(last_idx);
                }
            }
        }
        // Only advance the cursor and publish a batch once every row has parsed.
        let mut updates = HashMap::<Vec<u8>, Generation>::new();
        for step in batch {
            let effort = resolve_model(&db, &step, models);
            let u = step.usage;
            let prior = updates
                .get(&u.response)
                .or_else(|| self.ledger.get(&u.response));
            let counted = if let Some(old) = prior {
                let delta = TokenCounts::saturating_delta(&u.tokens, &old.reported);
                let mut counted = old.counted.clone();
                add_checked(&mut counted, &delta)?;
                counted
            } else {
                let mut initial = TokenCounts::default();
                add_checked(&mut initial, &u.tokens)?;
                initial
            };
            let effort = effort.or_else(|| prior.and_then(|g| g.effort.clone()));
            updates.insert(
                u.response,
                Generation {
                    at: step.at,
                    model: u.model,
                    upstream: u.upstream,
                    effort,
                    reported: u.tokens,
                    counted,
                },
            );
        }
        self.ledger.extend(updates);
        self.step_count = count;
        self.last_idx = last_idx;
        self.recognized_usage = recognized;
        self.without_usage = missing;
        self.signature = Some(signature);
        Ok(())
    }
}

// The shared aggregation uses u64. Validate all categories before handing it
// a sum (including unknown categories that do not enter the displayed total).
fn add_checked(total: &mut TokenCounts, n: &TokenCounts) -> Result<(), ReadError> {
    total
        .total()
        .checked_add(n.input)
        .and_then(|v| v.checked_add(n.cached_input))
        .and_then(|v| v.checked_add(n.output))
        .ok_or(ReadError::Unsupported)?;
    total
        .reasoning
        .checked_add(n.reasoning)
        .ok_or(ReadError::Unsupported)?;
    for (k, v) in &n.other {
        v.checked_add(*total.other.get(k).unwrap_or(&0))
            .ok_or(ReadError::Unsupported)?;
    }
    total.add(n);
    Ok(())
}

#[derive(Default)]
struct ScanStats {
    conversations: usize,
    subagents: usize,
    opened: usize,
    skipped: usize,
    unsupported: usize,
    missing: usize,
    models: BTreeMap<String, usize>,
    unknown: BTreeSet<u64>,
    other: BTreeSet<String>,
    summary_error: bool,
}

pub struct AntigravityCollector {
    enabled: bool,
    dir: Option<PathBuf>,
    agy: Option<PathBuf>,
    spawner: Box<dyn process::Spawner>,
    live: Option<quota::LiveQuota>,
    logs: logs::LogTail,
    log_report: logs::LogReport,
    version: Option<String>,
    files: BTreeMap<String, Conversation>,
    models: Models,
    summaries: HashMap<String, Summary>,
    stats: ScanStats,
}

impl AntigravityCollector {
    pub fn from_config(cfg: &AntigravityConfig) -> Self {
        let models = [
            (1532, "gemini-4-neon"),
            (1402, "claude-opus-5-5-high"),
            (1404, "claude-sonnet-5-5-medium"),
        ]
        .into_iter()
        .map(|(id, name)| {
            (
                id,
                Some(Model {
                    name: name.into(),
                    context_window: None,
                }),
            )
        })
        .collect();
        Self {
            enabled: cfg.enabled,
            dir: cfg
                .data_dir
                .as_deref()
                .map(expand)
                .or_else(|| home().map(|p| p.join(".gemini/antigravity-cli"))),
            agy: process::binary(cfg.agy_path.as_deref()),
            spawner: Box::new(process::Agy),
            version: None,
            logs: Default::default(),
            log_report: Default::default(),
            live: cfg.network_quota.then(quota::LiveQuota::default),
            files: BTreeMap::new(),
            models,
            summaries: HashMap::new(),
            stats: ScanStats::default(),
        }
    }

    fn read_version(&mut self) {
        self.version = self.agy.as_deref().and_then(|p| {
            let output = self
                .spawner
                .run(p, &["--version"], Duration::from_secs(2))
                .ok()?;
            let text = std::str::from_utf8(&output.stdout).ok()?.trim();
            (output.code == Some(0)
                && !text.is_empty()
                && text.len() < 48
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b)))
            .then(|| text.to_owned())
        });
    }

    fn storage_diagnostics(
        &self,
        dir: &Path,
        ctx: &ScanContext,
        details: &mut AntigravityDoctor,
    ) -> rusqlite::Result<()> {
        // These columns describe process state. Keep them off the usage path.
        let db = open_db(&dir.join("conversation_summaries.db"))?;
        let mut stmt =
            db.prepare("SELECT status, killed, nesting_depth FROM conversation_summaries")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let raw: Option<String> = row.get(0)?;
            let state = raw
                .as_deref()
                .and_then(|s| s.strip_prefix("CASCADE_RUN_STATUS_"))
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 48
                        && s.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
                })
                .unwrap_or("unavailable");
            *details.run_states.entry(state.to_owned()).or_default() += 1;
            if let Some(killed) = row.get::<_, Option<bool>>(1)? {
                *details.killed.get_or_insert(0) += usize::from(killed);
            }
            details.max_depth = details.max_depth.max(row.get::<_, Option<u32>>(2)?);
        }
        let cutoff = ctx.retention_cutoff();
        let mut total = 0;
        let mut linked = 0;
        for (id, file) in &self.files {
            if file.signature.is_none()
                || self
                    .summaries
                    .get(id)
                    .and_then(|s| s.modified)
                    .is_some_and(|t| t < cutoff)
            {
                continue;
            }
            let path = dir.join("conversations").join(format!("{id}.db"));
            let db = open_db(&path)?;
            let (n, matching): (u32, u32) = db.query_row(
                "SELECT count(trajectory_id), count(trajectory_id) FILTER (WHERE cascade_id = ?1)
                 FROM trajectory_meta",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            total += u64::from(n);
            linked += u64::from(matching);
        }
        details.trajectories = Some((linked, total));
        Ok(())
    }

    pub(crate) fn scan_for_doctor(
        &mut self,
        ctx: &ScanContext,
        offline: bool,
    ) -> (ProviderSnapshot, AntigravityDoctor) {
        let mut snapshot = self.scan_impl(ctx, !offline);
        if self.enabled && !offline && self.version.is_none() {
            self.read_version();
        }
        let s = &self.stats;
        let mut details = AntigravityDoctor {
            log_hits: self.log_report.available.then_some(self.log_report.count),
            log_errors: self.log_report.errors,
            last_hit: snapshot.quota_exhaustion.as_ref().map(|h| h.label(ctx.now)),
            quota: self.live.as_ref().map_or_else(
                || format!("unavailable ({})", quota::DISABLED_HINT),
                |q| q.describe(ctx.now),
            ),
            data_dir: redacted_dirs(self.dir.as_slice()).pop(),
            found: self.dir.as_ref().is_some_and(|d| d.is_dir()),
            readable: self.files.values().any(|f| f.signature.is_some()),
            agy: redacted_dirs(self.agy.as_slice()).pop(),
            version: self.version.clone(),
            conversations: s.conversations,
            subagents: s.subagents,
            skipped: s.skipped,
            missing: s.missing,
            models: s.models.clone(),
            unknown: s.unknown.iter().copied().collect(),
            other: s.other.iter().cloned().collect(),
            ..Default::default()
        };
        if self.enabled
            && details.readable
            && let Some(dir) = &self.dir
            && self.storage_diagnostics(dir, ctx, &mut details).is_err()
        {
            let note = snapshot.health.message.get_or_insert_default();
            if !note.is_empty() {
                note.push_str(" · ");
            }
            note.push_str("some Antigravity storage diagnostics unavailable");
            snapshot.health.status = CollectorStatus::Degraded;
            snapshot.health.parse_errors += 1;
        }
        if self.stats.unsupported > 0
            && let Some(note) = &mut snapshot.health.message
        {
            note.push_str(&format!(
                " (agy {})",
                self.version.as_deref().unwrap_or("version unavailable")
            ));
        }
        (snapshot, details)
    }

    fn scan_files(&mut self, dir: &Path, ctx: &ScanContext) -> std::io::Result<()> {
        let files = fs::read_dir(dir.join("conversations"))?;
        match summaries(dir) {
            Ok(rows) => self.summaries = rows,
            Err(_) => self.stats.summary_error = true,
        }
        let cutoff = ctx.retention_cutoff();
        for entry in files {
            let Ok(entry) = entry else {
                self.stats.skipped += 1;
                continue;
            };
            let path = entry.path();
            let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| uuid(s))
            else {
                continue;
            };
            if path.extension().is_none_or(|s| s != "db") {
                continue;
            }
            self.stats.conversations += 1;
            let summary = self.summaries.get(id);
            self.stats.subagents += usize::from(summary.is_some_and(|s| s.parent.is_some()));
            if !self.stats.summary_error
                && summary.and_then(|s| s.modified).is_some_and(|t| t < cutoff)
            {
                continue;
            }
            let file = self.files.entry(id.into()).or_default();
            let Ok(sig) = Signature::read(&path) else {
                self.stats.skipped += 1;
                continue;
            };
            if file.signature.as_ref() == Some(&sig) {
                continue;
            }
            if !entry.file_type().is_ok_and(|t| t.is_file()) {
                self.stats.skipped += 1;
                continue;
            }
            self.stats.opened += 1;
            if let Err(err) = file.read(&path, sig, &mut self.models, cutoff) {
                self.stats.skipped += 1;
                self.stats.unsupported += usize::from(matches!(err, ReadError::Unsupported));
            }
        }
        Ok(())
    }

    fn observed(&mut self, ctx: &ScanContext) -> ProviderSnapshot {
        self.stats = ScanStats::default();
        let empty = |health| ProviderSnapshot::empty(Provider::Antigravity, health);
        if !self.enabled {
            return empty(CollectorHealth::disabled());
        }
        let absent = || CollectorHealth::unavailable("no Antigravity CLI data found");
        let Some(dir) = self.dir.clone() else {
            return empty(absent());
        };
        if let Err(e) = self.scan_files(&dir, ctx) {
            if e.kind() == std::io::ErrorKind::NotFound && self.files.is_empty() {
                return empty(absent());
            }
            self.stats.skipped += 1;
        }
        let cutoff = ctx.retention_cutoff();
        let mut store = UsageStore::new(self.provider());
        let mut events = Vec::new();
        let mut readable = false;
        for (id, file) in &mut self.files {
            readable |= file.signature.is_some();
            self.stats.missing += file.without_usage.len();
            file.ledger.retain(|_, g| g.at >= cutoff);
            let Some(root) = root(id, &self.summaries) else {
                self.stats.skipped += 1;
                continue;
            };
            for (rid, g) in &file.ledger {
                events.push((g.at, root, rid, g));
            }
            if file.ledger.is_empty()
                && file.signature.is_some()
                && let Some(at) = self.summaries.get(id).and_then(|s| s.modified)
            {
                let rec = store.session_mut(root);
                rec.last_activity = rec.last_activity.max(Some(at));
                rec.project = self.summaries.get(root).and_then(|s| s.project.clone());
            }
        }
        events.sort_unstable_by(|a, b| (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)));
        let mut total = TokenCounts::default();
        for (at, root, _, g) in events {
            if add_checked(&mut total, &g.counted).is_err() {
                self.stats.unsupported += 1;
                self.stats.skipped += 1;
                continue;
            }
            let resolved = self.models.get(&g.model).and_then(Option::as_ref);
            let name = match resolved {
                Some(m) => m.name.clone(),
                None => {
                    self.stats.unknown.insert(g.model);
                    format!("agy-model-{}", g.model)
                }
            };
            *self.stats.models.entry(name.clone()).or_default() += 1;
            self.stats.other.extend(g.counted.other.keys().cloned());
            store.record_event(
                root,
                at,
                Some(ModelIdentity::normalize(&name)),
                g.counted.clone(),
            );
            let rec = store.session_mut(root);
            rec.last_activity = Some(at);
            rec.project = self.summaries.get(root).and_then(|s| s.project.clone());
            rec.reasoning_effort = g
                .effort
                .clone()
                .or_else(|| model_effort(&name).map(str::to_owned));
            rec.upstream.clone_from(&g.upstream);
            rec.context_tokens = g.reported.input.checked_add(g.reported.cached_input);
            rec.context_window = resolved.and_then(|m| m.context_window);
        }
        if self.stats.missing > 0 && !self.files.values().any(|file| file.recognized_usage) {
            return empty(CollectorHealth::unavailable(
                "unsupported agy format: no response step has recognizable usage",
            ));
        }
        let s = &self.stats;
        let errors = s.skipped + usize::from(s.summary_error) + s.unknown.len();
        if s.conversations == 0 && !readable && errors == 0 {
            return empty(absent());
        }
        let message = if s.unsupported > 0 {
            Some(format!(
                "unsupported agy format in {} conversation(s); any retained observations are stale",
                s.unsupported
            ))
        } else if errors > 0 {
            Some(format!(
                "{} unreadable conversation(s), {} unresolved model(s){}; observed usage may be incomplete or stale",
                s.skipped,
                s.unknown.len(),
                if s.summary_error {
                    ", summaries unavailable"
                } else {
                    ""
                }
            ))
        } else {
            None
        };
        let health = CollectorHealth {
            status: if errors == 0 {
                CollectorStatus::Ok
            } else if !readable && s.unsupported > 0 {
                CollectorStatus::Unavailable
            } else {
                CollectorStatus::Degraded
            },
            message,
            last_scan: readable.then_some(ctx.now),
            files_scanned: s.opened as u64,
            parse_errors: errors as u64,
        };
        if !readable && errors > 0 || s.models.is_empty() && s.unsupported > 0 {
            return empty(health);
        }
        store.trim(ctx);
        store.build_snapshot(ctx, CAPABILITIES.to_vec(), health, vec![], None)
    }

    fn scan_impl(&mut self, ctx: &ScanContext, allow_live: bool) -> ProviderSnapshot {
        let mut snapshot = self.observed(ctx);
        if self.enabled {
            if let Some(live) = self.live.as_mut().filter(|_| allow_live) {
                if self.dir.as_deref().is_some_and(Path::is_dir) {
                    live.update(ctx.now, self.agy.as_deref(), self.spawner.as_ref());
                    live.apply(&mut snapshot);
                    if live.unsupported() {
                        if self.version.is_none() {
                            self.read_version();
                        }
                        if let Some(note) = &mut snapshot.health.message {
                            note.push_str(&format!(
                                " (agy {})",
                                self.version.as_deref().unwrap_or("version unavailable")
                            ));
                        }
                    }
                } else {
                    snapshot.quota_note = Some("no Antigravity CLI data found".into());
                }
            } else {
                snapshot.quota_note = Some(quota::DISABLED_HINT.into());
            }
        }
        if self.enabled
            && let Some(dir) = &self.dir
        {
            self.log_report = self.logs.scan(dir, ctx.now);
            if self.log_report.errors > 0 {
                snapshot.health.status = CollectorStatus::Degraded;
                snapshot.health.parse_errors += self.log_report.errors as u64;
                let prefix = snapshot
                    .health
                    .message
                    .take()
                    .map(|s| format!("{s} · "))
                    .unwrap_or_default();
                snapshot.health.message = Some(format!(
                    "{prefix}could not read Antigravity exhaustion logs"
                ));
            }
            if let Some(mut hit) = self.log_report.latest.clone() {
                // The log names no group. Require a fresh exhaustion reading
                // for the same reset before attaching a scope.
                let scopes: BTreeSet<_> = snapshot
                    .quota_windows
                    .iter()
                    .filter(|w| {
                        !w.is_stale_for(Provider::Antigravity, ctx.now)
                            && w.used_percent == 100.0
                            && w.captured_at >= hit.at
                            && w.resets_at.is_some_and(|t| {
                                t.timestamp().abs_diff(hit.resets_at.timestamp()) <= 1
                            })
                    })
                    .filter_map(|w| w.scope.as_deref())
                    .collect();
                if scopes.len() == 1 {
                    hit.scope = scopes.first().map(|s| (*s).to_owned());
                }
                snapshot.quota_exhaustion = Some(hit);
            }
        }
        snapshot
    }
}

impl Collector for AntigravityCollector {
    fn provider(&self) -> Provider {
        Provider::Antigravity
    }
    fn next_poll_at(&self) -> Option<DateTime<Utc>> {
        if !self.enabled || !self.dir.as_deref().is_some_and(Path::is_dir) {
            return None;
        }
        self.live.as_ref()?.next_poll_at()
    }
    fn scan(&mut self, ctx: &ScanContext) -> ProviderSnapshot {
        self.scan_impl(ctx, true)
    }
}
