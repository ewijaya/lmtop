use super::*;
#[path = "../../../tests/support/antigravity.rs"]
mod fixture;
use fixture::{CHILD, Fixture, ROOT, at, bytes, encode_usage, insert, number};
use std::time::Instant;

fn ctx() -> ScanContext {
    ScanContext {
        now: at(0),
        week_start: at(-4 * 24 * 60),
        week_end: at(3 * 24 * 60),
        history_retention_minutes: 60,
    }
}
fn collector(f: &Fixture) -> AntigravityCollector {
    AntigravityCollector::from_config(&AntigravityConfig {
        data_dir: Some(f.dir.path().into()),
        ..Default::default()
    })
}
fn usage(id: &str, model: u64, input: u64, output: u64) -> Vec<u8> {
    encode_usage(id, &[(1, model), (2, input), (3, output)])
}

#[test]
fn skips_unknown_wire_fields_and_rejects_truncation_or_overflow() {
    let data = [
        bytes(91, &[0xff; 30]),
        vec![17, 0, 0, 0, 0, 0, 0, 0, 0, 29, 0, 0, 0, 0],
        bytes(4, &number(1, 680)),
    ]
    .concat();
    let nested = wire::field(&data, 4).unwrap().unwrap().bytes().unwrap();
    assert_eq!(
        wire::field(nested, 1).unwrap().unwrap().number().unwrap(),
        680
    );
    for invalid in [
        &[0x80][..],
        &[0x0a, 0x05, 1],
        &[0xff; 12],
        &[0],
        &[0x09, 0],
        &[0x08, 255, 255, 255, 255, 255, 255, 255, 255, 255, 2],
    ] {
        assert!(wire::walk(invalid, |_, _| Ok(())).is_err());
    }
}

#[test]
fn token_fields_match_cli_including_thinking_cache_and_unknown_categories() {
    let u = encode_usage(
        "r",
        &[
            (1, 1532),
            (2, 14949),
            (3, 1127),
            (9, 873),
            (10, 254),
            (16, 50),
        ],
    );
    let s = metadata::step(&fixture::step(0, &u, 0)).unwrap().unwrap();
    assert_eq!(
        (
            s.usage.tokens.output,
            s.usage.tokens.reasoning,
            s.usage.tokens.total()
        ),
        (1127, 873, 16076)
    );
    assert_eq!(s.usage.tokens.other["agy_field_16"], 50);
    for (input, cache, out, model, vendor) in
        [(4246, 13209, 2, 1532, 24), (21002, 8996, 414, 1402, 26)]
    {
        let u = encode_usage(
            "r",
            &[
                (1, model),
                (2, input),
                (3, out),
                (5, cache),
                (6, vendor),
                (10, out),
            ],
        );
        let s = metadata::step(&fixture::step(0, &u, 0)).unwrap().unwrap();
        assert_eq!(
            (
                s.usage.tokens.input,
                s.usage.tokens.cached_input,
                s.usage.tokens.reasoning
            ),
            (input, cache, 0)
        );
        assert_eq!(
            s.usage.upstream.as_deref(),
            Some(if vendor == 24 { "google" } else { "anthropic" })
        );
    }
}

#[test]
fn incremental_handles_wal_compaction_and_late_usage() {
    let f = Fixture::new();
    let db = f.conversation(ROOT, None);
    let mut c = collector(&f);
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    insert(&db, 1, 15, &fixture::step(-3, &usage("a", 1532, 10, 5), 0));
    insert(&db, 2, 15, &[]);
    insert(&db, 3, 18, &[0xff]);
    let first = c.scan(&ctx());
    assert_eq!(first.week.unwrap().tokens.total(), 15);
    assert_eq!(c.stats.missing, 1);
    assert_eq!(c.scan(&ctx()).health.files_scanned, 0);
    insert(&db, 2, 15, &fixture::step(-2, &usage("b", 1532, 3, 7), 1));
    insert(&db, 4, 15, &fixture::step(-1, &usage("c", 1532, 2, 8), 2));
    assert_eq!(c.scan(&ctx()).week.unwrap().tokens.total(), 35);
    assert_eq!(c.stats.missing, 0);
    db.execute_batch("DELETE FROM steps").unwrap();
    insert(&db, 0, 15, &fixture::step(-1, &usage("c", 1532, 2, 8), 0));
    assert_eq!(c.scan(&ctx()).week.unwrap().tokens.total(), 35);
    insert(&db, 0, 15, &fixture::step(-1, &usage("c", 1532, 4, 6), 0));
    assert_eq!(c.scan(&ctx()).week.unwrap().tokens.total(), 37);
    assert_eq!(c.scan(&ctx()).week.unwrap().tokens.total(), 37);
}

