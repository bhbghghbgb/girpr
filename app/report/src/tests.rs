use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use crate::emit::{
    ProgressGuard, ReportProvenance, progress_record, report_record, summary_record, write_line,
};
use crate::ledger::RamOutcome;
use crate::record::{OutputFormat, Record};
use crate::summary::{Extra, Outcome, Summary, SummaryFlags, conditional_extras};

/// The two planes are two renderings of one field list. This is the
/// property the whole module exists to guarantee, so it is pinned on a
/// record with a string field, a number, and a quoted value.
#[test]
fn text_and_json_are_two_renderings_of_one_record() {
    let rec = Record::keyed("SUMMARY")
        .put("total", 4u64)
        .put("word", "a b\"c");
    assert_eq!(rec.text(), "SUMMARY total=4 word=a b\"c");
    assert_eq!(
        rec.json(),
        r#"{"event":"summary","total":4,"word":"a b\"c"}"#,
        "the event name is the label lowercased, and the order is report order"
    );
    assert_eq!(rec.label(), "SUMMARY");
    assert_eq!(
        rec.fields().iter().map(|(k, _)| *k).collect::<Vec<_>>(),
        vec!["total", "word"],
        "field order is report order, which is what both renderings keep"
    );
    // One record, one line, whichever plane is active.
    assert_eq!(rec.render(OutputFormat::Text), rec.text());
    assert_eq!(rec.render(OutputFormat::Json), rec.json());
    assert_eq!(OutputFormat::default(), OutputFormat::Text);
    assert_eq!(OutputFormat::Json.as_str(), "json");
}

/// Backslash escaping is pinned byte-for-byte. The old fast path wrote
/// backslashes raw (invalid JSON for a Windows path); `serde_json` now emits
/// `\\` for them plus its own spelling for control characters.
#[test]
fn json_backslash_and_control_escaping_is_byte_stable() {
    let rec = Record::keyed("SUMMARY")
        .put("artifact", r"C:\tmp\x")
        .put("note", "a\u{1}b\tc");
    assert_eq!(
        rec.json(),
        r#"{"event":"summary","artifact":"C:\\tmp\\x","note":"a\u0001b\tc"}"#
    );
}

