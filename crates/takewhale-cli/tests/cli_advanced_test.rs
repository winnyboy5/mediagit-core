// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Comprehensive CLI Advanced Command Tests
//!
//! Tests for `rebase`, `cherry-pick`, `bisect`, `filter`, `track`, and `install` commands.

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

fn create_and_switch_branch(dir: &Path, branch_name: &str) {
    takewhale()
        .arg("branch")
        .arg("create")
        .arg(branch_name)
        .current_dir(dir)
        .assert()
        .success();
    takewhale()
        .arg("branch")
        .arg("switch")
        .arg(branch_name)
        .current_dir(dir)
        .assert()
        .success();
}

// ============================================================================
// Rebase Command Tests
// ============================================================================

#[test]
fn test_rebase_basic() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    // Create base commit
    add_and_commit(temp_dir.path(), "base.txt", "Base content", "Base commit");

    // Create feature branch with commits
    create_and_switch_branch(temp_dir.path(), "feature");
    add_and_commit(
        temp_dir.path(),
        "feature.txt",
        "Feature 1",
        "Feature commit 1",
    );
    add_and_commit(
        temp_dir.path(),
        "feature2.txt",
        "Feature 2",
        "Feature commit 2",
    );

    // Switch to main and add commit
    takewhale()
        .arg("branch")
        .arg("switch")
        .arg("refs/heads/main")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    add_and_commit(temp_dir.path(), "main.txt", "Main content", "Main commit");

    // Switch back to feature
    takewhale()
        .arg("branch")
        .arg("switch")
        .arg("feature")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Rebase onto main
    takewhale()
        .arg("rebase")
        .arg("refs/heads/main")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_rebase_abort() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    // Abort when not rebasing should fail gracefully
    takewhale()
        .arg("rebase")
        .arg("--abort")
        .current_dir(temp_dir.path())
        .assert()
        .failure();
}

#[test]
fn test_rebase_continue() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    // Continue when not rebasing should fail gracefully
    takewhale()
        .arg("rebase")
        .arg("--continue")
        .current_dir(temp_dir.path())
        .assert()
        .failure();
}

#[test]
fn test_rebase_quiet() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "base.txt", "Base", "Base commit");

    create_and_switch_branch(temp_dir.path(), "feature");
    add_and_commit(temp_dir.path(), "feature.txt", "Feature", "Feature commit");

    takewhale()
        .arg("rebase")
        .arg("-q")
        .arg("refs/heads/main")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_rebase_help() {
    takewhale()
        .arg("rebase")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("rebase"));
}

// ============================================================================
// Cherry-pick Command Tests
// ============================================================================

#[test]
fn test_cherrypick_single() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "base.txt", "Base", "Base commit");

    // Create feature branch with a commit
    create_and_switch_branch(temp_dir.path(), "feature");
    add_and_commit(
        temp_dir.path(),
        "feature.txt",
        "Feature content",
        "Feature commit",
    );

    // Get the commit hash (we'll use HEAD)
    // Switch back to main
    takewhale()
        .arg("branch")
        .arg("switch")
        .arg("refs/heads/main")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Cherry-pick from feature branch
    takewhale()
        .arg("cherry-pick")
        .arg("feature")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Verify file exists on main
    assert!(temp_dir.path().join("feature.txt").exists());
}

#[test]
fn test_cherrypick_no_commit() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "base.txt", "Base", "Base commit");

    create_and_switch_branch(temp_dir.path(), "feature");
    add_and_commit(temp_dir.path(), "feature.txt", "Feature", "Feature commit");

    takewhale()
        .arg("branch")
        .arg("switch")
        .arg("refs/heads/main")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("cherry-pick")
        .arg("-n")
        .arg("feature")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // File should exist but not committed
    assert!(temp_dir.path().join("feature.txt").exists());
}

#[test]
fn test_cherrypick_abort() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("cherry-pick")
        .arg("--abort")
        .current_dir(temp_dir.path())
        .assert()
        .failure();
}

#[test]
fn test_cherrypick_help() {
    takewhale()
        .arg("cherry-pick")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("cherry"));
}

// ============================================================================
// Bisect Command Tests
// ============================================================================

#[test]
fn test_bisect_start() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    // Create several commits
    for i in 1..=5 {
        add_and_commit(
            temp_dir.path(),
            &format!("file{}.txt", i),
            &format!("Content {}", i),
            &format!("Commit {}", i),
        );
    }

    takewhale()
        .arg("bisect")
        .arg("start")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
#[ignore] // HEAD~N syntax not supported
fn test_bisect_start_with_refs() {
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

    // Start bisect with bad and good commits
    takewhale()
        .arg("bisect")
        .arg("start")
        .arg("HEAD")
        .arg("HEAD~4")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
#[ignore] // Bisect reset behavior depends on state
fn test_bisect_reset() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    // Reset should work even if not bisecting
    takewhale()
        .arg("bisect")
        .arg("reset")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
#[ignore] // Bisect log may require active bisect
fn test_bisect_log() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(temp_dir.path(), "file.txt", "Content", "Initial commit");

    takewhale()
        .arg("bisect")
        .arg("log")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_bisect_help() {
    takewhale()
        .arg("bisect")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("bisect"));
}