#[test]
fn resolves_one_generation_by_index_checks_join_and_keeps_effort_per_turn() {
    let f = Fixture::new();
    let db = f.conversation(ROOT, None);
    let mut c = collector(&f);
    let u = usage("first", 7000, 4, 3);
    let data = [
        bytes(1, &[bytes(4, &u), bytes(19, b"gemini-4-hydrogen")].concat()),
        bytes(
            3,
            &[
                number(6, 1000),
                bytes(28, b"gemini-4-hydrogen-tiered-xhigh"),
            ]
            .concat(),
        ),
        bytes(99, b"private synthetic content"),
    ]
    .concat();
    db.execute("INSERT INTO gen_metadata VALUES(7,?1)", [data])
        .unwrap();
    insert(&db, 1, 15, &fixture::step(-2, &u, 7));
    let first = c.scan(&ctx());
    assert_eq!(first.sessions[0].reasoning_effort.as_deref(), Some("xhigh"));
    insert(
        &db,
        2,
        15,
        &fixture::step(-1, &usage("next", 7000, 12, 1), 8),
    );
    let s = c.scan(&ctx());
    let rec = &s.sessions[0];
    assert_eq!(rec.model.as_ref().unwrap().raw, "gemini-4-hydrogen");
    assert_eq!(
        (rec.context_window, rec.context_tokens),
        (Some(1000), Some(12))
    );
    assert_eq!(rec.reasoning_effort, None);
    insert(
        &db,
        3,
        15,
        &fixture::step(0, &usage("missing", 7001, 1, 2), 7),
    );
    let s = c.scan(&ctx());
    let model = s.sessions[0].model.as_ref().unwrap();
    assert_eq!(model.raw, "agy-model-7001");
    assert_eq!(model.family, crate::domain::ModelFamily::Other);
    assert_eq!(s.health.status, CollectorStatus::Degraded);
    assert!(
        !serde_json::to_string(&s)
            .unwrap()
            .contains("private synthetic content")
    );
}

#[test]
fn subagents_roll_up_and_latest_counted_step_owns_metadata() {
    let f = Fixture::new();
    let parent = f.conversation(ROOT, None);
    let child = f.conversation(CHILD, Some(ROOT));
    insert(
        &parent,
        1,
        15,
        &fixture::step(-1, &usage("p", 1532, 10, 20), 0),
    );
    insert(
        &child,
        1,
        15,
        &fixture::step(-2, &usage("c", 1402, 3, 4), 0),
    );
    let s = collector(&f).scan(&ctx());
    assert_eq!(s.sessions.len(), 1);
    let r = &s.sessions[0];
    assert_eq!(r.id, ROOT);
    assert_eq!(r.project.as_deref(), Some("demo"));
    assert_eq!(r.started_at, Some(at(-2)));
    assert_eq!(r.last_activity, Some(at(-1)));
    assert_eq!(r.tokens_by_model["claude-opus-5-5-high"].total(), 7);
    assert_eq!(r.tokens_by_model["gemini-4-neon"].total(), 30);
    assert_eq!(r.model.as_ref().unwrap().display, "Neon 4");
    assert_eq!(r.reasoning_effort, None);
    assert!(s.shared_plans.is_empty());
}

