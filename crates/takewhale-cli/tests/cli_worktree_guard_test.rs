// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Phase 1 working-tree data-loss guard (WT-1/2/3/8, UX-1).
//!
//! Every command that rewrites the working tree must refuse rather than
//! destroy uncommitted or untracked work. These tests are the safety axis:
//! they assert on the *bytes still on disk* after the command, not just on
//! the exit status.

use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::path::Path;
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

fn commit_file(dir: &Path, rel_path: &str, content: &str, message: &str) {
    let full = dir.join(rel_path);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&full, content).unwrap();
    takewhale()
        .arg("add")
        .arg(rel_path)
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

fn branch_create(dir: &Path, name: &str) {
    takewhale()
        .args(["branch", "create", name])
        .current_dir(dir)
        .assert()
        .success();
}

/// Short OID of the commit `n` steps back from HEAD (0 = HEAD).
/// `bisect` cannot resolve `HEAD~N` even though `log` can (see FOUND-1), so
/// tests must pass a literal OID.
fn commit_oid_back(dir: &Path, n: usize) -> String {
    let out = takewhale()
        .args(["log", "--oneline"])
        .current_dir(dir)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).unwrap();
    text.lines()
        .nth(n)
        .unwrap_or_else(|| panic!("no commit {n} back"))
        .split_whitespace()
        .next()
        .unwrap()
        .to_string()
}

fn branch_switch(dir: &Path, name: &str) {
    takewhale()
        .args(["branch", "switch", name])
        .current_dir(dir)
        .assert()
        .success();
}

// ============================================================================
// WT-1 — untracked files must survive a working-tree rewrite
// ============================================================================

/// `reset --hard` discards *tracked* modifications by design, but it must
/// never delete an untracked file. `clean_working_directory` removes every
/// working-tree file absent from the target tree, with no tracked/untracked
/// distinction.
#[test]
fn wt1_reset_hard_preserves_untracked_file() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "tracked.txt", "v1", "initial");

    fs::write(temp.path().join("scratch.txt"), "unsaved work").unwrap();

    takewhale()
        .args(["reset", "--hard", "HEAD"])
        .current_dir(temp.path())
        .assert()
        .success();

    assert!(
        temp.path().join("scratch.txt").exists(),
        "reset --hard deleted an untracked file"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("scratch.txt")).unwrap(),
        "unsaved work"
    );
}

/// Same hazard on the merge path: a merge that does not touch the untracked
/// path must leave it alone (and must still succeed — the guard refuses only
/// on real collisions).
#[test]
fn wt1_merge_preserves_untracked_file() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "base.txt", "base", "initial");

    branch_create(temp.path(), "feature");
    branch_switch(temp.path(), "feature");
    commit_file(temp.path(), "feature.txt", "feat", "feature work");
    branch_switch(temp.path(), "main");

    fs::write(temp.path().join("scratch.txt"), "unsaved work").unwrap();

    takewhale()
        .args(["merge", "feature"])
        .current_dir(temp.path())
        .assert()
        .success();

    assert!(
        temp.path().join("scratch.txt").exists(),
        "merge deleted an untracked file"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("scratch.txt")).unwrap(),
        "unsaved work"
    );
}

/// An untracked file that *collides* with a path the target tree will
/// materialize must block the operation — overwriting it is silent data loss.
#[test]
fn wt1_merge_refuses_untracked_collision() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "base.txt", "base", "initial");

    branch_create(temp.path(), "feature");
    branch_switch(temp.path(), "feature");
    commit_file(temp.path(), "shared.txt", "from feature", "feature work");
    branch_switch(temp.path(), "main");

    fs::write(temp.path().join("shared.txt"), "my untracked version").unwrap();

    takewhale()
        .args(["merge", "feature"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("shared.txt"));

    assert_eq!(
        fs::read_to_string(temp.path().join("shared.txt")).unwrap(),
        "my untracked version",
        "merge overwrote an untracked file"
    );
}

// ============================================================================
// WT-2 — the dirty-check must recurse into subdirectories
// ============================================================================

/// The single dirty-check in the codebase iterated only the top level of the
/// HEAD tree, so a modified tracked file in *any* subdirectory was invisible
/// and `branch switch` overwrote it. A top-level fixture passes today and
/// proves nothing — this one is nested.
#[test]
fn wt2_switch_refuses_dirty_nested_file() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "src/deep/file.txt", "v1", "initial");

    branch_create(temp.path(), "feature");
    branch_switch(temp.path(), "feature");
    commit_file(temp.path(), "src/deep/file.txt", "v2", "feature edit");
    branch_switch(temp.path(), "main");

    let nested = temp.path().join("src/deep/file.txt");
    fs::write(&nested, "LOCAL WORK").unwrap();

    takewhale()
        .args(["branch", "switch", "feature"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("file.txt"));

    assert_eq!(
        fs::read_to_string(&nested).unwrap(),
        "LOCAL WORK",
        "branch switch overwrote a modified file in a subdirectory"
    );
}

