//! Resource ceilings. See
//! `docs/girpr/scope-limitations.md`.
//!
//! **Every ceiling here is an enforcement bound, not a selector.** A run whose
//! plan exceeds one *refuses before it does the work*. There is deliberately no
//! admission: "take the first N" / "take the cheapest N" is a selection, not an
//! enforcement, and it wants its own name.
//!
//! That reframing is what makes the two tiers complementary rather than
//! redundant: `--include` **selects**, a ceiling **verifies the selection**. With
//! `--include "<the 8 you meant>" --max-files 8`, a correct glob repairs 8 files
//! and exits `0`, and a typo exits `5` having repaired nothing — instead of
//! quietly repairing 8 *wrong* files and exiting `0`.
//!
//! Two shapes of enforcement exist, and they are not interchangeable:
//!
//! | shape | when | suits |
//! |---|---|---|
//! | **pre-flight refusal** | after the plan exists, before any mutation | anything predictable from the plan: file count, download bytes, delete bytes |
//! | **runtime hard stop** | mid-flight, when a counter crosses the line | anything not predictable from the plan: bytes written into the install |
//!
//! Both produce exit `5`. Both are implemented here as pure predicates over a
//! finished plan; the impure side (the ledger the runtime stops read) lives in
//! [`ledger`](super::ledger).

use girpr_repair_plan::{PurgePlan, RepairPlan};

/// What the pre-flight predicates are allowed to look at.
///
/// A struct rather than a three-argument call, because the inputs grow with
/// every ceiling and the caller should not have to remember which is which.
pub struct Preflight<'a> {
    /// The (already scope-filtered) repair plan.
    pub plan: &'a RepairPlan,
    /// Download estimate for `plan`, already computed against the local reuse
    /// map — see [`RepairPlan::est_download_bytes`]. Passed in rather than
    /// recomputed so the number the ceiling is checked against is the same
    /// number the `PLAN` line and `SUMMARY plan_download_bytes` report.
    pub est_download_bytes: u64,
    /// The purge plan, when a purge flag is set and this is not `--check-only`.
    /// `None` means "nothing is a delete candidate", which any delete ceiling
    /// trivially satisfies.
    pub purge: Option<&'a PurgePlan>,
    /// Persistent asset count, after the path scope. Joined to the filtered
    /// plan's count for `--max-files`. Zero on an unflagged run, which is why
    /// no existing ceiling verdict changes.
    pub persistent_files: u64,
    /// Full persistent file sizes, joined to the filtered plan's download
    /// estimate for `--max-download-bytes`. Zero on an unflagged run.
    pub persistent_bytes: u64,
}

/// The manually requested ceilings. `None` = not requested, which is what keeps
/// an unflagged run byte-identical to an un-limited one.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// `--max-files`: planned file count.
    pub files: Option<u64>,
    /// `--max-download-bytes`: estimated chunk downloads for the plan.
    pub download_bytes: Option<u64>,
    /// `--max-write-bytes`: cumulative bytes written into the install.
    pub write_bytes: Option<u64>,
    /// `--max-verified-download-bytes`: the **settled** download bytes — the
    /// bytes of the files that were actually repaired.
    ///
    /// Not a refusal: the split between the traffic a run caused and the
    /// bytes it was allowed to spend is only known at runtime, so this is a
    /// mid-flight stop and nothing else.
    pub verified_download_bytes: Option<u64>,
    /// `--max-verified-write-bytes`: the **settled** write bytes — the bytes
    /// the repair actually wrote into the install.
    ///
    /// Not a refusal, for the same reason as the download one.
    pub verified_write_bytes: Option<u64>,
    /// `--max-delete-bytes`: bytes one delete pass would delete. Each pass
    /// (the cleanup passes and the stale sweep) is charged on its own
    /// total, the way the post-repair re-plan is charged separately from
    /// the up-front plan.
    pub delete_bytes: Option<u64>,
    /// `--max-global-mem-budget-bytes` (alias `--max-mem-budget-bytes`): the
    /// global RAM pool `G` all in-flight jobs share.
    ///
    /// Not a refusal: a job that cannot charge its bytes waits until enough
    /// is released, then proceeds with the same tier. It is a ceiling all the
    /// same — a *requested* one — so it counts towards `limited=1`.
    pub global_mem_budget_bytes: Option<u64>,
    /// `--max-job-mem-budget-bytes`: the per-job memory budget `J` a repair
    /// rung is compared against.
    ///
    /// Not a refusal either: a file whose preferred rung needs more is
    /// repaired by the next cheaper rung instead, which produces the same
    /// file with less reuse. A requested ceiling, so it counts towards
    /// `limited=1` too.
    pub job_mem_budget_bytes: Option<u64>,
}