#[test]
fn failures_are_bounded_and_only_uuid_databases_are_opened() {
    let f = Fixture::new();
    let db = f.conversation(ROOT, None);
    let mut c = collector(&f);
    for garbage in [
        "x.db",
        "00000000-0000-4000-8000-000000000002.db.bak",
        "00000000-0000-4000-8000-000000000003.db-shm",
    ] {
        fs::write(f.dir.path().join("conversations").join(garbage), b"bad").unwrap();
    }
    db.execute_batch("PRAGMA journal_mode=DELETE; BEGIN EXCLUSIVE")
        .unwrap();
    let start = Instant::now();
    let s = c.scan(&ctx());
    assert!(start.elapsed() < Duration::from_millis(400));
    assert_eq!(c.stats.skipped, 1);
    assert_eq!(s.health.status, CollectorStatus::Degraded);
    assert!(s.week.is_none());
    db.execute_batch("ROLLBACK").unwrap();
    assert_eq!(c.scan(&ctx()).health.status, CollectorStatus::Ok);
    drop(db);
    fs::write(f.path(ROOT), b"broken").unwrap();
    assert_eq!(c.scan(&ctx()).health.status, CollectorStatus::Degraded);
}

#[test]
fn malformed_usage_and_excessive_counters_never_publish_a_false_total() {
    for data in [
        fixture::step(0, &encode_usage("bad", &[(1, 1532), (2, 1)]), 0),
        fixture::step(0, &usage("overflow", 1532, u64::MAX, 2), 0),
        vec![255],
    ] {
        let f = Fixture::new();
        let db = f.conversation(ROOT, None);
        insert(&db, 1, 15, &data);
        let s = collector(&f).scan(&ctx());
        assert_ne!(s.health.status, CollectorStatus::Ok);
        assert!(s.week.is_none());
    }
}

#[test]
fn sql_allowlist_and_discovery() {
    assert!(STEPS.starts_with("SELECT idx, metadata FROM steps WHERE step_type = 15 AND idx >"));
    assert_eq!(GENERATION, "SELECT data FROM gen_metadata WHERE idx = ?1");
    let f = Fixture::new();
    let c = AntigravityConfig {
        data_dir: Some(f.dir.path().join("absent")),
        ..Default::default()
    };
    let s = AntigravityCollector::from_config(&c).scan(&ctx());
    assert_eq!(s.health.status, CollectorStatus::Unavailable);
    assert!(s.week.is_none());
}

#[test]
fn doctor_reports_retained_model_counts_and_uses_the_injected_cli() {
    struct Version;
    impl process::Spawner for Version {
        fn run(
            &self,
            _: &Path,
            args: &[&str],
            _: Duration,
        ) -> Result<process::Output, &'static str> {
            assert_eq!(args, ["--version"]);
            Ok(process::Output {
                code: Some(0),
                completed_at: at(0),
                stdout: b"1.5.21\n".to_vec(),
            })
        }
    }
    let f = Fixture::new();
    let db = f.conversation(ROOT, None);
    let u = encode_usage("r", &[(1, 1532), (2, 20), (3, 30), (16, 10)]);
    insert(&db, 1, 15, &fixture::step(-1, &u, 0));
    insert(&db, 2, 15, &[]);
    let mut c = collector(&f);
    c.agy = Some(f.dir.path().join("fake-agy"));
    c.spawner = Box::new(Version);
    let (_, d) = c.scan_for_doctor(&ctx(), false);
    assert!(d.found && d.readable);
    assert_eq!(d.version.as_deref(), Some("1.5.21"));
    assert_eq!((d.conversations, d.missing, d.skipped), (1, 1, 0));
    assert_eq!(d.models["gemini-4-neon"], 1);
    assert_eq!(d.other, ["agy_field_16"]);
    assert_eq!(d.run_states["IDLE"], 1);
    assert_eq!(
        (d.killed, d.max_depth, d.trajectories),
        (Some(0), Some(0), Some((1, 1)))
    );
    db.execute_batch("DROP TABLE trajectory_meta").unwrap();
    let (s, d) = c.scan_for_doctor(&ctx(), true);
    assert_eq!(d.trajectories, None);
    assert_eq!(s.health.status, CollectorStatus::Degraded);
    assert_eq!(s.week.unwrap().tokens.total(), 50);
}