/// A refused `switch -c --track` must not leave the new local branch behind
/// (a retry would say "already exists").
#[test]
fn switch_create_track_refused_leaves_no_branch() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "file.txt", "v1", "initial");

    branch_create(temp.path(), "feature");
    branch_switch(temp.path(), "feature");
    commit_file(temp.path(), "file.txt", "v2", "feature edit");
    branch_switch(temp.path(), "main");

    // A tracking ref whose commit is already here: no download involved.
    let refs = temp.path().join(".takewhale/refs");
    fs::create_dir_all(refs.join("remotes/origin")).unwrap();
    fs::copy(
        refs.join("heads/feature"),
        refs.join("remotes/origin/feat2"),
    )
    .unwrap();

    fs::write(temp.path().join("file.txt"), "LOCAL WORK").unwrap();
    takewhale()
        .args(["branch", "switch", "--create", "--track", "origin/feat2"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("file.txt"));

    assert!(
        !refs.join("heads/feat2").exists(),
        "a refused switch left the new branch behind"
    );
}

/// `-f/--force` must still bypass the guard.
#[test]
fn wt2_switch_force_still_overwrites() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "src/deep/file.txt", "v1", "initial");

    branch_create(temp.path(), "feature");
    branch_switch(temp.path(), "feature");
    commit_file(temp.path(), "src/deep/file.txt", "v2", "feature edit");
    branch_switch(temp.path(), "main");

    let nested = temp.path().join("src/deep/file.txt");
    fs::write(&nested, "LOCAL WORK").unwrap();

    takewhale()
        .args(["branch", "switch", "-f", "feature"])
        .current_dir(temp.path())
        .assert()
        .success();

    assert_eq!(fs::read_to_string(&nested).unwrap(), "v2");
}

// ============================================================================
// WT-3 — merge / rebase / cherry-pick / revert had no dirty check at all
// ============================================================================

#[test]
fn wt3_merge_refuses_dirty_tracked_file() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "shared.txt", "v1", "initial");

    branch_create(temp.path(), "feature");
    branch_switch(temp.path(), "feature");
    commit_file(temp.path(), "shared.txt", "v2", "feature edit");
    branch_switch(temp.path(), "main");

    let shared = temp.path().join("shared.txt");
    fs::write(&shared, "LOCAL WORK").unwrap();

    takewhale()
        .args(["merge", "feature"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("shared.txt"));

    assert_eq!(
        fs::read_to_string(&shared).unwrap(),
        "LOCAL WORK",
        "merge overwrote an uncommitted change"
    );
}

#[test]
fn wt3_rebase_refuses_dirty_tracked_file() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "shared.txt", "v1", "initial");

    branch_create(temp.path(), "feature");
    branch_switch(temp.path(), "feature");
    commit_file(temp.path(), "other.txt", "feat", "feature work");
    branch_switch(temp.path(), "main");
    commit_file(temp.path(), "shared.txt", "v2", "main edit");
    branch_switch(temp.path(), "feature");

    let other = temp.path().join("other.txt");
    fs::write(&other, "LOCAL WORK").unwrap();

    takewhale()
        .args(["rebase", "main"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("other.txt"));

    assert_eq!(
        fs::read_to_string(&other).unwrap(),
        "LOCAL WORK",
        "rebase overwrote an uncommitted change"
    );
}

#[test]
fn wt3_cherry_pick_refuses_dirty_tracked_file() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "shared.txt", "v1", "initial");

    branch_create(temp.path(), "feature");
    branch_switch(temp.path(), "feature");
    commit_file(temp.path(), "picked.txt", "picked", "feature work");
    branch_switch(temp.path(), "main");

    let shared = temp.path().join("shared.txt");
    fs::write(&shared, "LOCAL WORK").unwrap();

    takewhale()
        .args(["cherry-pick", "feature"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("shared.txt"));

    assert_eq!(
        fs::read_to_string(&shared).unwrap(),
        "LOCAL WORK",
        "cherry-pick overwrote an uncommitted change"
    );
}

#[test]
fn wt3_revert_refuses_dirty_tracked_file() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "base.txt", "base", "initial");
    commit_file(temp.path(), "target.txt", "to revert", "second");

    let base = temp.path().join("base.txt");
    fs::write(&base, "LOCAL WORK").unwrap();

    takewhale()
        .args(["revert", "HEAD"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("base.txt"));

    assert_eq!(
        fs::read_to_string(&base).unwrap(),
        "LOCAL WORK",
        "revert overwrote an uncommitted change"
    );
}

// ============================================================================
// WT-8 — sparse-checkout set deleted newly-excluded files unconditionally
// ============================================================================

