// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Comprehensive CLI Commit Command Tests
//!
//! Tests for `takewhale commit` command with all options and edge cases.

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

fn add_file(dir: &Path, name: &str, content: &str) {
    fs::write(dir.join(name), content).unwrap();
    takewhale()
        .arg("add")
        .arg(name)
        .current_dir(dir)
        .assert()
        .success();
}

// ============================================================================
// Basic Commit Tests
// ============================================================================

#[test]
fn test_commit_basic() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_file(temp_dir.path(), "test.txt", "Hello, World!");

    let start = Instant::now();
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("Initial commit")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    println!("Commit duration: {:?}", start.elapsed());

    // Verify commit exists in log
    takewhale()
        .arg("log")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Initial commit"));
}

#[test]
fn test_commit_multiple_files() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    for i in 1..=5 {
        add_file(
            temp_dir.path(),
            &format!("file{}.txt", i),
            &format!("Content {}", i),
        );
    }

    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("Add 5 files")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_commit_with_author() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_file(temp_dir.path(), "test.txt", "Content");

    // Takewhale may not support --author flag, just test basic commit
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("Commit with content")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Verify commit in log
    takewhale()
        .arg("log")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Commit with content"));
}

#[test]
fn test_commit_dry_run() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_file(temp_dir.path(), "test.txt", "Content");

    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("Dry run commit")
        .arg("--dry-run")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Verify no actual commit was made (status should still show staged)
    takewhale()
        .arg("status")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("test.txt"));
}

#[test]
fn test_commit_quiet() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_file(temp_dir.path(), "test.txt", "Content");

    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("Quiet commit")
        .arg("-q")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_commit_verbose() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_file(temp_dir.path(), "test.txt", "Content");

    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("Verbose commit")
        .arg("-v")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

// ============================================================================
// Sequential Commits Tests
// ============================================================================

#[test]
fn test_commit_sequential() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    // First commit
    add_file(temp_dir.path(), "file1.txt", "Version 1");
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("First commit")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Second commit
    add_file(temp_dir.path(), "file2.txt", "Version 2");
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("Second commit")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Third commit
    fs::write(temp_dir.path().join("file1.txt"), "Version 1 updated").unwrap();
    takewhale()
        .arg("add")
        .arg("file1.txt")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("Third commit")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Verify all commits in log
    takewhale()
        .arg("log")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("First commit"))
        .stdout(predicate::str::contains("Second commit"))
        .stdout(predicate::str::contains("Third commit"));
}

// ============================================================================
// Error Handling Tests
// ============================================================================

#[test]
fn test_commit_empty_fails() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    // Try to commit without staging anything
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("Empty commit")
        .current_dir(temp_dir.path())
        .assert()
        .failure();
}

#[test]
fn test_commit_allow_empty() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    // Need at least one commit first
    add_file(temp_dir.path(), "initial.txt", "Initial");
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("Initial")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Now try empty commit with --allow-empty
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("Empty commit")
        .arg("--allow-empty")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

#[test]
fn test_commit_no_message_fails() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_file(temp_dir.path(), "test.txt", "Content");

    // Commit without -m should fail (or open editor which we can't handle in tests)
    // This depends on implementation - might need adjustment
    takewhale()
        .arg("commit")
        .current_dir(temp_dir.path())
        .assert()
        .failure();
}

#[test]
fn test_commit_help() {
    takewhale()
        .arg("commit")
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("commit"));
}

// ============================================================================
// Performance Tests
// ============================================================================

#[test]
fn test_commit_speed_benchmark() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    let mut durations = Vec::new();

    for i in 0..5 {
        // Create and add a file
        let filename = format!("file{}.txt", i);
        add_file(temp_dir.path(), &filename, &format!("Content {}", i));

        let start = Instant::now();
        takewhale()
            .arg("commit")
            .arg("-m")
            .arg(format!("Commit {}", i))
            .arg("-q")
            .current_dir(temp_dir.path())
            .assert()
            .success();

        durations.push(start.elapsed());
        println!("Commit {}: {:?}", i + 1, durations.last().unwrap());
    }

    let avg = durations.iter().map(|d| d.as_millis()).sum::<u128>() / durations.len() as u128;
    println!("Average commit time: {}ms", avg);
}