impl Limits {
    /// `true` when any ceiling was requested → `SUMMARY limited=1`.
    pub fn is_active(&self) -> bool {
        self.files.is_some()
            || self.download_bytes.is_some()
            || self.write_bytes.is_some()
            || self.verified_download_bytes.is_some()
            || self.verified_write_bytes.is_some()
            || self.delete_bytes.is_some()
            || self.global_mem_budget_bytes.is_some()
            || self.job_mem_budget_bytes.is_some()
    }

    /// The per-job cap a repair rung is compared against (R6).
    ///
    /// `J_eff = min(explicit J or ∞, G if G is set)`: a job never asks for
    /// more than the pool can ever hold, so its admission wait can terminate;
    /// with only the pool set, a job's cap is the pool, which keeps
    /// `--max-global-mem-budget-bytes N`'s old demotion threshold. Both unset
    /// ⇒ `None` (unlimited). `G = 0` implies `J_eff = 0` (the zero-RAM rung).
    pub fn effective_mem_budget_bytes(&self) -> Option<u64> {
        match (self.job_mem_budget_bytes, self.global_mem_budget_bytes) {
            (Some(job), Some(pool)) => Some(job.min(pool)),
            (Some(job), None) => Some(job),
            (None, pool) => pool,
        }
    }

    /// Every tripped **pre-flight** ceiling, in flag order.
    ///
    /// Checked against the **filtered** plan, never the raw one: `--max-files N`
    /// must mean "the files the scope selected", so filtering first is what
    /// makes the flag usable at all instead of refusing on every real install.
    /// The persistent figures are joined to that same filtered set: a ceiling
    /// bounds the work a run will do, and the persistent half is work. Neither
    /// half may be checked alone, or 8 base + 5 persistent files slip through
    /// `--max-files 10` (and 80 + 40 bytes through `--max-download-bytes 100`).
    /// One summed hit per ceiling, not one per addend.
    pub fn check_preflight(&self, pf: Preflight<'_>) -> Vec<LimitHit> {
        let mut hits = Vec::new();
        if let Some(limit) = self.files {
            let actual = (pf.plan.len() as u64).saturating_add(pf.persistent_files);
            if actual > limit {
                hits.push(LimitHit::Exceeded {
                    what: "--max-files",
                    key: "plan_files",
                    actual,
                    limit,
                });
            }
        }
        if let Some(limit) = self.download_bytes {
            // Persistent bytes are full-file sizes known from the manifest, so
            // the joined figure is exact: a `--max-download-bytes 0` run under
            // the flag cannot spend a base or a hotfix byte.
            let actual = pf.est_download_bytes.saturating_add(pf.persistent_bytes);
            if actual > limit {
                hits.push(LimitHit::Exceeded {
                    what: "--max-download-bytes",
                    key: "plan_download_bytes",
                    actual,
                    limit,
                });
            }
        }
        if let Some(limit) = self.delete_bytes {
            // A ceiling is a promise about an exact delete set. A plan with
            // walk/stat failures is a lower bound, so it cannot enforce that
            // promise at all — refuse for the cause, not for a byte figure
            // that is known to be short. No purge plan means no candidates.
            if let Some(purge) = pf.purge {
                if purge.errors > 0 {
                    hits.push(LimitHit::incomplete_purge(purge.errors));
                } else if purge.total_bytes > limit {
                    hits.push(delete_hit(limit, purge.total_bytes));
                }
            }
        }
        hits
    }

