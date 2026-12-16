// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Comprehensive CLI Stash Command Tests
//!
//! Tests for `takewhale stash` command with all subcommands and options.
//!
//! NOTE: The stash command is not fully implemented in Takewhale yet.
//! All tests are marked #[ignore] until the feature is complete.
//! Run with: `cargo test --test cli_stash_test -- --ignored`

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
// Stash Save Tests
// ============================================================================

#[test]
#[ignore]
fn test_stash_save() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(
        temp_dir.path(),
        "file.txt",
        "Initial content",
        "Initial commit",
    );

    fs::write(temp_dir.path().join("file.txt"), "Modified content").unwrap();

    takewhale()
        .arg("stash")
        .arg("save")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    let content = fs::read_to_string(temp_dir.path().join("file.txt")).unwrap();
    assert_eq!(content, "Initial content");
}

#[test]
#[ignore]
fn test_stash_save_with_message() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(
        temp_dir.path(),
        "file.txt",
        "Initial content",
        "Initial commit",
    );

    fs::write(temp_dir.path().join("file.txt"), "Modified content").unwrap();

    takewhale()
        .arg("stash")
        .arg("save")
        .arg("WIP: feature work")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("stash")
        .arg("list")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("WIP: feature work"));
}

#[test]
#[ignore]
fn test_stash_list() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(
        temp_dir.path(),
        "file.txt",
        "Initial content",
        "Initial commit",
    );

    takewhale()
        .arg("stash")
        .arg("list")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
#[ignore]
fn test_stash_pop() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(
        temp_dir.path(),
        "file.txt",
        "Initial content",
        "Initial commit",
    );

    fs::write(temp_dir.path().join("file.txt"), "Stashed content").unwrap();
    takewhale()
        .arg("stash")
        .arg("save")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("stash")
        .arg("pop")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    let content = fs::read_to_string(temp_dir.path().join("file.txt")).unwrap();
    assert_eq!(content, "Stashed content");
}

#[test]
#[ignore]
fn test_stash_apply() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(
        temp_dir.path(),
        "file.txt",
        "Initial content",
        "Initial commit",
    );

    fs::write(temp_dir.path().join("file.txt"), "Stashed content").unwrap();
    takewhale()
        .arg("stash")
        .arg("save")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("stash")
        .arg("apply")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    let content = fs::read_to_string(temp_dir.path().join("file.txt")).unwrap();
    assert_eq!(content, "Stashed content");
}

#[test]
#[ignore]
fn test_stash_drop() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(
        temp_dir.path(),
        "file.txt",
        "Initial content",
        "Initial commit",
    );

    fs::write(temp_dir.path().join("file.txt"), "Stashed content").unwrap();
    takewhale()
        .arg("stash")
        .arg("save")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("stash")
        .arg("drop")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
#[ignore]
fn test_stash_clear() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(
        temp_dir.path(),
        "file.txt",
        "Initial content",
        "Initial commit",
    );

    for i in 1..=3 {
        fs::write(temp_dir.path().join("file.txt"), format!("Content {}", i)).unwrap();
        takewhale()
            .arg("stash")
            .arg("save")
            .current_dir(temp_dir.path())
            .assert()
            .success();
    }

    takewhale()
        .arg("stash")
        .arg("clear")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_stash_help() {
    takewhale()
        .arg("stash")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("stash"));
}

// ============================================================================
// Stash Clear Non-Interactive Safety Tests
// ============================================================================

#[test]
fn test_stash_clear_non_interactive_requires_force() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_and_commit(
        temp_dir.path(),
        "file.txt",
        "Initial content",
        "Initial commit",
    );

    // Create a stash
    fs::write(temp_dir.path().join("file.txt"), "Modified content").unwrap();
    takewhale()
        .arg("stash")
        .arg("save")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Verify stash exists
    takewhale()
        .arg("stash")
        .arg("list")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("stash@{0}"));

    // Try to clear without --force (non-interactive) - should fail
    takewhale()
        .arg("stash")
        .arg("clear")
        .current_dir(temp_dir.path())
        .assert()
        .failure();

    // Verify stash is still intact after failed clear
    takewhale()
        .arg("stash")
        .arg("list")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("stash@{0}"));
}