#[test]
fn a_saturated_estimate_renders_as_an_unsigned_number_not_a_negative_one() {
    // The plan's aggregates saturate at `u64::MAX`. Rendering that through
    // an `i64` would print `-1`: a byte total with the wrong sign, on both
    // planes. The value is unsigned, so it must print as one.
    let rec = Record::keyed("PLAN").put("est_write_bytes", u64::MAX);
    assert_eq!(
        rec.text(),
        format!("PLAN est_write_bytes={}", u64::MAX),
        "a saturated estimate is the largest unsigned number, not -1"
    );
    assert_eq!(
        rec.json(),
        format!(r#"{{"event":"plan","est_write_bytes":{}}}"#, u64::MAX)
    );
}

#[test]
fn progress_record_counts_done_as_the_three_outcomes() {
    let s = Summary {
        total: 10,
        files_skipped: AtomicU64::new(3),
        files_repaired: AtomicU64::new(2),
        files_failed: AtomicU64::new(1),
        ..Summary::default()
    };
    s.download.settle(123);
    let rec = progress_record(&s);
    assert_eq!(
        rec.text(),
        "PROGRESS done=6 total=10 skipped=3 repaired=2 failed=1 download_bytes=123"
    );
    // `done` and `total` are two numbers on both planes. They are separate
    // fields rather than one pre-joined `6/10` string, because a pre-joined
    // string cannot be a JSON number.
    let v: serde_json::Value = serde_json::from_str(&rec.json()).unwrap();
    assert_eq!(v["event"], "progress");
    assert_eq!(v["done"], 6);
    assert_eq!(v["total"], 10);
}

/// The tallies the fold moves saturate at the top of the range instead of
/// wrapping to a small figure: an outcome tick, the in-place/temp file
/// counts, the kept-bytes tally, and the `done` sum over them.
#[test]
fn outcome_ticks_and_tallies_saturate_instead_of_wrapping() {
    let s = Summary {
        files_skipped: AtomicU64::new(u64::MAX),
        files_inplace: AtomicU64::new(u64::MAX),
        files_temp: AtomicU64::new(u64::MAX),
        kept_bytes: AtomicU64::new(u64::MAX - 1),
        ..Summary::default()
    };
    s.tick_outcome(Outcome::Skipped);
    assert_eq!(s.files_skipped.load(Ordering::Relaxed), u64::MAX);
    s.add_inplace_file();
    s.add_temp_file();
    assert_eq!(s.files_inplace.load(Ordering::Relaxed), u64::MAX);
    assert_eq!(s.files_temp.load(Ordering::Relaxed), u64::MAX);
    s.add_kept_bytes(2);
    assert_eq!(s.kept_bytes.load(Ordering::Relaxed), u64::MAX);
    assert_eq!(s.done(), u64::MAX, "the done sum saturates too");
}

/// `done` on a progress line is the sum of the three counters on that same
/// line — derived from the one loaded triple, so it saturates with them
/// instead of wrapping past them.
#[test]
fn progress_done_is_the_saturating_sum_of_the_loaded_counters() {
    let s = Summary {
        total: 10,
        files_skipped: AtomicU64::new(u64::MAX),
        files_repaired: AtomicU64::new(1),
        files_failed: AtomicU64::new(2),
        ..Summary::default()
    };
    let rec = progress_record(&s);
    assert_eq!(
        rec.text(),
        format!(
            "PROGRESS done={} total=10 skipped={} repaired=1 failed=2 download_bytes=0",
            u64::MAX,
            u64::MAX
        )
    );
}

/// One public `total` means all the work in the run: `SUMMARY total` and
/// `PROGRESS total` read the same all-in figure, while `plan_files=` alone
/// stays on the base plan. No emitted key is added, removed or reordered.
#[test]
fn summary_and_progress_share_the_all_in_total() {
    let s = Summary {
        total: 4,
        plan_file_count: 1,
        files_skipped: AtomicU64::new(3),
        files_repaired: AtomicU64::new(0),
        files_failed: AtomicU64::new(1),
        flags: SummaryFlags {
            limited: true,
            ..SummaryFlags::default()
        },
        ..Summary::default()
    };
    let rec = progress_record(&s);
    let v: serde_json::Value = serde_json::from_str(&rec.json()).unwrap();
    assert_eq!(v["done"], 4);
    assert_eq!(
        v["total"], 4,
        "PROGRESS reads the all-in outcome-tick budget"
    );
    assert_eq!(
        rec.fields().iter().map(|(k, _)| *k).collect::<Vec<_>>(),
        vec![
            "done",
            "total",
            "skipped",
            "repaired",
            "failed",
            "download_bytes"
        ],
        "no new PROGRESS key was introduced"
    );

    let sum = summary_record(&s, 0);
    let sv: serde_json::Value = serde_json::from_str(&sum.json()).unwrap();
    assert_eq!(sv["total"], 4, "SUMMARY reads the very same figure");
    assert_eq!(sv["plan_files"], 1, "plan_files stays base-only");
    assert!(
        sum.text()
            .starts_with("SUMMARY total=4 skipped=3 repaired=0 failed=1")
    );
}

/// The phase's guard is the only owner of the ticker: it skips the immediate
/// first tick, emits once per interval after that, and never emits `SUMMARY`.
///
/// Paused time makes the cadence deterministic instead of sleeping.
#[test]
fn the_progress_guard_ticks_once_per_interval_and_never_emits_a_summary() {
    let logs = girpr_log::test_support::logs_of(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            tokio::time::pause();
            let summary = Arc::new(Summary::default());
            let guard = ProgressGuard::start_with_interval(
                Arc::clone(&summary),
                OutputFormat::Text,
                Duration::from_millis(10),
            );
            // Let the ticker consume its immediate first tick, then let the
            // paused clock pass two full intervals. Auto-advance drives the
            // ticker's timer; the test task's own sleep is what yields to it.
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(25)).await;
            drop(guard);
        });
    });
    assert_eq!(
        logs.lines()
            .filter(|line| line.contains("PROGRESS done="))
            .count(),
        2,
        "one tick per interval, with the immediate first tick skipped:\n{logs}"
    );
    assert!(
        !logs.lines().any(|line| line.contains("SUMMARY ")),
        "the ticker never owns the run's final record:\n{logs}"
    );
}