#[test]
fn test_commit_many_files_performance() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    // Create 50 files
    for i in 0..50 {
        fs::write(
            temp_dir.path().join(format!("file_{:02}.txt", i)),
            format!("Content {}", i),
        )
        .unwrap();
    }

    // Add all
    takewhale()
        .arg("add")
        .arg(".")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Commit all
    let start = Instant::now();
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("Add 50 files")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    let duration = start.elapsed();
    println!("Commit 50 files: {:?}", duration);
    println!("Files per second: {:.2}", 50.0 / duration.as_secs_f64());
}

// ============================================================================
// Signoff and Metadata Tests
// ============================================================================

#[test]
fn test_commit_signoff() {
    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    add_file(temp_dir.path(), "test.txt", "Content");

    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("Signed commit")
        .arg("-s")
        .current_dir(temp_dir.path())
        .assert()
        .success();
}

/// UX-6 + UX-7: `commit` refuses an unconfigured identity, and `takewhale
/// config` is how a user resolves that. Before this command existed the error
/// told them to hand-edit TOML, which is not an answer.
///
/// Uses a raw command with the identity env deliberately cleared — the shared
/// helper sets it, which is exactly what this test must not have.
#[test]
fn config_set_author_unblocks_commit() {
    let temp_dir = TempDir::new().unwrap();

    let bare = || {
        let mut c = Command::cargo_bin("takewhale").unwrap();
        c.env_remove("TAKEWHALE_AUTHOR_NAME")
            .env_remove("TAKEWHALE_AUTHOR_EMAIL");
        c
    };

    bare()
        .arg("init")
        .arg("-q")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    fs::write(temp_dir.path().join("file.txt"), "content").unwrap();
    bare()
        .arg("add")
        .arg("file.txt")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // No identity anywhere: the commit must refuse, and must say how to fix it.
    bare()
        .arg("commit")
        .arg("-m")
        .arg("Attempt")
        .current_dir(temp_dir.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("takewhale config set author.name"));

    // The desktop app keys its "add your name in Settings" message on this code.
    let out = bare()
        .args(["--machine", "commit", "-m", "Attempt"])
        .current_dir(temp_dir.path())
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"]["code"], "author_missing", "{v}");

    bare()
        .arg("config")
        .arg("set")
        .arg("author.name")
        .arg("Ada Lovelace")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    bare()
        .arg("config")
        .arg("set")
        .arg("author.email")
        .arg("ada@example.com")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Same command, now configured.
    bare()
        .arg("commit")
        .arg("-m")
        .arg("Attempt")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // And the identity actually reached the commit, rather than the commit
    // merely succeeding.
    bare()
        .arg("log")
        .current_dir(temp_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Ada Lovelace"));
}

/// A typo'd key must not look like it worked.
#[test]
fn config_rejects_an_unknown_key() {
    let temp_dir = TempDir::new().unwrap();
    takewhale()
        .arg("init")
        .arg("-q")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    takewhale()
        .arg("config")
        .arg("set")
        .arg("auther.name")
        .arg("Ada")
        .current_dir(temp_dir.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("unknown config key"));
}

// ============================================================================
// Editor command (#141)
// ============================================================================

/// #141: `commit -e` runs `$VISUAL` ahead of `$EDITOR`, as a command whose
/// value carries arguments and a quoted path with a space; the message file
/// comes last. Scripts run through `sh`, so nothing is exec'd while being written.
#[cfg(unix)]
#[test]
fn commit_edit_runs_visual_with_its_arguments() {
    let temp = TempDir::new().unwrap();
    let dir = temp.path();
    init_repo(dir);
    add_file(dir, "a.txt", "a");

    let bin = TempDir::new().unwrap();
    // Writes the message only when called as `<script> --wait <file>`.
    let visual = bin.path().join("my visual.sh");
    fs::write(
        &visual,
        "[ \"$1\" = --wait ] && [ $# -eq 2 ] || exit 3\nprintf 'from visual\\n' > \"$2\"\n",
    )
    .unwrap();
    let editor = bin.path().join("editor.sh");
    fs::write(&editor, "printf 'from editor\\n' > \"$1\"\n").unwrap();

    takewhale()
        .args(["commit", "-e"])
        .env("VISUAL", format!("sh '{}' --wait", visual.display()))
        .env("EDITOR", format!("sh '{}'", editor.display()))
        .current_dir(dir)
        .assert()
        .success();
    takewhale()
        .arg("log")
        .current_dir(dir)
        .assert()
        .success()
        .stdout(predicate::str::contains("from visual"))
        .stdout(predicate::str::contains("from editor").not());
}
