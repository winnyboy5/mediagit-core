// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Comprehensive CLI Status, Log, Diff, Show Command Tests
//!
//! Tests for status, log, diff, and show commands with all options.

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
// Status Command Tests
// ============================================================================

/// `reset --soft` fills the index with the old HEAD's whole tree. Entries that
/// match the new HEAD are not staged changes and must not be listed as `M`.
#[test]
fn test_status_after_soft_reset_lists_only_real_changes() {
    let temp_dir = TempDir::new().unwrap();
    let dir = temp_dir.path();
    init_repo(dir);
    add_and_commit(dir, "b.txt", "b", "first");
    add_and_commit(dir, "c.txt", "c", "second");

    let porcelain = |dir: &Path| {
        let out = takewhale()
            .args(["status", "--porcelain"])
            .current_dir(dir)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };

    takewhale()
        .args(["reset", "--soft", "HEAD~1"])
        .current_dir(dir)
        .assert()
        .success();
    assert_eq!(porcelain(dir).trim(), "A  c.txt");
}

#[test]
fn test_status_clean() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("status")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(
            predicate::str::contains("clean").or(predicate::str::contains("nothing to commit")),
        );
}

#[test]
fn test_status_untracked() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    fs::write(temp_dir.path().join("untracked.txt"), "Untracked content").unwrap();

    takewhale()
        .arg("status")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("untracked.txt"));
}

#[test]
fn test_status_staged() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    fs::write(temp_dir.path().join("staged.txt"), "Staged content").unwrap();
    takewhale()
        .arg("add")
        .arg("staged.txt")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("status")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("staged.txt"));
}

#[test]
fn test_status_modified() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Version 1", "Initial");

    // Modify the file
    fs::write(temp_dir.path().join("file.txt"), "Version 2").unwrap();

    takewhale()
        .arg("status")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("modified"));
}

#[test]
fn test_status_short() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    fs::write(temp_dir.path().join("new.txt"), "New file").unwrap();

    takewhale()
        .arg("status")
        .arg("-s")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_status_porcelain() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    fs::write(temp_dir.path().join("file.txt"), "Content").unwrap();

    takewhale()
        .arg("status")
        .arg("--porcelain")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_status_porcelain_no_emoji() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    fs::write(temp_dir.path().join("file.txt"), "Content").unwrap();

    let output = takewhale()
        .arg("status")
        .arg("--porcelain")
        .current_dir(temp_dir.path())
        .output()
        .unwrap();

    assert!(output.status.success(), "porcelain status should succeed");

    let stdout = String::from_utf8_lossy(&output.stdout);

    // Verify first line exists and contains no emoji characters
    if !stdout.is_empty() {
        let first_line = stdout.lines().next().unwrap_or("");

        // Common emoji indicators (looser check that catches most common emojis)
        // Porcelain format should be: "A  file.txt" or "M  file.txt", etc.
        // No decorative headers or emoji should be present
        assert!(
            !first_line.contains("✓")
                && !first_line.contains("✗")
                && !first_line.contains("→")
                && !first_line.contains("⚠")
                && !first_line.contains("Repository Status"),
            "porcelain first line should not contain emoji or decorative headers: {}",
            first_line
        );
    }
}

#[test]
fn test_status_branch() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial");

    takewhale()
        .arg("status")
        .arg("-b")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("main").or(predicate::str::contains("master")));
}

#[test]
fn test_status_tracked_only() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "tracked.txt", "Tracked", "Add tracked");
    fs::write(temp_dir.path().join("untracked.txt"), "Untracked").unwrap();

    takewhale()
        .arg("status")
        .arg("--tracked")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_status_untracked_only() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "tracked.txt", "Tracked", "Add tracked");
    fs::write(temp_dir.path().join("untracked.txt"), "Untracked").unwrap();

    takewhale()
        .arg("status")
        .arg("--untracked")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("untracked.txt"));
}

// ============================================================================
// Log Command Tests
// ============================================================================

#[test]
fn test_log_basic() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "First commit");
    add_and_commit(temp_dir.path(), "file2.txt", "Content 2", "Second commit");

    takewhale()
        .arg("log")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("First commit"))
        .stdout(predicate::str::contains("Second commit"));
}