    /// The delete ceiling against **one** purge plan.
    ///
    /// Used twice, and the distinction matters. The pre-flight
    /// [`Self::check_preflight`] call sees the up-front plan, which is the union
    /// of both passes for everything that exists when the run starts. This one
    /// is for the post-repair re-plan, whose candidates include `*.tmp` files
    /// the repair created and which therefore did not exist at assert time —
    /// they are only countable once the repair is done. Deletion is the one
    /// irreversible act in the tool, so both passes are checked rather than
    /// assumed.
    ///
    /// An incomplete plan (`errors > 0`) is refused for that cause, not for a
    /// byte figure: `total_bytes` is a lower bound in that case.
    pub fn check_delete(&self, purge: &PurgePlan) -> Option<LimitHit> {
        let limit = self.delete_bytes?;
        if purge.errors > 0 {
            return Some(LimitHit::incomplete_purge(purge.errors));
        }
        (purge.total_bytes > limit).then(|| delete_hit(limit, purge.total_bytes))
    }
}

fn delete_hit(limit: u64, actual: u64) -> LimitHit {
    LimitHit::Exceeded {
        what: "--max-delete-bytes",
        key: "purge_bytes",
        actual,
        limit,
    }
}

/// One tripped ceiling. The shape is lifted from `gircap`'s budget for the
/// `describe()` habit, not for the code — the crates share nothing by design.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitHit {
    /// A counted metric went over its ceiling.
    Exceeded {
        /// The flag as the user typed it, so the message is actionable.
        what: &'static str,
        /// Metric name, from the `SUMMARY` vocabulary.
        key: &'static str,
        actual: u64,
        limit: u64,
    },
    /// `--max-delete-bytes` was set, but the purge plan is incomplete
    /// (`PurgePlan::errors > 0`) so `total_bytes` is only a lower bound.
    ///
    /// Deliberately not an `Exceeded` hit: the byte figures are not the
    /// reason, and quoting them would suggest the ceiling had been evaluated
    /// against an exact set.
    IncompletePurge { errors: u64 },
}

impl LimitHit {
    fn incomplete_purge(errors: u64) -> Self {
        Self::IncompletePurge { errors }
    }

    /// One line naming the flag, the shortfall, and the way out.
    pub fn describe(&self) -> String {
        match *self {
            Self::Exceeded {
                what,
                key,
                actual,
                limit,
            } => format!(
                "{what} exceeded: {key}={actual} limit={limit} \
                 (refusing before doing any work; raise the limit or narrow --include)"
            ),
            Self::IncompletePurge { errors } => format!(
                "--max-delete-bytes cannot be enforced: purge_errors={errors} \
                 (the purge plan is incomplete, so its byte total is only a lower bound; \
                 refusing before deleting anything — fix the unreadable path or remove --max-delete-bytes)"
            ),
        }
    }
}