#[test]
fn wt8_sparse_set_refuses_to_delete_modified_file() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "included/keep.txt", "keep", "add keep");
    commit_file(temp.path(), "excluded/drop.txt", "drop", "add drop");

    let drop = temp.path().join("excluded/drop.txt");
    fs::write(&drop, "LOCAL WORK").unwrap();

    takewhale()
        .args(["sparse-checkout", "set", "included"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("drop.txt"));

    assert_eq!(
        fs::read_to_string(&drop).unwrap(),
        "LOCAL WORK",
        "sparse-checkout deleted a file with uncommitted changes"
    );
}

/// A clean exclusion is still allowed — the guard must not break the feature.
#[test]
fn wt8_sparse_set_still_excludes_clean_files() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "included/keep.txt", "keep", "add keep");
    commit_file(temp.path(), "excluded/drop.txt", "drop", "add drop");

    takewhale()
        .args(["sparse-checkout", "set", "included"])
        .current_dir(temp.path())
        .assert()
        .success();

    assert!(!temp.path().join("excluded/drop.txt").exists());
    assert!(temp.path().join("included/keep.txt").exists());
}

// ============================================================================
// UX-1 — `branch delete -d` must actually check merged-ness
// ============================================================================

#[test]
fn ux1_delete_merged_refuses_unmerged_branch() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "base.txt", "base", "initial");

    branch_create(temp.path(), "feature");
    branch_switch(temp.path(), "feature");
    commit_file(temp.path(), "feature.txt", "feat", "unmerged work");
    branch_switch(temp.path(), "main");

    takewhale()
        .args(["branch", "delete", "-d", "feature"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("not fully merged"));

    takewhale()
        .args(["branch", "list"])
        .current_dir(temp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("feature"));
}

#[test]
fn ux1_delete_merged_allows_merged_branch() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "base.txt", "base", "initial");

    branch_create(temp.path(), "feature");

    // `feature` points at HEAD — trivially merged.
    takewhale()
        .args(["branch", "delete", "-d", "feature"])
        .current_dir(temp.path())
        .assert()
        .success();

    takewhale()
        .args(["branch", "list"])
        .current_dir(temp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("feature").not());
}

#[test]
fn ux1_force_delete_still_deletes_unmerged_branch() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "base.txt", "base", "initial");

    branch_create(temp.path(), "feature");
    branch_switch(temp.path(), "feature");
    commit_file(temp.path(), "feature.txt", "feat", "unmerged work");
    branch_switch(temp.path(), "main");

    takewhale()
        .args(["branch", "delete", "-D", "feature"])
        .current_dir(temp.path())
        .assert()
        .success();

    takewhale()
        .args(["branch", "list"])
        .current_dir(temp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("feature").not());
}

// ============================================================================
// WT-1 (completion) — the invariant must hold for EVERY working-tree rewrite,
// not just the commands enumerated in the first pass. `bisect` re-checks-out
// on every step, so an unbounded checkout deleted untracked work repeatedly.
// ============================================================================

/// Bisect bounds deletions but deliberately does NOT refuse on a dirty tree:
/// it re-checks-out on each step, so refusing would make the feature unusable.
/// Untracked work must survive every hop regardless.
#[test]
fn wt1_bisect_preserves_untracked_file_across_steps() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "src/app.txt", "v1", "good commit");
    commit_file(temp.path(), "src/app.txt", "v2", "second");
    commit_file(temp.path(), "src/app.txt", "v3", "bad commit");

    // Untracked WIP that exists nowhere else.
    let wip = temp.path().join("notes.md");
    fs::write(&wip, "UNTRACKED WIP").unwrap();

    takewhale()
        .args(["bisect", "start"])
        .current_dir(temp.path())
        .assert()
        .success();
    takewhale()
        .args(["bisect", "bad"])
        .current_dir(temp.path())
        .assert()
        .success();

    let oldest = commit_oid_back(temp.path(), 2);

    // Marking good moves HEAD to a midpoint — a working-tree rewrite.
    takewhale()
        .args(["bisect", "good", &oldest])
        .current_dir(temp.path())
        .assert()
        .success();

    assert!(
        wip.exists(),
        "bisect deleted an untracked file while stepping"
    );
    assert_eq!(fs::read_to_string(&wip).unwrap(), "UNTRACKED WIP");

    // And reset must not eat it either.
    takewhale()
        .args(["bisect", "reset"])
        .current_dir(temp.path())
        .assert()
        .success();
    assert!(wip.exists(), "bisect reset deleted an untracked file");
}

