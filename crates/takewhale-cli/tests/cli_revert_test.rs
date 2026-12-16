// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Comprehensive CLI Revert Command Tests
//!
//! Tests for `takewhale revert` command with all options.
//!
//! Run: `cargo test --test cli_revert_test`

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
// Revert Help Tests
// ============================================================================

#[test]
fn test_revert_help() {
    takewhale()
        .arg("revert")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("--no-commit"))
        .stdout(predicate::str::contains("--continue"))
        .stdout(predicate::str::contains("--abort"));
}

// ============================================================================
// Basic Revert Tests
// ============================================================================

#[test]
#[ignore] // Requires merge engine
fn test_revert_head() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "v1", "First commit");
    add_and_commit(temp_dir.path(), "file.txt", "v2", "Second commit");

    // Revert HEAD
    takewhale()
        .arg("revert")
        .arg("HEAD")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Created revert commit"));

    // File should now be v1 (reverted)
    let content = fs::read_to_string(temp_dir.path().join("file.txt")).unwrap();
    assert_eq!(content, "v1");
}

#[test]
#[ignore] // Requires merge engine
fn test_revert_by_oid_prefix() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "v1", "First commit");
    add_and_commit(temp_dir.path(), "file.txt", "v2", "Second commit");

    // Get latest commit OID from log
    let output = takewhale()
        .arg("log")
        .arg("--oneline")
        .arg("-n")
        .arg("1")
        .current_dir(temp_dir.path())
        .output()
        .unwrap();

    let log_line = String::from_utf8_lossy(&output.stdout);
    let oid_prefix: String = log_line.chars().take(7).collect();

    takewhale()
        .arg("revert")
        .arg(&oid_prefix)
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

// ============================================================================
// Revert with --no-commit
// ============================================================================

#[test]
#[ignore] // Requires merge engine
fn test_revert_no_commit() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "v1", "First commit");
    add_and_commit(temp_dir.path(), "file.txt", "v2", "Second commit");

    takewhale()
        .arg("revert")
        .arg("-n")
        .arg("HEAD")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("not committed"));

    // File content should be reverted
    let content = fs::read_to_string(temp_dir.path().join("file.txt")).unwrap();
    assert_eq!(content, "v1");
}

// ============================================================================
// Revert with Custom Message
// ============================================================================

#[test]
#[ignore] // Requires merge engine
fn test_revert_custom_message() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "v1", "Initial");
    add_and_commit(temp_dir.path(), "file.txt", "v2", "Change to revert");

    takewhale()
        .arg("revert")
        .arg("-m")
        .arg("Custom revert message")
        .arg("HEAD")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Check log for custom message
    takewhale()
        .arg("log")
        .arg("-n")
        .arg("1")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Custom revert message"));
}

// ============================================================================
// Revert Multiple Commits
// ============================================================================

#[test]
#[ignore] // Requires merge engine
fn test_revert_multiple_commits() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "v1", "Commit 1");
    add_and_commit(temp_dir.path(), "file.txt", "v2", "Commit 2");
    add_and_commit(temp_dir.path(), "file.txt", "v3", "Commit 3");

    takewhale()
        .arg("revert")
        .arg("HEAD~1")
        .arg("HEAD")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Successfully reverted 2 commit(s)",
        ));
}

// ============================================================================
// Revert Continue/Abort/Skip Tests
// ============================================================================

#[test]
fn test_revert_continue_no_revert_in_progress() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());
    add_and_commit(temp_dir.path(), "file.txt", "content", "Initial");

    // Should fail - no revert in progress
    takewhale()
        .arg("revert")
        .arg("--continue")
        .current_dir(temp_dir.path())
        .assert()
        .failure();
}

#[test]
fn test_revert_abort_no_revert_in_progress() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());
    add_and_commit(temp_dir.path(), "file.txt", "content", "Initial");

    // Should fail - no revert in progress
    takewhale()
        .arg("revert")
        .arg("--abort")
        .current_dir(temp_dir.path())
        .assert()
        .failure();
}

#[test]
fn test_revert_skip_no_revert_in_progress() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());
    add_and_commit(temp_dir.path(), "file.txt", "content", "Initial");

    // Should fail - no revert in progress
    takewhale()
        .arg("revert")
        .arg("--skip")
        .current_dir(temp_dir.path())
        .assert()
        .failure();
}

// ============================================================================
// Error Case Tests
// ============================================================================

#[test]
fn test_revert_no_commits_specified() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());
    add_and_commit(temp_dir.path(), "file.txt", "content", "Initial");

    // Should fail - must specify at least one commit
    takewhale()
        .arg("revert")
        .current_dir(temp_dir.path())
        .assert()
        .failure();
}

#[test]
fn test_revert_no_repo() {
    let temp_dir = TempDir::new().unwrap();

    takewhale()
        .arg("revert")
        .arg("HEAD")
        .current_dir(temp_dir.path())
        .assert()
        .failure();
}

#[test]
#[ignore] // Requires error handling
fn test_revert_initial_commit_fails() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());
    add_and_commit(temp_dir.path(), "file.txt", "content", "Initial");

    // Reverting the initial commit should fail (no parent)
    takewhale()
        .arg("revert")
        .arg("HEAD")
        .current_dir(temp_dir.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("Cannot revert initial commit"));
}

// ============================================================================
// Quiet Mode Tests
// ============================================================================

#[test]
#[ignore] // Requires merge engine
fn test_revert_quiet() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());
    add_and_commit(temp_dir.path(), "file.txt", "v1", "Commit 1");
    add_and_commit(temp_dir.path(), "file.txt", "v2", "Commit 2");

    takewhale()
        .arg("revert")
        .arg("-q")
        .arg("HEAD")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::is_empty());
}

// ============================================================================
// Revision forms go through the shared resolver
// ============================================================================

/// Three commits, each adding its own file, so reverting the middle one is clean.
fn three_commits(dir: &Path) {
    init_repo(dir);
    add_and_commit(dir, "a.txt", "a", "add a");
    add_and_commit(dir, "b.txt", "b", "add b");
    add_and_commit(dir, "c.txt", "c", "add c");
}

#[test]
fn revert_accepts_head_caret() {
    let t = TempDir::new().unwrap();
    three_commits(t.path());
    takewhale()
        .args(["revert", "HEAD^"])
        .current_dir(t.path())
        .assert()
        .success();
    assert!(!t.path().join("b.txt").exists(), "b.txt must be reverted");
    assert!(t.path().join("c.txt").exists());
}

#[test]
fn revert_accepts_a_short_id() {
    let t = TempDir::new().unwrap();
    three_commits(t.path());
    let out = takewhale()
        .args(["log", "--oneline"])
        .current_dir(t.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let line = text.lines().find(|l| l.contains("add b")).unwrap();
    let short: String = line
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_hexdigit())
        .collect();
    assert!(short.len() >= 4, "log line: {line}");
    takewhale()
        .args(["revert", &short])
        .current_dir(t.path())
        .assert()
        .success();
    assert!(!t.path().join("b.txt").exists());
}
