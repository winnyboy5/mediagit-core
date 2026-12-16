// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy
//! #134: one gc per repository. A second gc waits, then reports `gc_running`;
//! auto-gc skips quietly; the lock dies with its holder.

use assert_cmd::Command;
use std::fs::{File, OpenOptions};
use std::path::Path;
use std::time::{Duration, Instant};
use tempfile::TempDir;

#[allow(deprecated)]
fn takewhale() -> Command {
    let mut c = Command::cargo_bin("takewhale").unwrap();
    c.env("TAKEWHALE_AUTHOR_NAME", "Test User")
        .env("TAKEWHALE_AUTHOR_EMAIL", "test@example.com")
        .env("TAKEWHALE_NO_KEYRING", "1")
        .env("TAKEWHALE_NO_AUTO_GC", "1");
    c
}

fn ok(dir: &Path, args: &[&str]) {
    takewhale().args(args).current_dir(dir).assert().success();
}

fn machine(dir: &Path, args: &[&str]) -> serde_json::Value {
    let out = takewhale()
        .arg("--machine")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "not an envelope ({e}): {}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

fn code(env: &serde_json::Value) -> &str {
    env["error"]["code"].as_str().unwrap_or("")
}

/// Objects the run scanned: always > 0 for a real run, 0 for a skipped one.
fn scanned(env: &serde_json::Value) -> u64 {
    env["data"]["objects_scanned"]
        .as_u64()
        .unwrap_or_else(|| panic!("no objects_scanned: {env}"))
}

fn repo_with_commit(dir: &Path) {
    ok(dir, &["init"]);
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    ok(dir, &["add", "a.txt"]);
    ok(dir, &["commit", "-m", "one"]);
}

fn lock_file(dir: &Path) -> File {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(".takewhale").join("gc.lock"))
        .unwrap()
}

#[test]
fn manual_gc_while_another_gc_runs_is_gc_running() {
    let d = TempDir::new().unwrap();
    repo_with_commit(d.path());
    let held = lock_file(d.path());
    held.try_lock().unwrap();
    let t = Instant::now();
    let env = machine(d.path(), &["gc", "--yes"]);
    assert_eq!(code(&env), "gc_running", "{env}");
    assert!(
        t.elapsed() >= Duration::from_secs(9),
        "manual gc waits ~10 s first"
    );
}

#[test]
fn auto_gc_while_another_gc_runs_skips_quietly() {
    let d = TempDir::new().unwrap();
    repo_with_commit(d.path());
    let free = machine(d.path(), &["gc", "--auto"]);
    assert!(scanned(&free) > 0, "a real auto run scans: {free}");
    // Holding the lock: auto-gc must skip at once (a waiting auto-gc takes ~10 s).
    let held = lock_file(d.path());
    held.try_lock().unwrap();
    let t = Instant::now();
    let env = machine(d.path(), &["gc", "--auto"]);
    assert_eq!(env["ok"], true, "{env}");
    assert_eq!(code(&env), "", "{env}");
    assert_eq!(scanned(&env), 0, "skipped auto-gc does no work: {env}");
    assert!(t.elapsed() < Duration::from_secs(5), "auto-gc never waits");
}

/// Child half of `gc_lock_freed_when_holder_process_dies`: take gc.lock, report, sleep.
#[test]
fn holder_child_do_not_run_directly() {
    let Ok(dir) = std::env::var("TAKEWHALE_TEST_GC_LOCK_HOLD") else {
        return;
    };
    let f = lock_file(Path::new(&dir));
    f.try_lock().unwrap();
    std::thread::sleep(Duration::from_secs(120));
}

/// Kills and reaps the holder even when the test panics.
struct Holder(std::process::Child);

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn gc_lock_freed_when_holder_process_dies() {
    let d = TempDir::new().unwrap();
    repo_with_commit(d.path());
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["holder_child_do_not_run_directly", "--exact", "--nocapture"])
        .env("TAKEWHALE_TEST_GC_LOCK_HOLD", d.path())
        .spawn()
        .unwrap();
    let mut child = Holder(child);
    // Wait until the child holds it: our own try_lock then fails.
    let probe = lock_file(d.path());
    let t = Instant::now();
    while probe.try_lock().is_ok() {
        probe.unlock().unwrap();
        assert!(
            t.elapsed() < Duration::from_secs(30),
            "child never took gc.lock"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // While held, auto-gc skips at once with no work.
    let t = Instant::now();
    let env = machine(d.path(), &["gc", "--auto"]);
    assert_eq!(scanned(&env), 0, "lock not honoured while held: {env}");
    assert!(t.elapsed() < Duration::from_secs(5), "auto-gc never waits");
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let t = Instant::now();
    ok(d.path(), &["gc", "--yes"]);
    assert!(
        t.elapsed() < Duration::from_secs(8),
        "gc waited on a dead holder (< 8 s; a stuck lock would wait the full 10 s GC_WAIT)"
    );
}