/// Negative control: bisect must still actually move HEAD. A guard that
/// silently refused to check out would pass the test above for the wrong
/// reason.
#[test]
fn wt1_bisect_still_steps_through_history() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "f.txt", "v1", "good");
    commit_file(temp.path(), "f.txt", "v2", "mid");
    commit_file(temp.path(), "f.txt", "v3", "bad");

    takewhale()
        .args(["bisect", "start"])
        .current_dir(temp.path())
        .assert()
        .success();
    takewhale()
        .args(["bisect", "bad"])
        .current_dir(temp.path())
        .assert()
        .success();

    let oldest = commit_oid_back(temp.path(), 2);
    takewhale()
        .args(["bisect", "good", &oldest])
        .current_dir(temp.path())
        .assert()
        .success();

    // HEAD moved off the bad commit: the working tree reflects an earlier rev.
    let content = fs::read_to_string(temp.path().join("f.txt")).unwrap();
    assert_ne!(content, "v3", "bisect never moved the working tree");
}

// ============================================================================
// Inverse regression — bounding deletions must NOT strand tracked files.
// `with_tracked_paths` limits what checkout may delete. If that bound is too
// aggressive, a file tracked at HEAD but absent from the target tree would be
// left on disk after a switch — a silent correctness bug in the opposite
// direction, introduced by the very fix meant to prevent data loss. Nothing
// else in this suite would catch it.
// ============================================================================

#[test]
fn bound_still_deletes_tracked_file_absent_from_target() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "keep.txt", "keep", "base");
    commit_file(
        temp.path(),
        "src/gone.txt",
        "doomed",
        "add file to be removed",
    );

    // Branch that still has gone.txt.
    branch_create(temp.path(), "has-file");

    // On main, delete and commit it.
    fs::remove_file(temp.path().join("src/gone.txt")).unwrap();
    takewhale()
        .args(["add", "-A"])
        .current_dir(temp.path())
        .assert()
        .success();
    takewhale()
        .args(["commit", "-m", "remove gone.txt"])
        .current_dir(temp.path())
        .assert()
        .success();

    // Switch onto the branch that has it — it must reappear.
    branch_switch(temp.path(), "has-file");
    assert!(
        temp.path().join("src/gone.txt").exists(),
        "tracked file missing after switching to a branch that contains it"
    );

    // Switch back — it is tracked at the old HEAD and absent from the target,
    // so the checkout is still entitled to delete it. The bound must not
    // preserve it.
    branch_switch(temp.path(), "main");
    assert!(
        !temp.path().join("src/gone.txt").exists(),
        "with_tracked_paths stranded a tracked file that the target tree omits"
    );
    assert!(temp.path().join("keep.txt").exists(), "keep.txt lost");
}

/// The test above exercises `checkout_diff`. `reset --hard` is the path that
/// actually runs `clean_working_directory` under the new bound, so it needs
/// its own check: a tracked file absent from the reset target must still go.
#[test]
fn bound_still_deletes_tracked_file_on_reset_hard() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "base.txt", "base", "base");
    let base = commit_oid_back(temp.path(), 0);
    commit_file(temp.path(), "src/added.txt", "added later", "add file");

    assert!(temp.path().join("src/added.txt").exists());

    // Untracked WIP must survive; the tracked file must not.
    let wip = temp.path().join("wip.tmp");
    fs::write(&wip, "WIP").unwrap();

    takewhale()
        .args(["reset", "--hard", &base])
        .current_dir(temp.path())
        .assert()
        .success();

    assert!(
        !temp.path().join("src/added.txt").exists(),
        "reset --hard left behind a tracked file absent from the target commit"
    );
    assert!(wip.exists(), "reset --hard deleted untracked work");
    assert!(temp.path().join("base.txt").exists(), "base.txt lost");
}

// ============================================================================
// C1 — a staged, uncommitted new file must survive every checkout
// ============================================================================

/// `feat` commits `new.psd` (v1). On `main` the user stages a different
/// `new.psd` (v2). Returns the temp dir; the working file holds v2.
fn staged_new_file_setup() -> TempDir {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "a.txt", "base", "initial");
    branch_create(temp.path(), "feat");
    branch_switch(temp.path(), "feat");
    commit_file(temp.path(), "new.psd", "v1", "feat adds new.psd");
    branch_switch(temp.path(), "main");
    fs::write(temp.path().join("new.psd"), "v2").unwrap();
    takewhale()
        .args(["add", "new.psd"])
        .current_dir(temp.path())
        .assert()
        .success();
    temp
}

fn assert_staged_survives(temp: &TempDir, args: &[&str]) {
    takewhale()
        .args(args)
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("new.psd"));
    assert_eq!(
        fs::read_to_string(temp.path().join("new.psd")).unwrap(),
        "v2",
        "{args:?} overwrote a staged new file"
    );
    takewhale()
        .args(["status", "--porcelain"])
        .current_dir(temp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("new.psd"));
}

#[test]
fn c1_switch_refuses_staged_new_file_and_keeps_head() {
    let temp = staged_new_file_setup();
    assert_staged_survives(&temp, &["branch", "switch", "feat"]);
    assert_eq!(
        fs::read_to_string(temp.path().join(".takewhale/HEAD"))
            .unwrap()
            .trim(),
        "ref: refs/heads/main"
    );
}