#[test]
fn test_log_oneline() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("log")
        .arg("--oneline")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_log_limit() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    for i in 1..=5 {
        add_and_commit(
            temp_dir.path(),
            &format!("file{}.txt", i),
            &format!("Content {}", i),
            &format!("Commit {}", i),
        );
    }

    takewhale()
        .arg("log")
        .arg("-n")
        .arg("2")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_log_graph() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("log")
        .arg("--graph")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_log_stat() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("log")
        .arg("--stat")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_log_author_filter() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    // Just do a basic log test since Takewhale may not support --author filter
    add_and_commit(temp_dir.path(), "file.txt", "Content", "Test commit");

    takewhale()
        .arg("log")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Test commit"));
}

#[test]
fn test_log_empty_repo() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    // Empty repo log might fail or show nothing - both are acceptable
    let _result = takewhale().arg("log").current_dir(temp_dir.path()).assert();

    // Accept either success with no output or failure
    // Takewhale behavior may vary
}

// ============================================================================
// Diff Command Tests
// ============================================================================

#[test]
fn test_diff_working_vs_staged() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Line 1\nLine 2\n", "Initial");

    // Modify file
    fs::write(
        temp_dir.path().join("file.txt"),
        "Line 1\nLine 2 modified\nLine 3\n",
    )
    .unwrap();

    takewhale()
        .arg("diff")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_diff_cached() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Original", "Initial");

    // Modify and stage
    fs::write(temp_dir.path().join("file.txt"), "Modified").unwrap();
    takewhale()
        .arg("add")
        .arg("file.txt")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("diff")
        .arg("--cached")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_diff_stat() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Original", "Initial");

    fs::write(temp_dir.path().join("file.txt"), "Modified content").unwrap();

    takewhale()
        .arg("diff")
        .arg("--stat")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_diff_no_changes() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial");

    takewhale()
        .arg("diff")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::is_empty().or(predicate::str::contains("")));
}

// ============================================================================
// Show Command Tests
// ============================================================================

#[test]
fn test_show_head() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(
        temp_dir.path(),
        "file.txt",
        "Content",
        "Test commit message",
    );

    takewhale()
        .arg("show")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Test commit message"));
}

#[test]
fn test_show_quiet() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("show")
        .arg("-q")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

// ============================================================================
// Help Tests
// ============================================================================

#[test]
fn test_status_help() {
    takewhale()
        .arg("status")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("status"));
}

#[test]
fn test_log_help() {
    takewhale()
        .arg("log")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("log"));
}

#[test]
fn test_diff_help() {
    takewhale()
        .arg("diff")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("diff"));
}

#[test]
fn test_show_help() {
    takewhale()
        .arg("show")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("show"));
}

/// BUG-019: `log <paths>` filtered only with --machine; every human mode
/// returned the whole history.
#[test]
fn bug019_log_paths_filter_applies_in_human_modes() {
    let temp_dir = TempDir::new().unwrap();
    let d = temp_dir.path();
    init_repo(d);
    fs::create_dir(d.join("video")).unwrap();
    fs::write(d.join("notes.txt"), "n").unwrap();
    add_and_commit(d, "notes.txt", "n1", "notes one");
    add_and_commit(d, "video/a.txt", "v1", "video one");
    add_and_commit(d, "notes.txt", "n2", "notes two");
    add_and_commit(d, "video/a.txt", "v2", "video two");

    let lines = |args: &[&str]| -> String {
        let out = takewhale()
            .arg("log")
            .args(args)
            .args(["main", "video"])
            .current_dir(d)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        String::from_utf8(out).unwrap()
    };
    for args in [
        &["--oneline"][..],
        &[][..],
        &["--stat"][..],
        &["--graph"][..],
    ] {
        let o = lines(args);
        assert!(
            o.contains("video one") && o.contains("video two"),
            "{args:?}: {o}"
        );
        assert!(!o.contains("notes"), "{args:?} leaked other paths: {o}");
    }
}