/// Dropping the guard stops the ticker, including when a phase returns early.
/// Nothing may keep ticking into the next phase.
#[test]
fn dropping_the_progress_guard_stops_the_ticker() {
    let logs = girpr_log::test_support::logs_of(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            tokio::time::pause();
            let summary = Arc::new(Summary::default());
            let guard = ProgressGuard::start_with_interval(
                Arc::clone(&summary),
                OutputFormat::Text,
                Duration::from_millis(10),
            );
            tokio::task::yield_now().await;
            drop(guard);
            // A whole minute of clock after the drop: an unstopped ticker would
            // have emitted thousands of records here.
            tokio::time::advance(Duration::from_secs(60)).await;
            tokio::task::yield_now().await;
        });
    });
    assert_eq!(
        logs.lines()
            .filter(|line| line.contains("PROGRESS done="))
            .count(),
        0,
        "the dropped guard must leave no ticker behind:\n{logs}"
    );
}

#[test]
fn summary_line_keyvalue_and_json_agree() {
    let s = Summary {
        total: 4,
        files_skipped: AtomicU64::new(1),
        files_repaired: AtomicU64::new(2),
        files_failed: AtomicU64::new(1),
        deleted_extra_bytes: AtomicU64::new(20),
        flags: SummaryFlags::default(),
        ..Summary::default()
    };
    s.download.settle(10);
    let rec = summary_record(&s, 3);
    assert_eq!(
        rec.text(),
        "SUMMARY total=4 skipped=1 repaired=2 failed=1 download_bytes=10 deleted_extra_bytes=20 exit=3"
    );
    let json = rec.json();
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["event"], "summary");
    assert_eq!(v["total"], 4);
    assert_eq!(v["skipped"], 1);
    assert_eq!(v["repaired"], 2);
    assert_eq!(v["failed"], 1);
    assert_eq!(v["download_bytes"], 10);
    assert_eq!(v["deleted_extra_bytes"], 20);
    assert_eq!(v["exit"], 3);
    // An unflagged run gains no members at all — that is the whole
    // contract of the conditional keys.
    assert_eq!(v.as_object().unwrap().len(), 8, "{json}");
}

#[test]
fn deleted_byte_accounting_saturates_instead_of_wrapping() {
    let s = Summary::new();
    s.add_deleted_bytes(5);
    s.add_deleted_bytes(7);
    assert_eq!(s.deleted_extra_bytes.load(Ordering::Relaxed), 12);

    s.deleted_extra_bytes.store(u64::MAX - 2, Ordering::Relaxed);
    s.add_deleted_bytes(10);
    assert_eq!(s.deleted_extra_bytes.load(Ordering::Relaxed), u64::MAX);
    s.add_deleted_bytes(1);
    assert_eq!(
        s.deleted_extra_bytes.load(Ordering::Relaxed),
        u64::MAX,
        "a saturated total stays at the ceiling"
    );
}

