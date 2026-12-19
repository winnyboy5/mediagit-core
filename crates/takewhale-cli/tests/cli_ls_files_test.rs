// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! `takewhale ls-files --machine`: every working-folder file with its status.

use assert_cmd::Command;
use serde_json::Value;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

#[allow(deprecated)]
fn takewhale(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::cargo_bin("takewhale")
        .unwrap()
        .env("TAKEWHALE_AUTHOR_NAME", "Test User")
        .env("TAKEWHALE_AUTHOR_EMAIL", "test@example.com")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn run(dir: &Path, args: &[&str]) {
    let o = takewhale(dir, args);
    assert!(
        o.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn write(dir: &Path, name: &str, body: &[u8]) {
    let p = dir.join(name);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, body).unwrap();
}

/// `(path, status, staged)` rows, sorted as emitted.
fn ls(dir: &Path, extra: &[&str]) -> Vec<(String, String, bool)> {
    let mut args = vec!["--machine", "ls-files"];
    args.extend_from_slice(extra);
    let o = takewhale(dir, &args);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    v["data"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap().to_owned(),
                f["status"].as_str().unwrap().to_owned(),
                f["staged"].as_bool().unwrap(),
            )
        })
        .collect()
}

fn repo() -> TempDir {
    let d = TempDir::new().unwrap();
    run(d.path(), &["init", "-q"]);
    d
}

fn row(rows: &[(String, String, bool)], path: &str) -> (String, bool) {
    let r = rows
        .iter()
        .find(|r| r.0 == path)
        .unwrap_or_else(|| panic!("{path} missing in {rows:?}"));
    (r.1.clone(), r.2)
}

#[test]
fn untracked_file_is_new_and_unstaged() {
    let d = repo();
    write(d.path(), "a.bin", b"hello");
    let rows = ls(d.path(), &[]);
    assert_eq!(row(&rows, "a.bin"), ("new".into(), false));
    assert!(rows.iter().all(|r| !r.0.starts_with(".takewhale")));
}

#[test]
fn staged_new_file_is_flagged_staged() {
    let d = repo();
    write(d.path(), "a.bin", b"hello");
    run(d.path(), &["add", "a.bin"]);
    assert_eq!(row(&ls(d.path(), &[]), "a.bin"), ("new".into(), true));
}

#[test]
fn committed_modified_and_deleted() {
    let d = repo();
    write(d.path(), "keep.bin", b"1");
    write(d.path(), "edit.bin", b"2");
    write(d.path(), "gone.bin", b"3");
    run(d.path(), &["add", "."]);
    run(d.path(), &["commit", "-m", "c1"]);
    write(d.path(), "edit.bin", b"changed");
    fs::remove_file(d.path().join("gone.bin")).unwrap();
    let rows = ls(d.path(), &[]);
    assert_eq!(row(&rows, "keep.bin"), ("unchanged".into(), false));
    assert_eq!(row(&rows, "edit.bin"), ("modified".into(), false));
    assert_eq!(row(&rows, "gone.bin"), ("deleted".into(), false));
    run(d.path(), &["add", "edit.bin"]);
    assert_eq!(
        row(&ls(d.path(), &[]), "edit.bin"),
        ("modified".into(), true)
    );
}

#[test]
fn ignored_only_with_flag() {
    let d = repo();
    write(d.path(), ".takewhaleignore", b"*.tmp\n");
    write(d.path(), "x.tmp", b"t");
    write(d.path(), "y.bin", b"y");
    assert!(ls(d.path(), &[]).iter().all(|r| r.0 != "x.tmp"));
    assert_eq!(row(&ls(d.path(), &["--ignored"]), "x.tmp").0, "ignored");
}

#[test]
fn nested_dirs_use_forward_slashes_and_paths_filter() {
    let d = repo();
    write(d.path(), "a/b/c.bin", b"1");
    write(d.path(), "a/d.bin", b"2");
    write(d.path(), "ab/e.bin", b"3");
    let all = ls(d.path(), &[]);
    assert_eq!(row(&all, "a/b/c.bin").0, "new");
    let only: Vec<_> = ls(d.path(), &["a"]).into_iter().map(|r| r.0).collect();
    assert_eq!(only, ["a/b/c.bin", "a/d.bin"]);
}

#[test]
fn two_thousand_files() {
    let d = repo();
    for i in 0..2000 {
        write(d.path(), &format!("d{}/f{i}.bin", i % 20), b"x");
    }
    let rows = ls(d.path(), &[]);
    assert_eq!(rows.iter().filter(|r| r.1 == "new").count(), 2000);
}

/// BUG-012: a folder named in .takewhaleignore is listed (once, with a
/// trailing slash) by `status --ignored` and `ls-files --ignored`.
#[test]
fn bug012_ignored_folder_is_listed_with_trailing_slash() {
    let dir = tempfile::TempDir::new().unwrap();
    let d = dir.path();
    let run = |args: &[&str]| {
        let out = assert_cmd::Command::cargo_bin("takewhale")
            .unwrap()
            .args(args)
            .current_dir(d)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    run(&["init", "-q"]);
    std::fs::write(d.join(".takewhaleignore"), "*.log\nTemp/\n").unwrap();
    std::fs::create_dir_all(d.join("Temp/deep")).unwrap();
    std::fs::write(d.join("Temp/deep/more.tmp"), "x").unwrap();
    std::fs::write(d.join("debug.log"), "x").unwrap();

    let porcelain = run(&["status", "--porcelain", "--ignored"]);
    assert!(porcelain.lines().any(|l| l == "!! Temp/"), "{porcelain}");
    assert!(porcelain.contains("!! debug.log"), "{porcelain}");
    assert!(!porcelain.contains("more.tmp"), "{porcelain}");
    let ls = run(&["ls-files", "--ignored"]);
    assert!(ls.contains("Temp/"), "{ls}");
}
