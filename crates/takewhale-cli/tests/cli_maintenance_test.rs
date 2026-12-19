// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Comprehensive CLI Maintenance Command Tests
//!
//! Tests for `gc`, `fsck`, `verify`, and `stats` commands.

use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::path::Path;
use std::time::Instant;
use tempfile::TempDir;

#[allow(deprecated)]
fn takewhale() -> Command {
    {
        // `commit` refuses an unconfigured identity (UX-6) instead of
        // authoring as `Unknown <unknown@localhost>`, so tests declare one
        // the way a real user would.
        let mut c = Command::cargo_bin("takewhale").unwrap();
        c.env("TAKEWHALE_AUTHOR_NAME", "Test User")
            .env("TAKEWHALE_AUTHOR_EMAIL", "test@example.com");
        c
    }
}

fn init_repo(dir: &Path) {
    takewhale()
        .arg("init")
        .arg("-q")
        .current_dir(dir)
        .assert()
        .success();
}

fn add_and_commit(dir: &Path, name: &str, content: &str, message: &str) {
    fs::write(dir.join(name), content).unwrap();
    takewhale()
        .arg("add")
        .arg(name)
        .current_dir(dir)
        .assert()
        .success();
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg(message)
        .current_dir(dir)
        .assert()
        .success();
}

// ============================================================================
// GC Command Tests
// ============================================================================

#[test]
fn test_gc_basic() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    // Create some commits to have objects to GC
    for i in 1..=5 {
        add_and_commit(
            temp_dir.path(),
            &format!("file{}.txt", i),
            &format!("Content {}", i),
            &format!("Commit {}", i),
        );
    }

    let start = Instant::now();
    takewhale()
        .arg("gc")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    println!("GC duration: {:?}", start.elapsed());
}

/// `gc --aggressive` was an accepted no-op and has been removed with the other
/// unbuilt stub flags (pull --abort/--no-commit, rebase --autosquash/
/// --rebase-merges, diff --word-diff, show --stat/--patch/--pretty/--unified).
/// clap now rejects them all the same way; one flag stands for the lot.
#[test]
fn removed_stub_flag_is_a_usage_error() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    takewhale()
        .arg("gc")
        .arg("--aggressive")
        .current_dir(temp_dir.path())
        .assert()
        .code(2)
        .stderr(predicates::str::contains("unexpected argument"));
}

#[test]
fn test_gc_dry_run() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("gc")
        .arg("--dry-run")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_gc_auto() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("gc")
        .arg("--auto")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_gc_no_prune() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    // Test with --no-prune flag (gc prunes by default)
    takewhale()
        .arg("gc")
        .arg("--no-prune")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_gc_quiet() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("gc")
        .arg("-q")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_gc_verbose() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("gc")
        .arg("-v")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

// ============================================================================
// Bitmap Maintenance Tests (M3, #2b)
// ============================================================================

/// `gc` must regenerate a reachability bitmap for every current branch tip,
/// and must never treat the `bitmaps/` namespace as orphan data in the
/// unreachable-object sweep (derived data — see `takewhale_versioning::bitmap`).
#[test]
fn test_gc_regenerates_bitmaps_for_branch_tips() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "a.txt", "content a", "commit A");

    takewhale()
        .arg("branch")
        .arg("create")
        .arg("feature")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("branch")
        .arg("switch")
        .arg("feature")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    add_and_commit(temp_dir.path(), "b.txt", "content b", "commit B");

    // Two branch tips (main, feature) -> two bitmaps regenerated, none
    // pruned (nothing unreachable yet).
    takewhale()
        .arg("gc")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Regenerated 2 bitmap(s), pruned 0 orphaned bitmap(s)",
        ));
}