#[test]
fn conditional_keys_appear_only_when_their_flag_is_active() {
    let mut s = Summary {
        total: 8,
        plan_file_count: 8,
        ..Summary::default()
    };
    s.flags.scoped = true;
    let rec = summary_record(&s, 0);
    let line = rec.text();
    for k in ["scoped=1", "config_bumped=0", "plan_files=8"] {
        assert!(line.contains(k), "{k} missing from {line}");
    }
    assert!(!line.contains("limited"), "{line}");
    assert!(!line.contains("plan_download_bytes"), "{line}");
    assert!(!line.contains("write_bytes"), "{line}");
    assert!(!line.contains("stopped"), "{line}");
    // Fixed fields are untouched; only a tail is appended.
    assert!(line.starts_with("SUMMARY total=8 skipped=0 repaired=0 failed=0 download_bytes=0 deleted_extra_bytes=0 exit=0 "));

    // The same run as JSON: same keys, right types.
    let v: serde_json::Value = serde_json::from_str(&rec.json()).unwrap();
    assert_eq!(v["scoped"], 1);
    assert_eq!(v["config_bumped"], 0);
    assert_eq!(v["plan_files"], 8);
    assert_eq!(v.as_object().unwrap().len(), 11);
}

#[test]
fn every_conditional_key_has_a_known_name_and_typed_rendering() {
    let mut s = Summary {
        total: 3,
        plan_file_count: 3,
        ..Summary::default()
    };
    s.flags = SummaryFlags {
        limited: true,
        scoped: true,
        plan_download_bytes: Some(4242),
        download_bytes_spent: Some(4300),
        write_bytes: Some(77),
        write_bytes_spent: Some(96),
        stopped: Some("--max-write-bytes"),
        config_bumped_zero: false,
        local_manifest: Some("unavailable"),
        repair_mode: Some("inplace"),
        files_inplace: Some(3),
        files_temp: Some(1),
        kept_bytes: Some(900),
        peak_mem_budget_bytes: Some(4096),
        damaged_chunks: Some(7),
        purge_errors: None,
        purge_hidden: None,
        persistent: Some("published"),
        persistent_files: Some(5),
        persistent_repaired: Some(0),
        persistent_failed: Some(0),
        persistent_base_hash: None,
        resume_state: Some("reused"),
        resume_skipped: Some(12),
        staged_hits: None,
        staged_bytes: None,
        trusted: None,
        trusted_bytes: None,
    };
    let rec = summary_record(&s, 5);
    assert_eq!(
        rec.text(),
        "SUMMARY total=3 skipped=0 repaired=0 failed=0 download_bytes=0 deleted_extra_bytes=0 \
             exit=5 limited=1 scoped=1 config_bumped=0 plan_files=3 plan_download_bytes=4242 \
             download_bytes_spent=4300 write_bytes=77 write_bytes_spent=96 \
             repair_mode=inplace inplace=3 temp=1 kept_bytes=900 peak_mem_budget_bytes=4096 \
             damaged_chunks=7 stopped=--max-write-bytes local_manifest=unavailable persistent=published persistent_files=5 persistent_repaired=0 persistent_failed=0 \
             resume_state=reused resume_skipped=12"
    );
    // `stopped` and `local_manifest` are words, not numbers: the JSON plane
    // must say so.
    let v: serde_json::Value = serde_json::from_str(&rec.json()).unwrap();
    assert_eq!(v["stopped"], "--max-write-bytes");
    assert_eq!(v["write_bytes"], 77);
    assert_eq!(v["write_bytes_spent"], 96);
    assert_eq!(v["download_bytes_spent"], 4300);
    assert_eq!(v["plan_download_bytes"], 4242);
    assert_eq!(v["local_manifest"], "unavailable");
    assert_eq!(v["repair_mode"], "inplace");
    assert_eq!(v["inplace"], 3);
    assert_eq!(v["temp"], 1);
    assert_eq!(v["kept_bytes"], 900);
    assert_eq!(v["peak_mem_budget_bytes"], 4096);
    assert_eq!(v["damaged_chunks"], 7);
    assert_eq!(v["persistent"], "published");
    assert_eq!(v["persistent_files"], 5);
    assert_eq!(v["persistent_repaired"], 0);
    assert_eq!(v["persistent_failed"], 0);
    assert_eq!(v["resume_state"], "reused");
    assert_eq!(v["resume_skipped"], 12);
    // Key order is fixed, so two runs' lines diff cleanly.
    let keys: Vec<&str> = conditional_extras(&s).iter().map(Extra::key).collect();
    assert_eq!(
        keys,
        vec![
            "limited",
            "scoped",
            "config_bumped",
            "plan_files",
            "plan_download_bytes",
            "download_bytes_spent",
            "write_bytes",
            "write_bytes_spent",
            "repair_mode",
            "inplace",
            "temp",
            "kept_bytes",
            "peak_mem_budget_bytes",
            "damaged_chunks",
            "stopped",
            "local_manifest",
            "persistent",
            "persistent_files",
            "persistent_repaired",
            "persistent_failed",
            "resume_state",
            "resume_skipped"
        ]
    );
}