#[test]
fn c1_merge_refuses_staged_new_file() {
    let temp = staged_new_file_setup();
    assert_staged_survives(&temp, &["merge", "feat"]);
}

#[test]
fn c1_cherry_pick_refuses_staged_new_file() {
    let temp = staged_new_file_setup();
    assert_staged_survives(&temp, &["cherry-pick", "feat"]);
}

#[test]
fn c1_rebase_refuses_staged_new_file() {
    let temp = staged_new_file_setup();
    assert_staged_survives(&temp, &["rebase", "feat"]);
}

#[test]
fn c1_revert_refuses_staged_new_file() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "new.psd", "v1", "adds new.psd");
    fs::remove_file(temp.path().join("new.psd")).unwrap();
    takewhale()
        .args(["add", "-A"])
        .current_dir(temp.path())
        .assert()
        .success();
    takewhale()
        .args(["commit", "-m", "removes new.psd"])
        .current_dir(temp.path())
        .assert()
        .success();
    fs::write(temp.path().join("new.psd"), "v2").unwrap();
    takewhale()
        .args(["add", "new.psd"])
        .current_dir(temp.path())
        .assert()
        .success();
    // Reverting the deletion would bring v1 back over the staged v2.
    assert_staged_survives(&temp, &["revert", "HEAD"]);
}

/// I6: the refusal carries a stable code in the machine envelope.
#[test]
fn i6_refusal_has_would_overwrite_code() {
    let temp = staged_new_file_setup();
    takewhale()
        .args(["--machine", "branch", "switch", "feat"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stdout(predicate::str::contains("\"code\":\"would_overwrite\""))
        .stdout(predicate::str::contains("new.psd"));
}

// ============================================================================
// C2 / I2 — bisect must not overwrite edits, and reset must restore the tree
// ============================================================================

/// Five commits; `added.txt` exists only in the middle one (c3). Returns the
/// oldest OID. Starting from HEAD the first midpoint is c3.
fn bisect_history(dir: &Path) -> String {
    init_repo(dir);
    commit_file(dir, "f.txt", "v1", "c1");
    commit_file(dir, "f.txt", "v2", "c2");
    commit_file(dir, "added.txt", "mid only", "c3");
    fs::remove_file(dir.join("added.txt")).unwrap();
    takewhale()
        .args(["add", "-A"])
        .current_dir(dir)
        .assert()
        .success();
    takewhale()
        .args(["commit", "-m", "c4"])
        .current_dir(dir)
        .assert()
        .success();
    commit_file(dir, "f.txt", "v5", "c5");
    commit_oid_back(dir, 4)
}

fn bisect(dir: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
    takewhale()
        .arg("bisect")
        .args(args)
        .current_dir(dir)
        .assert()
}

fn refused_keeps_edit(dir: &Path, args: &[&str]) {
    let state_before = fs::read(dir.join(".takewhale/BISECT_STATE")).ok();
    bisect(dir, args)
        .failure()
        .stderr(predicate::str::contains("would be overwritten"));
    assert_eq!(fs::read_to_string(dir.join("f.txt")).unwrap(), "MY EDIT");
    assert_eq!(
        fs::read(dir.join(".takewhale/BISECT_STATE")).ok(),
        state_before,
        "refused step changed the session"
    );
}

#[test]
fn c2_bisect_start_refuses_edited_file() {
    let temp = TempDir::new().unwrap();
    let oldest = bisect_history(temp.path());
    fs::write(temp.path().join("f.txt"), "MY EDIT").unwrap();
    refused_keeps_edit(temp.path(), &["start", "HEAD", &oldest]);
    assert!(!temp.path().join(".takewhale/BISECT_STATE").exists());
}

#[test]
fn c2_bisect_good_bad_skip_refuse_edited_file() {
    let temp = TempDir::new().unwrap();
    let oldest = bisect_history(temp.path());
    bisect(temp.path(), &["start", "HEAD", &oldest]).success();
    fs::write(temp.path().join("f.txt"), "MY EDIT").unwrap();
    refused_keeps_edit(temp.path(), &["good"]);
    refused_keeps_edit(temp.path(), &["bad"]);
    refused_keeps_edit(temp.path(), &["skip"]);
}

#[test]
fn c2_bisect_reset_refuses_edited_file() {
    let temp = TempDir::new().unwrap();
    let oldest = bisect_history(temp.path());
    bisect(temp.path(), &["start", "HEAD", &oldest]).success();
    fs::write(temp.path().join("f.txt"), "MY EDIT").unwrap();
    refused_keeps_edit(temp.path(), &["reset"]);
}

#[test]
fn i2_bisect_reset_removes_midpoint_only_files_keeps_untracked() {
    let temp = TempDir::new().unwrap();
    let oldest = bisect_history(temp.path());
    let notes = temp.path().join("notes.md");
    fs::write(&notes, "UNTRACKED").unwrap();
    bisect(temp.path(), &["start", "HEAD", &oldest]).success();
    assert!(
        temp.path().join("added.txt").exists(),
        "midpoint should hold added.txt"
    );
    bisect(temp.path(), &["reset"]).success();
    assert!(
        !temp.path().join("added.txt").exists(),
        "midpoint-only file left behind after reset"
    );
    assert_eq!(fs::read_to_string(temp.path().join("f.txt")).unwrap(), "v5");
    assert_eq!(fs::read_to_string(&notes).unwrap(), "UNTRACKED");
}

// ============================================================================
// F3 item 5 — a staged new file the target lacks is refused, not deleted.
// The index counts as tracked, so a full checkout used to delete it.
// ============================================================================

fn stage_new(dir: &Path, name: &str, body: &str) {
    fs::write(dir.join(name), body).unwrap();
    takewhale()
        .args(["add", name])
        .current_dir(dir)
        .assert()
        .success();
}

// ============================================================================
// F4 — a staged new file the target lacks is CARRIED by every checkout (git
// behaviour): bytes stay on disk and the index entry stays. The index used to
// count as tracked, so merge/cherry-pick/revert deleted the file.
// ============================================================================

/// main: a.txt. feat: adds b.txt. main then commits c.txt and stages wip.psd.
fn carry_setup() -> TempDir {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "a.txt", "base", "initial");
    branch_create(temp.path(), "feat");
    branch_switch(temp.path(), "feat");
    commit_file(temp.path(), "b.txt", "feat", "feat adds b.txt");
    branch_switch(temp.path(), "main");
    commit_file(temp.path(), "c.txt", "main", "main adds c.txt");
    stage_new(temp.path(), "wip.psd", "staged");
    temp
}

fn assert_carried(temp: &TempDir) {
    assert_eq!(
        fs::read_to_string(temp.path().join("wip.psd")).unwrap(),
        "staged",
        "staged new file was deleted or changed"
    );
    takewhale()
        .args(["status", "--porcelain"])
        .current_dir(temp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("A  wip.psd"));
}

fn run_ok(temp: &TempDir, args: &[&str]) {
    takewhale()
        .args(args)
        .current_dir(temp.path())
        .assert()
        .success();
}

#[test]
fn f4_switch_carries_staged_new_file_the_target_lacks() {
    let temp = carry_setup();
    run_ok(&temp, &["branch", "switch", "feat"]);
    assert_carried(&temp);
}

#[test]
fn f4_merge_fast_forward_carries_staged_new_file() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "a.txt", "base", "initial");
    branch_create(temp.path(), "feat");
    branch_switch(temp.path(), "feat");
    commit_file(temp.path(), "b.txt", "feat", "feat adds b.txt");
    branch_switch(temp.path(), "main");
    stage_new(temp.path(), "wip.psd", "staged");
    run_ok(&temp, &["merge", "feat"]);
    assert!(temp.path().join("b.txt").exists());
    assert_carried(&temp);
}