/// Deleting a branch makes its tip commit (and the bitmap seeded for it by
/// the prior `gc`) unreachable. The next `gc` must prune that bitmap and
/// must not flag it as corruption — `fsck` stays clean throughout.
#[test]
fn test_gc_prunes_bitmap_for_deleted_branch() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "a.txt", "content a", "commit A");
    takewhale()
        .arg("branch")
        .arg("create")
        .arg("feature")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("branch")
        .arg("switch")
        .arg("feature")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    add_and_commit(temp_dir.path(), "b.txt", "content b", "commit B");

    // First gc: seeds bitmaps for both main (A) and feature (B).
    takewhale()
        .arg("gc")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Switch off feature so it can be deleted, then delete it — B is now
    // unreachable, but its bitmap file is still sitting on disk.
    takewhale()
        .arg("branch")
        .arg("switch")
        .arg("main")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("branch")
        .arg("delete")
        .arg("feature")
        .arg("-D")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Second gc: must prune exactly the orphaned (feature/B) bitmap and
    // regenerate exactly the surviving (main/A) one. Reflog protection is
    // disabled so B is truly unreachable (like git's gc.reflogExpire=now).
    takewhale()
        .arg("gc")
        .env("TAKEWHALE_GC_REFLOG_HORIZON_DAYS", "0")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Regenerated 1 bitmap(s), pruned 1 orphaned bitmap(s)",
        ));

    // The prune must never register as a corruption finding.
    takewhale()
        .arg("fsck")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("PERFECT"));
}

/// `TAKEWHALE_BITMAP=0` disables bitmap generation entirely — gc must not
/// print the bitmap-maintenance step at all, and must still succeed.
#[test]
fn test_gc_skips_bitmap_maintenance_when_disabled() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());
    add_and_commit(temp_dir.path(), "a.txt", "content a", "commit A");

    takewhale()
        .arg("gc")
        .env("TAKEWHALE_BITMAP", "0")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("bitmap").not());
}

/// M5a regression: a commit reachable ONLY through an annotated tag (no
/// branch points at it) must survive `gc` — this is the exact reachability
/// gap the M3 review flagged for M5 to close (`walk_reachable`/gc's
/// `build_reachability_set` must walk THROUGH a Tag object to its target).
#[test]
fn test_gc_preserves_commit_reachable_only_via_annotated_tag() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "a.txt", "content a", "commit A");
    add_and_commit(temp_dir.path(), "b.txt", "content b", "commit B");

    // Tag commit B (currently HEAD) with an annotated tag before it gets
    // orphaned from the branch.
    takewhale()
        .arg("tag")
        .arg("create")
        .arg("relB")
        .arg("-a")
        .arg("-m")
        .arg("release B")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Read commit B's OID back out via `tag show` (parses the "Commit:"
    // line) rather than the ref file directly — refs are postcard-binary,
    // not plain hex text.
    let show_output = takewhale()
        .arg("tag")
        .arg("show")
        .arg("relB")
        .current_dir(temp_dir.path())
        .output()
        .unwrap();
    let show_stdout = String::from_utf8_lossy(&show_output.stdout);
    let commit_b_oid = show_stdout
        .lines()
        .find_map(|l| l.strip_prefix("Commit:  "))
        .expect("tag show must print a Commit: line")
        .trim()
        .to_string();

    // main moves back to A; B is now reachable ONLY through the tag.
    takewhale()
        .arg("reset")
        .arg("--hard")
        .arg("HEAD~1")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("gc")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Commit B's object must still be readable after gc.
    takewhale()
        .arg("show")
        .arg(&commit_b_oid)
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("commit B"));

    takewhale()
        .arg("fsck")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("PERFECT"));
}

// ============================================================================
// Auto-GC Trigger Tests (post-commit/pull/clone)
// ============================================================================

/// Commit succeeds with auto-gc enabled (default). The threshold-gated
/// auto-gc is silent when there's nothing significant to reclaim, so this
/// is primarily a smoke test that the trigger doesn't break commit.
#[test]
fn test_commit_runs_with_auto_gc_enabled() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());
    add_and_commit(temp_dir.path(), "file.txt", "v1", "first");
    // Re-stage and commit to exercise the orphan-creating path.
    fs::write(temp_dir.path().join("file.txt"), "v2").unwrap();
    takewhale()
        .arg("add")
        .arg("file.txt")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("v2")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

/// Env var opt-out: setting TAKEWHALE_NO_AUTO_GC=1 must not break commit.
#[test]
fn test_commit_with_auto_gc_disabled_via_env() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());
    add_and_commit(temp_dir.path(), "file.txt", "v1", "first");
    fs::write(temp_dir.path().join("file.txt"), "v2").unwrap();
    takewhale()
        .arg("add")
        .arg("file.txt")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .env("TAKEWHALE_NO_AUTO_GC", "1")
        .arg("commit")
        .arg("-m")
        .arg("v2")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

/// Per-repo opt-out via marker file `.takewhale/no-autogc`.
#[test]
fn test_commit_with_auto_gc_disabled_via_marker() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());
    fs::write(temp_dir.path().join(".takewhale").join("no-autogc"), b"").unwrap();
    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");
}