/// The persistent tail is flag-only: absent keys leave the old tail untouched,
/// and the five keys keep their published order after `local_manifest`.
#[test]
fn persistent_keys_are_flag_only_and_follow_local_manifest() {
    let clean = Summary::default();
    let rec = summary_record(&clean, 0);
    assert!(!rec.text().contains("persistent"), "{}", rec.text());
    let v: serde_json::Value = serde_json::from_str(&rec.json()).unwrap();
    for key in [
        "persistent",
        "persistent_files",
        "persistent_repaired",
        "persistent_failed",
        "persistent_base_hash",
    ] {
        assert!(v.get(key).is_none(), "{key} leaked into an unflagged line");
    }

    let mut s = Summary {
        total: 2,
        ..Summary::default()
    };
    s.flags.local_manifest = Some("ok");
    s.flags.persistent = Some("suppressed");
    s.flags.persistent_files = Some(3);
    s.flags.persistent_repaired = Some(1);
    s.flags.persistent_failed = Some(0);
    s.flags.persistent_base_hash = Some("omitted");
    let text = summary_record(&s, 0).text();
    assert!(
        text.ends_with(
            "local_manifest=ok persistent=suppressed persistent_files=3 persistent_repaired=1 \
             persistent_failed=0 persistent_base_hash=omitted"
        ),
        "{text}"
    );
    let keys: Vec<&str> = conditional_extras(&s).iter().map(Extra::key).collect();
    assert_eq!(keys.last(), Some(&"persistent_base_hash"));
}

/// The resume keys are flag-only too: absent keys leave both the text line and
/// the JSON object untouched, and present keys follow the persistent group.
#[test]
fn resume_keys_are_flag_only_and_follow_the_persistent_group() {
    let clean = Summary::default();
    let rec = summary_record(&clean, 0);
    assert!(!rec.text().contains("resume_state"), "{}", rec.text());
    assert!(!rec.text().contains("resume_skipped"), "{}", rec.text());
    let v: serde_json::Value = serde_json::from_str(&rec.json()).unwrap();
    assert!(v.get("resume_state").is_none());
    assert!(v.get("resume_skipped").is_none());

    let mut s = Summary {
        total: 2,
        ..Summary::default()
    };
    s.flags.persistent = Some("published");
    s.flags.persistent_base_hash = Some("omitted");
    s.flags.resume_state = Some("updated");
    s.flags.resume_skipped = Some(3);
    let text = summary_record(&s, 0).text();
    assert!(
        text.ends_with(
            "persistent=published persistent_base_hash=omitted resume_state=updated resume_skipped=3"
        ),
        "{text}"
    );
    let keys: Vec<&str> = conditional_extras(&s).iter().map(Extra::key).collect();
    assert_eq!(
        &keys[keys.len() - 4..],
        &[
            "persistent",
            "persistent_base_hash",
            "resume_state",
            "resume_skipped"
        ]
    );
}