/// `reset --hard` stays destructive, like git: it clears the index, so the
/// staged new file goes. It must not refuse.
#[test]
fn f4_reset_hard_still_discards_staged_new_file() {
    let temp = carry_setup();
    run_ok(&temp, &["reset", "--hard", "HEAD"]);
    assert!(!temp.path().join("wip.psd").exists());
}

#[test]
fn f4_bisect_step_carries_staged_new_file() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "src/app.txt", "v1", "good commit");
    commit_file(temp.path(), "src/app.txt", "v2", "second");
    commit_file(temp.path(), "src/app.txt", "v3", "bad commit");
    stage_new(temp.path(), "wip.psd", "staged");
    run_ok(&temp, &["bisect", "start"]);
    run_ok(&temp, &["bisect", "bad"]);
    let oldest = commit_oid_back(temp.path(), 2);
    run_ok(&temp, &["bisect", "good", &oldest]);
    assert_eq!(
        fs::read_to_string(temp.path().join("wip.psd")).unwrap(),
        "staged"
    );
}

// ============================================================================
// F4 / RI3 — bisect: commit refuses, a refused session has an exit, a
// half-written step can be retried.
// ============================================================================

fn linear_history(dir: &Path) -> String {
    init_repo(dir);
    for i in 1..=6 {
        commit_file(dir, "f.txt", &format!("v{i}"), &format!("c{i}"));
    }
    commit_oid_back(dir, 5)
}

