// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy
//! `gc --repack` stores old versions of a file as ZP deltas on the next newer
//! version, and every version still reads back.

use assert_cmd::Command;
use serde_json::Value;
use std::path::Path;
use tempfile::TempDir;

#[allow(deprecated)]
fn takewhale() -> Command {
    let mut c = Command::cargo_bin("takewhale").unwrap();
    c.env("TAKEWHALE_AUTHOR_NAME", "Test User")
        .env("TAKEWHALE_AUTHOR_EMAIL", "test@example.com")
        .env("TAKEWHALE_NO_KEYRING", "1")
        .env("TAKEWHALE_GC_GRACE_SECS", "0");
    c
}

fn human(dir: &Path, args: &[&str]) {
    takewhale().args(args).current_dir(dir).assert().success();
}

fn gc_machine(dir: &Path, extra: &[&str]) -> Value {
    let out = takewhale()
        .arg("--machine")
        .arg("gc")
        .args(extra)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    v["data"].clone()
}

fn version(i: u8) -> Vec<u8> {
    let mut x: u64 = 0x2545_F491_4F6C_DD1D;
    let mut v: Vec<u8> = (0..300 * 1024)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect();
    v[i as usize * 1000..i as usize * 1000 + 64].fill(i + 1);
    v
}

#[test]
fn gc_repack_stores_old_versions_as_differences_and_reads_back() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    human(dir, &["init", "-q"]);
    for i in 0..3u8 {
        std::fs::write(dir.join("clip.bin"), version(i)).unwrap();
        human(dir, &["add", "clip.bin"]);
        human(dir, &["commit", "-m", &format!("v{i}")]);
    }

    // A preview packs nothing and reports nothing packed.
    let d = gc_machine(dir, &["--repack", "--dry-run"]);
    assert_eq!(d["packed_objects"], 0, "{d}");
    assert!(!dir.join(".takewhale/objects/packs").exists());

    let d = gc_machine(dir, &["--repack", "--yes"]);
    assert!(d["packed_objects"].as_u64().unwrap() > 0, "{d}");
    assert!(d["stored_as_differences"].as_u64().unwrap() >= 2, "{d}");
    assert!(d["pack_bytes"].as_u64().unwrap() > 0, "{d}");

    // Every version is still intact: fsck re-hashes each packed object.
    human(dir, &["fsck"]);
    // Walk back one commit at a time; each step reads the older, delta-stored version.
    assert_eq!(std::fs::read(dir.join("clip.bin")).unwrap(), version(2));
    for i in [1u8, 0] {
        human(dir, &["reset", "--hard", "HEAD~1"]);
        assert_eq!(
            std::fs::read(dir.join("clip.bin")).unwrap(),
            version(i),
            "version {i}"
        );
    }
}