fn quota_report() -> serde_json::Value {
    serde_json::json!({"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
        {"name":"Gemini Models","buckets":[
            {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.9025,"reset_time":"2026-07-20T00:00:00Z"},
            {"id":"gemini-5h","window":"5h","remaining_fraction":0.6132,"reset_time":"2026-07-17T15:00:00Z"}]},
        {"name":"Claude and GPT models","buckets":[
            {"id":"3p-weekly","window":"weekly","remaining_fraction":0.9809,"reset_time":"2026-07-20T00:00:00Z"},
            {"id":"3p-5h","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}
    ]}}})
}

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
type Reply = Result<process::Output, &'static str>;

struct MockAgy {
    replies: Mutex<std::collections::VecDeque<Reply>>,
    calls: Arc<AtomicUsize>,
}

impl process::Spawner for MockAgy {
    fn run(&self, _: &Path, args: &[&str], timeout: Duration) -> Reply {
        if args == ["--version"] {
            return Ok(process::Output {
                code: Some(0),
                stdout: b"1.5.21".to_vec(),
                completed_at: at(0),
            });
        }
        assert_eq!(args, ["-p", "/usage", "--output-format", "json"]);
        assert_eq!(timeout, Duration::from_secs(20));
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected agy probe")
    }
}

fn reply(code: i32, value: serde_json::Value, minute: i64) -> Reply {
    Ok(process::Output {
        code: Some(code),
        stdout: serde_json::to_vec(&value).unwrap(),
        completed_at: at(minute) + chrono::Duration::seconds(2),
    })
}

fn live(f: &Fixture, replies: Vec<Reply>) -> (AntigravityCollector, Arc<AtomicUsize>) {
    let mut c = collector(f);
    let calls = Arc::new(AtomicUsize::new(0));
    c.spawner = Box::new(MockAgy {
        replies: Mutex::new(replies.into()),
        calls: calls.clone(),
    });
    c.agy = Some(f.dir.path().join("mock-agy"));
    c.live = Some(quota::LiveQuota::default());
    (c, calls)
}