#[test]
fn f4_commit_refuses_during_bisect() {
    let temp = TempDir::new().unwrap();
    let oldest = linear_history(temp.path());
    bisect(temp.path(), &["start", "HEAD", &oldest]).success();
    fs::write(temp.path().join("f.txt"), "MY EDIT").unwrap();
    takewhale()
        .args(["add", "f.txt"])
        .current_dir(temp.path())
        .assert()
        .success();
    takewhale()
        .args(["commit", "-m", "mid-bisect"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("bisect reset"));
}

#[test]
fn f4_bisect_refusal_does_not_advise_commit() {
    let temp = TempDir::new().unwrap();
    let oldest = linear_history(temp.path());
    bisect(temp.path(), &["start", "HEAD", &oldest]).success();
    fs::write(temp.path().join("f.txt"), "MY EDIT").unwrap();
    bisect(temp.path(), &["good"])
        .failure()
        .stderr(predicate::str::contains("bisect reset"))
        .stderr(predicate::str::contains("commit your changes").not())
        .stderr(predicate::str::contains("stash").not());
}

#[test]
fn f4_stash_then_bisect_reset_works() {
    let temp = TempDir::new().unwrap();
    let oldest = linear_history(temp.path());
    bisect(temp.path(), &["start", "HEAD", &oldest]).success();
    fs::write(temp.path().join("f.txt"), "MY EDIT").unwrap();
    run_ok(&temp, &["stash", "push"]);
    bisect(temp.path(), &["reset"]).success();
    assert_eq!(fs::read_to_string(temp.path().join("f.txt")).unwrap(), "v6");
}

/// A step that wrote some files and then failed leaves them at the step's
/// target. Retrying the same step must not read them as the user's edits.
#[test]
fn f4_bisect_retry_after_partial_checkout() {
    let learn = TempDir::new().unwrap();
    let oldest = linear_history(learn.path());
    bisect(learn.path(), &["start", "HEAD", &oldest]).success();
    bisect(learn.path(), &["good"]).success();
    let next = fs::read_to_string(learn.path().join("f.txt")).unwrap();

    let temp = TempDir::new().unwrap();
    let oldest = linear_history(temp.path());
    bisect(temp.path(), &["start", "HEAD", &oldest]).success();
    let before = fs::read_to_string(temp.path().join("f.txt")).unwrap();
    assert_ne!(before, next, "history must give distinct midpoints");
    fs::write(temp.path().join("f.txt"), &next).unwrap();
    bisect(temp.path(), &["good"]).success();
    assert_eq!(fs::read_to_string(temp.path().join("f.txt")).unwrap(), next);
}

// ============================================================================
// F6 — an operation that can stop part-way refuses to START while the index
// differs from HEAD, so abort/skip/continue never meet a foreign staged file.
// ============================================================================

fn assert_start_refused_staged_kept(temp: &TempDir, args: &[&str]) {
    takewhale()
        .args(args)
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("wip.psd"))
        .stderr(predicate::str::contains("staged"));
    assert_carried(temp);
}

#[test]
fn f6_merge_refuses_to_start_with_staged_file() {
    let temp = carry_setup();
    assert_start_refused_staged_kept(&temp, &["merge", "feat"]);
    assert!(!temp.path().join("b.txt").exists());
}

#[test]
fn f6_rebase_refuses_to_start_with_staged_file() {
    let temp = carry_setup();
    assert_start_refused_staged_kept(&temp, &["rebase", "feat"]);
}

#[test]
fn f6_cherry_pick_refuses_to_start_with_staged_file() {
    let temp = carry_setup();
    assert_start_refused_staged_kept(&temp, &["cherry-pick", "feat"]);
    assert_start_refused_staged_kept(&temp, &["cherry-pick", "--no-commit", "feat"]);
}

#[test]
fn f6_revert_refuses_to_start_with_staged_file() {
    let temp = carry_setup();
    assert_start_refused_staged_kept(&temp, &["revert", "HEAD"]);
    assert_start_refused_staged_kept(&temp, &["revert", "--no-commit", "HEAD"]);
    assert!(temp.path().join("c.txt").exists());
}

#[test]
fn f6_merge_refuses_with_staged_change_to_tracked_file() {
    let temp = carry_setup();
    fs::write(temp.path().join("a.txt"), "staged edit").unwrap();
    run_ok(&temp, &["add", "a.txt"]);
    fs::write(temp.path().join("a.txt"), "base").unwrap();
    takewhale()
        .args(["merge", "feat"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("a.txt"));
}

/// main edits p.txt; feat leaves it alone. The user's uncommitted p.txt equals
/// feat's bytes, but the merge writes main's merged tree, not feat's.
fn equal_to_other_side_setup() -> TempDir {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "p.txt", "base", "p base");
    commit_file(temp.path(), "q.txt", "q0", "q base");
    branch_create(temp.path(), "feat");
    branch_switch(temp.path(), "feat");
    commit_file(temp.path(), "q.txt", "q1", "feat edits q");
    branch_switch(temp.path(), "main");
    commit_file(temp.path(), "p.txt", "MAINP", "main edits p");
    fs::write(temp.path().join("p.txt"), "base").unwrap();
    temp
}

