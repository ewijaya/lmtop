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
}