// ============================================================================
// FSCK Command Tests
// ============================================================================

#[test]
fn test_fsck_basic() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    let start = Instant::now();
    takewhale()
        .arg("fsck")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    println!("FSCK duration: {:?}", start.elapsed());
}

#[test]
fn test_fsck_full() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    for i in 1..=3 {
        add_and_commit(
            temp_dir.path(),
            &format!("file{}.txt", i),
            &format!("Content {}", i),
            &format!("Commit {}", i),
        );
    }

    takewhale()
        .arg("fsck")
        .arg("--full")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_fsck_quick() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("fsck")
        .arg("--quick")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_fsck_repair_dry_run() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("fsck")
        .arg("--repair")
        .arg("--dry-run")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_fsck_verbose() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("fsck")
        .arg("-v")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

// ============================================================================
// Verify Command Tests
// ============================================================================

#[test]
fn test_verify_basic() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("verify")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_verify_checksums() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("verify")
        .arg("--checksums")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_verify_quick() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("verify")
        .arg("--quick")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_verify_detailed() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("verify")
        .arg("--detailed")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

// ============================================================================
// Stats Command Tests
// ============================================================================

#[test]
fn test_stats_basic() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("stats")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Repository Statistics").or(predicate::str::contains("Stats")),
        );
}

#[test]
fn test_stats_all() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    for i in 1..=5 {
        add_and_commit(
            temp_dir.path(),
            &format!("file{}.txt", i),
            &format!("Content with longer text for commit {}", i),
            &format!("Commit {}", i),
        );
    }

    takewhale()
        .arg("stats")
        .arg("--all")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_stats_storage() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("stats")
        .arg("--storage")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_stats_compression() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    // Add some content that can be compressed
    add_and_commit(
        temp_dir.path(),
        "text.txt",
        "This is some text that should compress well. "
            .repeat(100)
            .as_str(),
        "Add text",
    );

    takewhale()
        .arg("stats")
        .arg("--compression")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_stats_branches() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    // Create some branches
    takewhale()
        .arg("branch")
        .arg("create")
        .arg("feature-1")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("branch")
        .arg("create")
        .arg("feature-2")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("stats")
        .arg("--branches")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_stats_json() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("stats")
        .arg("--json")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("{"));
}

#[test]
fn test_stats_files() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file1.txt", "Content 1", "First");
    add_and_commit(temp_dir.path(), "file2.txt", "Content 2", "Second");
    add_and_commit(temp_dir.path(), "file3.txt", "Content 3", "Third");

    takewhale()
        .arg("stats")
        .arg("--files")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

// ============================================================================
// Help Tests
// ============================================================================

#[test]
fn test_gc_help() {
    takewhale()
        .arg("gc")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("garbage").or(predicate::str::contains("gc")));
}

#[test]
fn test_fsck_help() {
    takewhale()
        .arg("fsck")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("fsck").or(predicate::str::contains("check")));
}

#[test]
fn test_verify_help() {
    takewhale()
        .arg("verify")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("verify"));
}

#[test]
fn test_stats_help() {
    takewhale()
        .arg("stats")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("stats").or(predicate::str::contains("statistics")));
}

// ============================================================================
// Performance Benchmarks
// ============================================================================

#[test]
fn test_maintenance_benchmark() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    // Create a repo with some commits
    for i in 1..=10 {
        add_and_commit(
            temp_dir.path(),
            &format!("file{}.txt", i),
            &format!("Content for file {} with some text to make it larger.", i),
            &format!("Commit {}", i),
        );
    }

    // Benchmark fsck
    let start = Instant::now();
    takewhale()
        .arg("fsck")
        .arg("-q")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    println!("FSCK (10 commits): {:?}", start.elapsed());

    // Benchmark verify
    let start = Instant::now();
    takewhale()
        .arg("verify")
        .arg("-q")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    println!("Verify (10 commits): {:?}", start.elapsed());

    // Benchmark gc
    let start = Instant::now();
    takewhale()
        .arg("gc")
        .arg("-q")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    println!("GC (10 commits): {:?}", start.elapsed());

    // Benchmark stats
    let start = Instant::now();
    takewhale()
        .arg("stats")
        .arg("-q")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    println!("Stats (10 commits): {:?}", start.elapsed());
}