#[test]
fn quota_is_scoped_and_paced_and_cannot_turn_failure_into_zero() {
    let f = Fixture::new();
    let _db = f.conversation(ROOT, None);
    let mut later = quota_report();
    later["command"]["data"]["groups"][0]["buckets"][1]["remaining_fraction"] = 0.5.into();
    let (mut c, calls) = live(
        &f,
        vec![
            reply(0, quota_report(), 0),
            reply(0, later, 5),
            Err("agy timed out"),
            reply(2, serde_json::Value::Null, 15),
            reply(0, quota_report(), 20),
        ],
    );
    let s = c.scan(&ctx());
    assert!(s.supports(Capability::ProviderQuota) && s.supports(Capability::ResetTimes));
    assert_eq!(s.quota_windows.len(), 4);
    assert_eq!(s.quota_windows[3].resets_at, None);
    for (w, (pct, scope)) in s.quota_windows.iter().zip([
        (9.75, "Gemini"),
        (38.68, "Gemini"),
        (1.91, "Claude & GPT"),
        (0.0, "Claude & GPT"),
    ]) {
        assert!((w.used_percent - pct).abs() < 1e-8);
        assert_eq!(w.scope.as_deref(), Some(scope));
        assert_eq!(w.captured_at, at(0) + chrono::Duration::seconds(2));
        assert!(!w.stale);
    }
    assert_eq!(s.quota_windows[1].kind, QuotaWindowKind::FiveHour);
    assert_eq!(s.quota_windows[0].kind, QuotaWindowKind::Weekly);
    assert_eq!(c.next_poll_at(), Some(at(5)));
    c.scan(&ScanContext {
        now: at(5) - chrono::Duration::seconds(1),
        ..ctx()
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let refreshed = c.scan(&ScanContext {
        now: at(5),
        ..ctx()
    });
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(
        refreshed.quota_windows[1]
            .burn_per_hour
            .is_some_and(|b| b > 0.0)
    );
    let stale = c.scan(&ScanContext {
        now: at(10),
        ..ctx()
    });
    assert_eq!(stale.health.status, CollectorStatus::Degraded);
    assert!(
        stale
            .health
            .message
            .unwrap()
            .contains("stale: agy timed out")
    );
    for (old, w) in refreshed.quota_windows.iter().zip(&stale.quota_windows) {
        assert!(w.stale);
        assert_eq!(old.used_percent, w.used_percent);
        assert_eq!(old.captured_at, w.captured_at);
        assert!(w.burn_per_hour.is_none() && w.projected_exhaustion.is_none());
    }
    let key = c.scan(&ScanContext {
        now: at(15),
        ..ctx()
    });
    assert!(key.quota_windows.is_empty());
    assert!(!key.supports(Capability::ProviderQuota));
    assert_eq!(key.health.status, CollectorStatus::Ok);
    assert!(key.quota_note.unwrap().contains("API-key"));
    assert_eq!(
        c.scan(&ScanContext {
            now: at(20),
            ..ctx()
        })
        .quota_windows
        .len(),
        4
    );
}

use crate::domain::QuotaWindowKind;

#[test]
fn unknown_groups_and_windows_survive_and_drift_degrades_atomically() {
    let f = Fixture::new();
    let _db = f.conversation(ROOT, None);
    let mut json = quota_report();
    json["command"]["data"]["groups"][0]["name"] = "Future models".into();
    json["command"]["data"]["groups"][0]["buckets"][0]["window"] = "monthly".into();
    let mut invalid = json.clone();
    invalid["command"]["data"]["groups"][1]["buckets"][0]["remaining_fraction"] =
        serde_json::Value::Null;
    let mut failed = json.clone();
    failed["status"] = "FAILED".into();
    let (mut c, _) = live(
        &f,
        vec![
            reply(0, json, 0),
            reply(0, invalid, 5),
            reply(0, failed, 10),
            reply(1, serde_json::Value::Null, 15),
        ],
    );
    let s = c.scan(&ctx());
    let w = &s.quota_windows[0];
    assert_eq!(w.kind, QuotaWindowKind::Unknown);
    assert_eq!(w.scope.as_deref(), Some("Future models"));
    assert_eq!(w.window_minutes, None);
    assert!(w.label().contains("monthly"));
    for minute in [5, 10, 15] {
        let s = c.scan(&ScanContext {
            now: at(minute),
            ..ctx()
        });
        assert!(s.quota_windows.iter().all(|w| w.stale));
        assert_eq!(s.quota_windows.len(), 4);
        assert_eq!(s.health.status, CollectorStatus::Degraded);
        if minute < 15 {
            assert!(s.health.message.unwrap().contains("1.5.21"));
        }
    }
}

#[test]
fn offline_never_invokes_agy_including_doctor() {
    struct Never;
    impl process::Spawner for Never {
        fn run(&self, _: &Path, _: &[&str], _: Duration) -> Reply {
            panic!("offline spawned agy")
        }
    }
    let f = Fixture::new();
    let _db = f.conversation(ROOT, None);
    let mut c = collector(&f);
    c.spawner = Box::new(Never);
    assert!(c.scan(&ctx()).quota_windows.is_empty());
    c.live = Some(quota::LiveQuota::default());
    let (s, d) = c.scan_for_doctor(&ctx(), true);
    assert!(s.quota_windows.is_empty() && d.version.is_none());
    assert!(!s.supports(Capability::ProviderQuota));
}

#[cfg(unix)]
#[test]
fn process_timeout_reaps_child_and_uses_home_with_no_stdin() {
    use process::Spawner;
    let shell = Path::new("/bin/sh");
    let output = process::Agy
        .run(
            shell,
            &[
                "-c",
                r#"test "$PWD" = "$HOME" && ! read -r line && printf ok"#,
            ],
            Duration::from_secs(2),
        )
        .unwrap();
    assert_eq!(output.stdout, b"ok");
    assert_eq!(output.code, Some(0));
    let dir = tempfile::tempdir().unwrap();
    let pid = dir.path().join("pid");
    let start = Instant::now();
    let result = process::Agy.run(
        shell,
        &[
            "-c",
            r#"echo $$ > "$1"; exec sleep 20"#,
            "test",
            pid.to_str().unwrap(),
        ],
        Duration::from_millis(200),
    );
    assert!(matches!(result, Err("agy timed out")));
    assert!(start.elapsed() < Duration::from_secs(2));
    #[cfg(target_os = "linux")]
    assert!(
        !Path::new("/proc")
            .join(fs::read_to_string(pid).unwrap().trim())
            .exists()
    );
}

#[test]
fn log_tail_discards_auth_and_collapses_duplicate_reports_without_inventing_quota() {
    use std::io::Write;
    let f = Fixture::new();
    let _db = f.conversation(ROOT, None);
    let dir = f.dir.path().join("log");
    fs::create_dir(&dir).unwrap();
    let when = at(-1).with_timezone(&chrono::Local);
    let path = dir.join(format!("cli-{}.log", when.format("%Y%m%d_%H%M%S")));
    let mut file = fs::File::create(&path).unwrap();
    writeln!(
        file,
        "I{} applyAuthResult: email=synthetic@example.invalid",
        when.format("%m%d %H:%M:%S")
    )
    .unwrap();
    let line = |micro: &str| {
        format!(
            "E{}.{micro} caller] transport error (ResourceExhausted, HTTP 429): Individual quota reached. Resets in 4h35m16s.",
            when.format("%m%d %H:%M:%S")
        )
    };
    writeln!(file, "{}", line("313008")).unwrap();
    write!(file, "{}", line("315763")).unwrap(); // Still being written.
    let mut c = collector(&f);
    let (s, d) = c.scan_for_doctor(&ctx(), true);
    assert_eq!(d.log_hits, Some(1));
    let hit = s.quota_exhaustion.as_ref().unwrap();
    assert_eq!(hit.at, at(-1));
    assert_eq!(hit.resets_at, at(-1) + chrono::Duration::seconds(16516));
    assert!(hit.scope.is_none());
    assert!(s.quota_windows.is_empty());
    assert!(!s.supports(Capability::ProviderQuota));
    assert!(
        !serde_json::to_string(&s)
            .unwrap()
            .contains("synthetic@example")
    );
    writeln!(file).unwrap();
    // A tail that looks valid in the middle of an oversized line is not an event.
    file.write_all(&vec![b'E'; 70 * 1024]).unwrap();
    writeln!(file, "{}", line("500000")).unwrap();
    writeln!(
        file,
        "E0101 00:00:00.000000 ResourceExhausted, HTTP 429: unrelated limit. Resets in 1s."
    )
    .unwrap();
    assert_eq!(c.scan_for_doctor(&ctx(), true).1.log_hits, Some(1));
    let old = ScanContext {
        now: at(8 * 24 * 60),
        ..ctx()
    };
    assert!(c.scan(&old).quota_exhaustion.is_none());
}

#[test]
fn log_group_requires_a_unique_fresh_exhaustion_and_matching_reset() {
    let f = Fixture::new();
    let _db = f.conversation(ROOT, None);
    let dir = f.dir.path().join("log");
    fs::create_dir(&dir).unwrap();
    let local = at(-1).with_timezone(&chrono::Local);
    fs::write(dir.join(format!("cli-{}.log",local.format("%Y%m%d_%H%M%S"))),
        format!("E{}.123000 transport error (ResourceExhausted, HTTP 429): Individual quota reached. Resets in 3h1m.\n",local.format("%m%d %H:%M:%S"))).unwrap();
    let mut unique = quota_report();
    unique["command"]["data"]["groups"][0]["buckets"][1]["remaining_fraction"] = 0.into();
    let mut ambiguous = unique.clone();
    ambiguous["command"]["data"]["groups"][1]["buckets"][1] =
        unique["command"]["data"]["groups"][0]["buckets"][1].clone();
    let (mut c, _) = live(&f, vec![reply(0, unique, 0), reply(0, ambiguous, 5)]);
    assert_eq!(
        c.scan(&ctx()).quota_exhaustion.unwrap().scope.as_deref(),
        Some("Gemini")
    );
    assert!(
        c.scan(&ScanContext {
            now: at(5),
            ..ctx()
        })
        .quota_exhaustion
        .unwrap()
        .scope
        .is_none()
    );
}