impl std::fmt::Display for LimitHit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.describe())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use girpr_repair_plan::{PlannedFile, PurgeCandidate};
    use std::path::PathBuf;
    use std::sync::Arc;

    fn plan(n: usize) -> RepairPlan {
        RepairPlan::from_files(
            "9.9",
            (0..n)
                .map(|i| PlannedFile {
                    rel: format!("f{i}.dat"),
                    size: 1,
                    md5: String::new(),
                    url_prefix: Arc::from(""),
                    chunks: vec![],
                })
                .collect(),
        )
    }

    fn purge(total: u64) -> PurgePlan {
        PurgePlan {
            files: vec![PurgeCandidate {
                rel: "orphan.dat".into(),
                path: PathBuf::from("orphan.dat"),
                bytes: total,
            }],
            dirs: vec![],
            total_bytes: total,
            hidden: 0,
            errors: 0,
        }
    }

    /// The pre-flight context a test most often wants: a plan, a zero download
    /// estimate, and no purge.
    fn pf<'a>(plan: &'a RepairPlan) -> Preflight<'a> {
        Preflight {
            plan,
            est_download_bytes: 0,
            purge: None,
            persistent_files: 0,
            persistent_bytes: 0,
        }
    }

    fn pf_full<'a>(plan: &'a RepairPlan, est: u64, purge: &'a PurgePlan) -> Preflight<'a> {
        Preflight {
            plan,
            est_download_bytes: est,
            purge: Some(purge),
            persistent_files: 0,
            persistent_bytes: 0,
        }
    }

    fn no_limits_means_nothing_is_active_and_nothing_trips() {
        let l = Limits::default();
        let p = plan(3_000);
        let purge = purge(10_000);
        assert!(!l.is_active());
        assert!(l.check_preflight(pf_full(&p, 1 << 30, &purge)).is_empty());
    }

    fn the_boundary_does_not_trip() {
        // "> N" not ">= N": a run that exactly fits must be allowed.
        let l = Limits {
            files: Some(8),
            ..Default::default()
        };
        let p8 = plan(8);
        let p9 = plan(9);
        assert!(l.check_preflight(pf(&p8)).is_empty());
        assert_eq!(l.check_preflight(pf(&p9)).len(), 1);
    }

    fn max_files_is_checked_against_the_plan_not_the_manifest() {
        let l = Limits {
            files: Some(0),
            ..Default::default()
        };
        let p0 = plan(0);
        let p1 = plan(1);
        assert_eq!(l.check_preflight(pf(&p0)).len(), 0);
        let hits = l.check_preflight(pf(&p1));
        assert_eq!(
            hits[0],
            LimitHit::Exceeded {
                what: "--max-files",
                key: "plan_files",
                actual: 1,
                limit: 0,
            }
        );
    }

    fn delete_bytes_is_zero_without_a_purge_plan() {
        // No purge flag → nothing is a delete candidate, so any ceiling holds.
        let l = Limits {
            delete_bytes: Some(10),
            ..Default::default()
        };
        let p = plan(1);
        assert!(l.check_preflight(pf(&p)).is_empty());
        assert_eq!(l.check_preflight(pf_full(&p, 0, &purge(11))).len(), 1);
        assert!(l.check_preflight(pf_full(&p, 0, &purge(10))).is_empty());
    }

    fn download_bytes_uses_the_estimate_it_was_given() {
        // The estimate arrives pre-computed from the local reuse map, so the
        // ceiling, the PLAN line and SUMMARY all quote one number.
        let l = Limits {
            download_bytes: Some(100),
            ..Default::default()
        };
        let p = plan(3);
        assert!(l.check_preflight(pf_full(&p, 100, &purge(0))).is_empty());
        let hits = l.check_preflight(pf_full(&p, 101, &purge(0)));
        assert_eq!(
            hits[0],
            LimitHit::Exceeded {
                what: "--max-download-bytes",
                key: "plan_download_bytes",
                actual: 101,
                limit: 100,
            }
        );
    }

    fn every_tripped_ceiling_is_reported_not_just_the_first() {
        let l = Limits {
            files: Some(1),
            download_bytes: Some(0),
            delete_bytes: Some(1),
            write_bytes: None,
            verified_download_bytes: None,
            verified_write_bytes: None,
            global_mem_budget_bytes: None,
            job_mem_budget_bytes: None,
        };
        let p = plan(5);
        let hits = l.check_preflight(pf_full(&p, 7, &purge(9)));
        let names: Vec<&str> = hits
            .iter()
            .map(|h| match h {
                LimitHit::Exceeded { what, .. } => *what,
                LimitHit::IncompletePurge { .. } => "--max-delete-bytes",
            })
            .collect();
        assert_eq!(
            names,
            vec!["--max-files", "--max-download-bytes", "--max-delete-bytes"]
        );
    }

    fn check_delete_is_the_same_predicate_the_preflight_uses() {
        // The post-repair pass re-checks the ceiling against its own re-plan.
        // That re-plan can only shrink (a successful repair promotes every
        // `.tmp` it creates), so there is no integration case that can drive
        // this branch - the predicate itself is pinned here instead, and
        // `post::run` carries the reasoning in a comment.
        let l = Limits {
            delete_bytes: Some(10),
            ..Default::default()
        };
        assert!(l.check_delete(&purge(10)).is_none(), "the boundary passes");
        let hit = l.check_delete(&purge(11)).expect("11 > 10");
        assert_eq!(
            hit,
            LimitHit::Exceeded {
                what: "--max-delete-bytes",
                key: "purge_bytes",
                actual: 11,
                limit: 10,
            }
        );
        // Same verdict as the pre-flight form, on the same plan.
        let p = plan(1);
        assert_eq!(l.check_preflight(pf_full(&p, 0, &purge(11))).len(), 1);
        // No flag → no check at all.
        assert!(Limits::default().check_delete(&purge(1 << 30)).is_none());
    }

    fn a_hit_describes_itself_in_the_words_a_user_acted_on() {
        let hit = LimitHit::Exceeded {
            what: "--max-files",
            key: "plan_files",
            actual: 3000,
            limit: 8,
        };
        assert_eq!(
            hit.describe(),
            "--max-files exceeded: plan_files=3000 limit=8 \
             (refusing before doing any work; raise the limit or narrow --include)"
        );
        assert_eq!(hit.to_string(), hit.describe());
    }

    /// N-19: a purge plan with walk/stat failures has a `total_bytes` that is
    /// only a lower bound. With a delete ceiling set, both checks refuse for
    /// that cause instead of comparing the short figure.
    fn a_ceiling_refuses_an_incomplete_purge_plan_in_both_checks() {
        let l = Limits {
            delete_bytes: Some(10),
            ..Default::default()
        };
        let incomplete = PurgePlan {
            errors: 2,
            ..purge(5)
        };
        let hit = l
            .check_delete(&incomplete)
            .expect("an incomplete plan cannot enforce the ceiling");
        assert_eq!(hit, LimitHit::IncompletePurge { errors: 2 });

        let p = plan(1);
        let hits = l.check_preflight(pf_full(&p, 0, &incomplete));
        assert_eq!(hits, vec![LimitHit::IncompletePurge { errors: 2 }]);
        // The message names the cause, not a byte overrun.
        assert!(hit.describe().contains("purge_errors=2"), "{hit}");
        assert!(
            hit.describe().contains("lower bound"),
            "the message says why the byte total is unusable: {hit}"
        );
        assert_ne!(
            hit.describe(),
            delete_hit(0, 0).describe(),
            "an incomplete plan is not a plain byte overrun"
        );
    }

    /// Without a ceiling nothing changes: the plan stays diagnostic and the
    /// run warns-and-deletes exactly as before.
    fn no_delete_ceiling_leaves_an_incomplete_purge_plan_alone() {
        let incomplete = PurgePlan {
            errors: 3,
            ..purge(1 << 30)
        };
        let p = plan(1);
        assert!(
            Limits::default()
                .check_preflight(pf_full(&p, 0, &incomplete))
                .is_empty()
        );
        assert!(Limits::default().check_delete(&incomplete).is_none());
        // And a pre-flight context with no purge plan is still a no-op.
        let ceiling = Limits {
            delete_bytes: Some(1),
            ..Default::default()
        };
        assert!(ceiling.check_preflight(pf(&p)).is_empty());
    }

    /// Persistent bytes and files join the same two ceilings. The extra
    /// figures are zero for a legacy caller, so the old verdicts above are
    /// unchanged; under the flag each hit names the joined figure, never an
    /// addend on its own.
    fn persistent_files_and_bytes_join_the_existing_ceilings() {
        let p = plan(1);
        let mut base_pf = pf(&p);
        base_pf.persistent_files = 2;
        base_pf.persistent_bytes = 64;

        let zero = Limits {
            files: Some(0),
            download_bytes: Some(0),
            ..Default::default()
        };
        let hits = zero.check_preflight(base_pf);
        let keys_and_actuals: Vec<(&str, u64)> = hits
            .iter()
            .map(|h| match h {
                LimitHit::Exceeded { key, actual, .. } => (*key, *actual),
                LimitHit::IncompletePurge { .. } => ("purge", 0),
            })
            .collect();
        assert_eq!(
            keys_and_actuals,
            vec![("plan_files", 3), ("plan_download_bytes", 64)],
            "one summed hit per ceiling, with the joined figure"
        );
        for (hit, what) in hits.iter().zip(["--max-files", "--max-download-bytes"]) {
            assert!(
                matches!(hit, LimitHit::Exceeded { .. }),
                "no addend keeps its own key: {hit:?}"
            );
            assert!(hit.describe().contains(what), "{hit}");
        }

        let enough = Limits {
            files: Some(3),
            download_bytes: Some(64),
            ..Default::default()
        };
        let mut boundary = pf(&p);
        boundary.persistent_files = 2;
        boundary.persistent_bytes = 64;
        assert!(
            enough.check_preflight(boundary).is_empty(),
            "the joined boundary passes"
        );
    }

    /// Neither addend crosses a ceiling on its own — only their sum does.
    /// These are the two shapes a joined pre-flight check must catch.
    fn a_ceiling_refuses_when_base_and_persistent_totals_join_past_it() {
        let p = plan(8);
        let files = Limits {
            files: Some(10),
            ..Default::default()
        };
        assert!(
            files.check_preflight(pf(&p)).is_empty(),
            "8 base files alone fit under 10"
        );
        let mut scoped = pf(&p);
        scoped.persistent_files = 5;
        assert_eq!(
            files.check_preflight(scoped),
            vec![LimitHit::Exceeded {
                what: "--max-files",
                key: "plan_files",
                actual: 13,
                limit: 10,
            }],
            "8 + 5 files must be refused, with the summed figure"
        );

        let bytes = Limits {
            download_bytes: Some(100),
            ..Default::default()
        };
        assert!(
            bytes.check_preflight(pf_full(&p, 80, &purge(0))).is_empty(),
            "80 base bytes alone fit under 100"
        );
        let no_purge = purge(0);
        let mut scoped = pf_full(&p, 80, &no_purge);
        scoped.persistent_bytes = 40;
        assert_eq!(
            bytes.check_preflight(scoped),
            vec![LimitHit::Exceeded {
                what: "--max-download-bytes",
                key: "plan_download_bytes",
                actual: 120,
                limit: 100,
            }],
            "80 + 40 bytes must be refused, with the summed figure"
        );
    }

    fn is_active_covers_every_flag() {
        for l in [
            Limits {
                files: Some(1),
                ..Default::default()
            },
            Limits {
                download_bytes: Some(1),
                ..Default::default()
            },
            Limits {
                write_bytes: Some(1),
                ..Default::default()
            },
            Limits {
                verified_download_bytes: Some(1),
                ..Default::default()
            },
            Limits {
                verified_write_bytes: Some(1),
                ..Default::default()
            },
            Limits {
                delete_bytes: Some(1),
                ..Default::default()
            },
            Limits {
                global_mem_budget_bytes: Some(1),
                ..Default::default()
            },
            Limits {
                job_mem_budget_bytes: Some(1),
                ..Default::default()
            },
        ] {
            assert!(l.is_active(), "{l:?}");
        }
    }

    /// R6: the effective per-job cap is the smaller of the two flags, and the
    /// pool alone still caps a job (so `--max-global-mem-budget-bytes N` keeps
    /// its old threshold). `G = 0` implies `J_eff = 0` (R7), and no flag is
    /// unlimited.
    fn effective_mem_budget_is_the_min_of_both_flags() {
        assert_eq!(Limits::default().effective_mem_budget_bytes(), None);

        let job_only = Limits {
            job_mem_budget_bytes: Some(64),
            ..Default::default()
        };
        assert_eq!(job_only.effective_mem_budget_bytes(), Some(64));

        let pool_only = Limits {
            global_mem_budget_bytes: Some(128),
            ..Default::default()
        };
        assert_eq!(pool_only.effective_mem_budget_bytes(), Some(128));

        let both = Limits {
            global_mem_budget_bytes: Some(128),
            job_mem_budget_bytes: Some(64),
            ..Default::default()
        };
        assert_eq!(both.effective_mem_budget_bytes(), Some(64));

        let clamped = Limits {
            global_mem_budget_bytes: Some(16),
            job_mem_budget_bytes: Some(64),
            ..Default::default()
        };
        assert_eq!(
            clamped.effective_mem_budget_bytes(),
            Some(16),
            "an explicit J above G is clamped to G"
        );

        let zero_pool = Limits {
            global_mem_budget_bytes: Some(0),
            job_mem_budget_bytes: Some(64),
            ..Default::default()
        };
        assert_eq!(
            zero_pool.effective_mem_budget_bytes(),
            Some(0),
            "G = 0 admits nothing, whatever J says"
        );
    }

    /// Every ceiling case is a pure assertion, so they share one process. Each
    /// case still runs under its own label: a failure names the premise that
    /// broke, and the original assertion message is unchanged.
    #[test]
    fn preflight_and_limit_cases() {
        check_case(
            "no_limits_means_nothing_is_active_and_nothing_trips",
            no_limits_means_nothing_is_active_and_nothing_trips,
        );
        check_case("the_boundary_does_not_trip", the_boundary_does_not_trip);
        check_case(
            "max_files_is_checked_against_the_plan_not_the_manifest",
            max_files_is_checked_against_the_plan_not_the_manifest,
        );
        check_case(
            "delete_bytes_is_zero_without_a_purge_plan",
            delete_bytes_is_zero_without_a_purge_plan,
        );
        check_case(
            "download_bytes_uses_the_estimate_it_was_given",
            download_bytes_uses_the_estimate_it_was_given,
        );
        check_case(
            "every_tripped_ceiling_is_reported_not_just_the_first",
            every_tripped_ceiling_is_reported_not_just_the_first,
        );
        check_case(
            "check_delete_is_the_same_predicate_the_preflight_uses",
            check_delete_is_the_same_predicate_the_preflight_uses,
        );
        check_case(
            "a_hit_describes_itself_in_the_words_a_user_acted_on",
            a_hit_describes_itself_in_the_words_a_user_acted_on,
        );
        check_case(
            "a_ceiling_refuses_an_incomplete_purge_plan_in_both_checks",
            a_ceiling_refuses_an_incomplete_purge_plan_in_both_checks,
        );
        check_case(
            "no_delete_ceiling_leaves_an_incomplete_purge_plan_alone",
            no_delete_ceiling_leaves_an_incomplete_purge_plan_alone,
        );
        check_case(
            "persistent_files_and_bytes_join_the_existing_ceilings",
            persistent_files_and_bytes_join_the_existing_ceilings,
        );
        check_case(
            "a_ceiling_refuses_when_base_and_persistent_totals_join_past_it",
            a_ceiling_refuses_when_base_and_persistent_totals_join_past_it,
        );
        check_case("is_active_covers_every_flag", is_active_covers_every_flag);
        check_case(
            "effective_mem_budget_is_the_min_of_both_flags",
            effective_mem_budget_is_the_min_of_both_flags,
        );
    }

    fn check_case(label: &str, case: fn()) {
        println!("case: {label}");
        case();
    }
}
