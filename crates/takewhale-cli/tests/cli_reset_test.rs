// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Comprehensive CLI Reset Command Tests
//!
//! Tests for `takewhale reset` command with all modes and options.
//!
//! Run: `cargo test --test cli_reset_test`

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
// Reset Help Tests
// ============================================================================

#[test]
fn test_reset_help() {
    takewhale()
        .arg("reset")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("--soft"))
        .stdout(predicate::str::contains("--hard"))
        .stdout(predicate::str::contains("HEAD"));
}

// ============================================================================
// Reset Soft Mode Tests
// ============================================================================

#[test]
#[ignore] // Requires full working tree support
fn test_reset_soft_head() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file1.txt", "v1", "First commit");
    add_and_commit(temp_dir.path(), "file1.txt", "v2", "Second commit");

    // Soft reset to HEAD~1
    takewhale()
        .arg("reset")
        .arg("--soft")
        .arg("HEAD~1")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("HEAD is now at"));

    // File should still have new content (working tree unchanged)
    let content = fs::read_to_string(temp_dir.path().join("file1.txt")).unwrap();
    assert_eq!(content, "v2");
}

// ============================================================================
// Reset Mixed Mode Tests (default)
// ============================================================================

#[test]
#[ignore] // Requires full index support
fn test_reset_mixed_default() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file1.txt", "v1", "First commit");
    add_and_commit(temp_dir.path(), "file1.txt", "v2", "Second commit");

    // Mixed reset (default) to HEAD~1
    takewhale()
        .arg("reset")
        .arg("HEAD~1")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("changes are unstaged"));
}

// ============================================================================
// Reset Hard Mode Tests
// ============================================================================

#[test]
#[ignore] // Requires full checkout support
fn test_reset_hard() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file1.txt", "v1", "First commit");
    add_and_commit(temp_dir.path(), "file1.txt", "v2", "Second commit");

    // Hard reset to HEAD~1
    takewhale()
        .arg("reset")
        .arg("--hard")
        .arg("HEAD~1")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("working tree updated"));

    // File should now have old content
    let content = fs::read_to_string(temp_dir.path().join("file1.txt")).unwrap();
    assert_eq!(content, "v1");
}

// ============================================================================
// Reset Path (Unstage) Tests
// ============================================================================

#[test]
#[ignore] // Requires index tracking
fn test_reset_path_unstage() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file1.txt", "v1", "Initial");

    // Add a new file to staging
    fs::write(temp_dir.path().join("file2.txt"), "new file").unwrap();
    takewhale()
        .arg("add")
        .arg("file2.txt")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Unstage file2.txt
    takewhale()
        .arg("reset")
        .arg("file2.txt")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Unstaged"));

    // File should still exist in working directory
    assert!(temp_dir.path().join("file2.txt").exists());
}

#[test]
#[ignore] // Requires index tracking
fn test_reset_all_paths() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "base.txt", "base", "Initial");

    // Add multiple files
    fs::write(temp_dir.path().join("a.txt"), "a").unwrap();
    fs::write(temp_dir.path().join("b.txt"), "b").unwrap();
    takewhale()
        .arg("add")
        .arg(".")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Unstage all with reset .
    takewhale()
        .arg("reset")
        .arg(".")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Unstaged all files"));
}

// ============================================================================
// Reset HEAD Reference Tests
// ============================================================================

#[test]
#[ignore] // Requires multiple commits
fn test_reset_head_tilde_n() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "f.txt", "1", "Commit 1");
    add_and_commit(temp_dir.path(), "f.txt", "2", "Commit 2");
    add_and_commit(temp_dir.path(), "f.txt", "3", "Commit 3");

    // Reset 2 commits back
    takewhale()
        .arg("reset")
        .arg("--soft")
        .arg("HEAD~2")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
#[ignore] // Requires commit history
fn test_reset_head_caret() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "f.txt", "1", "Commit 1");
    add_and_commit(temp_dir.path(), "f.txt", "2", "Commit 2");

    // Reset using HEAD^
    takewhale()
        .arg("reset")
        .arg("--soft")
        .arg("HEAD^")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