/// The staged/trusted keys are flag-only too: absent on an unflagged run,
/// and when present they follow the resume group in the pinned order
/// `staged_hits`, `staged_bytes`, `trusted`, `trusted_bytes`. The atomics
/// behind the first two are copied by `snapshot`.
#[test]
fn staged_and_trusted_keys_are_flag_only_after_resume_and_snapshot() {
    let clean = Summary::default();
    let rec = summary_record(&clean, 0);
    for key in ["staged_hits", "staged_bytes", "trusted", "trusted_bytes"] {
        assert!(!rec.text().contains(key), "{key} leaked: {}", rec.text());
    }
    let v: serde_json::Value = serde_json::from_str(&rec.json()).unwrap();
    for key in ["staged_hits", "staged_bytes", "trusted", "trusted_bytes"] {
        assert!(v.get(key).is_none(), "{key} leaked into an unflagged line");
    }

    let mut s = Summary {
        total: 2,
        ..Summary::default()
    };
    s.flags.resume_state = Some("reused");
    s.flags.resume_skipped = Some(3);
    s.flags.staged_hits = Some(2);
    s.flags.staged_bytes = Some(150);
    s.flags.trusted = Some(4);
    s.flags.trusted_bytes = Some(4096);
    let text = summary_record(&s, 0).text();
    assert!(
        text.ends_with(
            "resume_state=reused resume_skipped=3 staged_hits=2 staged_bytes=150 \
             trusted=4 trusted_bytes=4096"
        ),
        "{text}"
    );
    let keys: Vec<&str> = conditional_extras(&s).iter().map(Extra::key).collect();
    assert_eq!(
        &keys[keys.len() - 4..],
        &["staged_hits", "staged_bytes", "trusted", "trusted_bytes"]
    );
    let v: serde_json::Value = serde_json::from_str(&summary_record(&s, 0).json()).unwrap();
    assert_eq!(v["staged_hits"], 2);
    assert_eq!(v["staged_bytes"], 150);
    assert_eq!(v["trusted"], 4);
    assert_eq!(v["trusted_bytes"], 4096);

    // The hit counter adds both halves; the bytes-only tally adds just its
    // own. A snapshot copies both, and later stores to the source do not
    // reach it.
    let t = Summary::default();
    t.add_staged_hit(100);
    t.add_staged_hit(50);
    t.add_staged_bytes(25);
    let snap = t.snapshot();
    assert_eq!(snap.staged_hits.load(Ordering::Relaxed), 2);
    assert_eq!(snap.staged_bytes.load(Ordering::Relaxed), 175);
    t.add_staged_hit(1000);
    assert_eq!(snap.staged_hits.load(Ordering::Relaxed), 2);
    assert_eq!(snap.staged_bytes.load(Ordering::Relaxed), 175);
}

/// `local_manifest` is about the run, not a verdict on it, so it must not
/// appear when no local version was ever known — and must not drag
/// `limited`/`scoped`/`plan_files` along with it.
#[test]
fn local_manifest_stands_alone() {
    for value in ["ok", "unavailable"] {
        let mut s = Summary {
            total: 2,
            ..Summary::default()
        };
        s.flags.local_manifest = Some(value);
        let rec = summary_record(&s, 0);
        let line = rec.text();
        assert!(line.contains(&format!("local_manifest={value}")), "{line}");
        assert!(!line.contains("limited"), "{line}");
        assert!(!line.contains("scoped"), "{line}");
        assert!(!line.contains("plan_files"), "{line}");
        assert!(!line.contains("config_bumped"), "{line}");
        let v: serde_json::Value = serde_json::from_str(&rec.json()).unwrap();
        assert_eq!(v["local_manifest"], value);
    }
    // Absent when there was no local version to look up.
    let s = Summary {
        total: 2,
        ..Summary::default()
    };
    let rec = summary_record(&s, 0);
    assert!(!rec.text().contains("local_manifest"));
    let v: serde_json::Value = serde_json::from_str(&rec.json()).unwrap();
    assert!(v.get("local_manifest").is_none(), "{rec:?}");
}