#[test]
fn f6_merge_refuses_edit_equal_to_other_side() {
    let temp = equal_to_other_side_setup();
    takewhale()
        .args(["merge", "feat"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("p.txt"));
    assert_eq!(
        fs::read_to_string(temp.path().join("p.txt")).unwrap(),
        "base"
    );
}

#[test]
fn f6_revert_refuses_edit_equal_to_target_parent() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "p.txt", "base", "p base");
    commit_file(temp.path(), "q.txt", "q1", "adds q");
    commit_file(temp.path(), "p.txt", "MAINP", "main edits p");
    fs::write(temp.path().join("p.txt"), "base").unwrap();
    takewhale()
        .args(["revert", "HEAD~1"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("p.txt"));
    assert_eq!(
        fs::read_to_string(temp.path().join("p.txt")).unwrap(),
        "base"
    );
}

/// The working file equals the target, but the staged blob is a different
/// copy that nothing else references.
#[test]
fn f6_switch_refuses_when_staged_blob_differs_from_target() {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "p.txt", "base", "p base");
    branch_create(temp.path(), "feat");
    branch_switch(temp.path(), "feat");
    commit_file(temp.path(), "p.txt", "FEAT", "feat edits p");
    branch_switch(temp.path(), "main");
    fs::write(temp.path().join("p.txt"), "STAGED-ONLY-COPY").unwrap();
    run_ok(&temp, &["add", "p.txt"]);
    fs::write(temp.path().join("p.txt"), "FEAT").unwrap();
    takewhale()
        .args(["branch", "switch", "feat"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("p.txt"));
    assert_eq!(
        fs::read_to_string(temp.path().join(".takewhale/HEAD"))
            .unwrap()
            .trim(),
        "ref: refs/heads/main"
    );
}

#[test]
fn f6_undo_edit_then_bisect_reset_works() {
    let temp = TempDir::new().unwrap();
    let oldest = linear_history(temp.path());
    bisect(temp.path(), &["start", "HEAD", &oldest]).success();
    let mid = fs::read_to_string(temp.path().join("f.txt")).unwrap();
    fs::write(temp.path().join("f.txt"), "MY EDIT").unwrap();
    bisect(temp.path(), &["reset"]).failure();
    fs::write(temp.path().join("f.txt"), mid).unwrap();
    bisect(temp.path(), &["reset"]).success();
    assert_eq!(fs::read_to_string(temp.path().join("f.txt")).unwrap(), "v6");
}

#[test]
fn f6_merge_refuses_with_staged_deletion() {
    let temp = carry_setup();
    run_ok(&temp, &["reset", "wip.psd"]);
    fs::remove_file(temp.path().join("wip.psd")).unwrap();
    fs::remove_file(temp.path().join("a.txt")).unwrap();
    run_ok(&temp, &["add", "a.txt"]);
    takewhale()
        .args(["merge", "feat"])
        .current_dir(temp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("a.txt"))
        .stderr(predicate::str::contains("staged"));
}

// ============================================================================
// F7 — `reset --soft` leaves the index alone: what was staged stays staged.
// ============================================================================

/// c1 {a.txt, b.txt}, c2 adds c.txt.
fn soft_setup() -> TempDir {
    let temp = TempDir::new().unwrap();
    init_repo(temp.path());
    commit_file(temp.path(), "a.txt", "A0", "one");
    commit_file(temp.path(), "b.txt", "B0", "two");
    commit_file(temp.path(), "c.txt", "C0", "three");
    temp
}

/// Soft-reset one commit, commit the index, then land the working tree on it.
fn soft_commit_checkout(temp: &TempDir) {
    run_ok(temp, &["reset", "--soft", "HEAD~1"]);
    run_ok(temp, &["commit", "-m", "from index"]);
    run_ok(temp, &["reset", "--hard", "HEAD"]);
}

#[test]
fn f7_reset_soft_keeps_staged_edit() {
    let temp = soft_setup();
    stage_new(temp.path(), "a.txt", "STAGEDS");
    fs::write(temp.path().join("a.txt"), "WORK").unwrap();
    soft_commit_checkout(&temp);
    assert_eq!(
        fs::read_to_string(temp.path().join("a.txt")).unwrap(),
        "STAGEDS"
    );
}

#[test]
fn f7_reset_soft_keeps_staged_new_file() {
    let temp = soft_setup();
    stage_new(temp.path(), "w.psd", "staged");
    run_ok(&temp, &["reset", "--soft", "HEAD~1"]);
    takewhale()
        .args(["status", "--porcelain"])
        .current_dir(temp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("A  w.psd"));
}

#[test]
fn f7_reset_soft_keeps_staged_deletion() {
    let temp = soft_setup();
    fs::remove_file(temp.path().join("b.txt")).unwrap();
    run_ok(&temp, &["add", "b.txt"]);
    soft_commit_checkout(&temp);
    assert!(!temp.path().join("b.txt").exists());
    assert!(temp.path().join("c.txt").exists());
}