// ============================================================================
// Error Case Tests
// ============================================================================

#[test]
fn test_reset_no_repo() {
    let temp_dir = TempDir::new().unwrap();

    takewhale()
        .arg("reset")
        .current_dir(temp_dir.path())
        .assert()
        .failure();
}

#[test]
#[ignore] // Requires error handling for invalid refs
fn test_reset_invalid_ref() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());
    add_and_commit(temp_dir.path(), "f.txt", "content", "Initial");

    takewhale()
        .arg("reset")
        .arg("nonexistent_ref")
        .current_dir(temp_dir.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("Unknown revision"));
}

// ============================================================================
// Quiet Mode Tests
// ============================================================================

#[test]
#[ignore]
fn test_reset_quiet() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());
    add_and_commit(temp_dir.path(), "f.txt", "v1", "Commit 1");
    add_and_commit(temp_dir.path(), "f.txt", "v2", "Commit 2");

    takewhale()
        .arg("reset")
        .arg("--soft")
        .arg("-q")
        .arg("HEAD~1")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::is_empty());
}

// ============================================================================
// BUG-035: every revision form that log/checkout accept works for reset
// ============================================================================

fn tip(dir: &Path) -> String {
    fs::read_to_string(dir.join(".takewhale/refs/heads/main"))
        .unwrap()
        .trim()
        .to_string()
}

#[test]
fn bug035_reset_accepts_remote_tracking_tag_and_caret() {
    let temp_dir = TempDir::new().unwrap();
    let d = temp_dir.path();
    init_repo(d);
    add_and_commit(d, "f.txt", "v1", "One");
    let first = tip(d);
    fs::create_dir_all(d.join(".takewhale/refs/remotes/origin")).unwrap();
    fs::create_dir_all(d.join(".takewhale/refs/tags")).unwrap();
    fs::write(d.join(".takewhale/refs/remotes/origin/main"), &first).unwrap();
    fs::write(d.join(".takewhale/refs/tags/v1"), &first).unwrap();
    add_and_commit(d, "f.txt", "v2", "Two");

    for spec in ["origin/main", "v1", "HEAD^"] {
        add_and_commit(d, "f.txt", &format!("again-{spec}"), "More");
        takewhale()
            .args(["reset", "--hard", spec])
            .current_dir(d)
            .assert()
            .success();
    }
    takewhale()
        .args(["reset", "--hard", "origin/main"])
        .current_dir(d)
        .assert()
        .success();
    assert_eq!(fs::read_to_string(d.join("f.txt")).unwrap(), "v1");
    assert_eq!(tip(d), first);
}

/// R-12 / IMP-097: `reset --hard` over a file another program holds open
/// fails with a plain headline. The raw OS text (`os error 5/32`) stays in
/// the Details line only.
#[cfg(windows)]
#[test]
fn reset_hard_over_a_locked_file_has_a_plain_headline() {
    use std::os::windows::fs::OpenOptionsExt;
    let temp_dir = TempDir::new().unwrap();
    let dir = temp_dir.path();
    init_repo(dir);
    add_and_commit(dir, "a.txt", "one", "c1");
    add_and_commit(dir, "a.txt", "two", "c2");

    // Share mode 0: no other process may read, write or delete it.
    let _held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(dir.join("a.txt"))
        .unwrap();
    let out = takewhale()
        .args(["--verbose", "reset", "--hard", "HEAD~1"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    let headline = stderr
        .lines()
        .find(|l| l.contains("Error:"))
        .unwrap_or_else(|| panic!("no headline: {stderr}"));
    assert!(!headline.contains("os error"), "raw headline: {stderr}");
    assert!(
        headline.contains("in use by another program") || headline.contains("denied"),
        "{stderr}"
    );
    // The failure must be the rename over the held file, not an earlier read.
    let details = stderr
        .lines()
        .find(|l| l.contains("Details:"))
        .unwrap_or("");
    assert!(details.contains("rename"), "{stderr}");
}