/// The purge walk's failures and scope-hidden paths are facts about the run,
/// independent of any ceiling. They appear only when non-zero, stay numeric on
/// both planes, and do not drag any other conditional key along with them.
#[test]
fn purge_diagnostics_are_numeric_facts_and_only_when_nonzero() {
    let mut s = Summary {
        total: 2,
        ..Summary::default()
    };
    s.flags.purge_errors = Some(3);
    s.flags.purge_hidden = Some(5);
    let rec = summary_record(&s, 0);
    let line = rec.text();
    assert!(
        line.contains("purge_errors=3 purge_hidden=5"),
        "fixed order, no other key between them: {line}"
    );
    assert!(!line.contains("limited"), "{line}");
    assert!(!line.contains("scoped"), "{line}");
    assert!(!line.contains("stopped"), "{line}");
    let v: serde_json::Value = serde_json::from_str(&rec.json()).unwrap();
    assert_eq!(v["purge_errors"], 3);
    assert_eq!(v["purge_hidden"], 5);

    // A clean or unpurged run emits neither key; the default tail stays empty
    // so its SUMMARY is byte-identical to one that never had these fields.
    let clean = Summary {
        total: 2,
        ..Summary::default()
    };
    let clean_rec = summary_record(&clean, 0);
    assert!(!clean_rec.text().contains("purge_errors"));
    assert!(!clean_rec.text().contains("purge_hidden"));
    let clean_v: serde_json::Value = serde_json::from_str(&clean_rec.json()).unwrap();
    assert!(clean_v.get("purge_errors").is_none());
    assert!(clean_v.get("purge_hidden").is_none());
}

#[test]
fn snapshot_copies_every_counter() {
    let s = Summary {
        total: 7,
        plan_file_count: 7,
        files_skipped: AtomicU64::new(1),
        check_damaged_chunks: AtomicU64::new(3),
        check_damaged_chunks_measured: AtomicBool::new(true),
        ..Summary::default()
    };
    s.download.settle(9);
    match s.acquire_ram(9) {
        RamOutcome::Held(permit) => drop(permit),
        RamOutcome::Cancelled => panic!("no stop was set"),
    }
    let snap = s.snapshot();
    assert_eq!(snap.total, 7);
    assert_eq!(snap.plan_file_count, 7);
    assert_eq!(snap.files_skipped.load(Ordering::Relaxed), 1);
    assert_eq!(snap.check_damaged_chunks(), Some(3));
    assert_eq!(snap.download.settled(), 9);
    assert_eq!(
        snap.peak_mem_budget_bytes(),
        9,
        "the snapshot carries the gate's peak"
    );
    assert_eq!(snap.flags, SummaryFlags::default());
    // Mutating the source afterwards must not touch the snapshot.
    s.files_skipped.store(5, Ordering::Relaxed);
    s.check_damaged_chunks.store(4, Ordering::Relaxed);
    assert_eq!(snap.files_skipped.load(Ordering::Relaxed), 1);
    assert_eq!(snap.check_damaged_chunks(), Some(3));
}

/// A default `Summary` has not measured the check's tally, so it must not
/// report zero as if a clean check had produced it.
#[test]
fn an_unmeasured_check_tally_is_not_zero() {
    assert_eq!(Summary::default().check_damaged_chunks(), None);

    let measured_zero = Summary {
        check_damaged_chunks_measured: AtomicBool::new(true),
        ..Summary::default()
    };
    assert_eq!(measured_zero.check_damaged_chunks(), Some(0));

    let snapped = measured_zero.snapshot();
    assert_eq!(
        snapped.check_damaged_chunks(),
        Some(0),
        "a snapshot keeps the measured-zero distinction"
    );
}

/// The report crate borrows scalars, not DTOs: the caller extracts the same
/// strings and the renderer emits the same bytes. Keeping the fixtures here as
/// literals is what keeps this crate independent of `girpr-fetch`.
#[test]
fn report_record_reports_versions_and_api_fields() {
    let diff_tags = vec!["5.0.0".to_string(), "5.1.0".to_string()];
    let audio: HashSet<girpr_audio_language::AudioCode> = [
        girpr_audio_language::AudioCode::JA_JP,
        girpr_audio_language::AudioCode::EN_US,
    ]
    .into_iter()
    .collect();
    let rec = report_record(&ReportProvenance {
        local_version: &Some("4.0.0".to_string()),
        latest_version: "5.1.0",
        biz: "hk4e_global",
        exe_file_name: "YuanShen.exe",
        default_download_mode: "DOWNLOAD_MODE_CHUNK",
        branch: "main",
        package_id: "pkg1",
        build_id: "build42",
        diff_tags: &diff_tags,
        audio_langs: &audio,
    });
    let line = rec.text();
    assert!(
        line.starts_with("REPORT local_version=4.0.0 latest_version=5.1.0 biz=hk4e_global"),
        "{line}"
    );
    assert!(line.contains("exe=YuanShen.exe"), "{line}");
    assert!(line.contains("download_mode=DOWNLOAD_MODE_CHUNK"), "{line}");
    assert!(line.contains("branch=main"), "{line}");
    assert!(line.contains("package_id=pkg1"), "{line}");
    assert!(line.contains("build_id=build42"), "{line}");
    assert!(line.contains("audio_langs=en-us,ja-jp"), "{line}");
    assert!(line.contains("diff_tags=5.0.0,5.1.0"), "{line}");
}

#[test]
fn report_record_says_none_for_an_absent_local_version() {
    let diff_tags: Vec<String> = Vec::new();
    let audio: HashSet<girpr_audio_language::AudioCode> = HashSet::new();
    let rec = report_record(&ReportProvenance {
        local_version: &None,
        latest_version: "3.0.0",
        biz: "hk4e_cn",
        exe_file_name: "GenshinImpact.exe",
        default_download_mode: "DOWNLOAD_MODE_CHUNK",
        branch: "",
        package_id: "",
        build_id: "b1",
        diff_tags: &diff_tags,
        audio_langs: &audio,
    });
    let v: serde_json::Value = serde_json::from_str(&rec.json()).unwrap();
    assert_eq!(v["event"], "report");
    assert_eq!(v["local_version"], "none");
    assert_eq!(v["latest_version"], "3.0.0");
    assert_eq!(v["biz"], "hk4e_cn");
    assert_eq!(v["exe"], "GenshinImpact.exe");
    assert_eq!(v["audio_langs"], "");
}

/// A writer whose reader has gone away: it fails on the first write, exactly
/// as process stdout does after `| head`.
struct BrokenPipeWriter;

impl std::io::Write for BrokenPipeWriter {
    fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "closed",
        ))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A writer that accepts one byte and then makes no more progress.
struct ShortWriter(usize);

impl std::io::Write for ShortWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = buf.len().min(1).min(self.0);
        if n == 1 {
            self.0 = 0;
            Ok(1)
        } else {
            Ok(0)
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct VecWriter(Vec<u8>);

impl std::io::Write for VecWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_closed_stdout_returns_the_error_instead_of_panicking() {
    // `emit` handles this error and carries on; here the seam itself must only
    // report it, so the caller has something to handle rather than a panic.
    let err = write_line(&mut BrokenPipeWriter, "SUMMARY total=1").unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe);
}

#[test]
fn a_short_write_is_reported_and_not_retried_forever() {
    let mut out = ShortWriter(1);
    let err = write_line(&mut out, "SUMMARY total=1").unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::WriteZero);
}

#[test]
fn a_successful_write_is_the_line_and_exactly_one_newline() {
    let mut out = VecWriter(Vec::new());
    write_line(&mut out, "SUMMARY total=1").unwrap();
    assert_eq!(out.0, b"SUMMARY total=1\n");
}
