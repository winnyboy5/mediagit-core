// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy
//! Hook 2: `gc --repack` stores old versions of a chunked file as differences
//! from the next newer one, every version still reads back, and the chunk lock
//! that makes the sweep safe never stalls an `add` that triggers auto-gc.

use assert_cmd::Command;
use std::path::Path;
use std::time::{Duration, Instant};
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

fn random(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// Six MiB: chunked by `add`.
fn version(i: u8) -> Vec<u8> {
    let mut v = random(1, 6 * 1024 * 1024);
    v[i as usize * 1000..i as usize * 1000 + 64].fill(i + 1);
    v
}

/// `.takewhale/objects/<repo id>`: the one directory the store lives in.
fn store(dir: &Path) -> std::path::PathBuf {
    std::fs::read_dir(dir.join(".takewhale/objects"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        // Not `.staging`, the repack temp dir beside the stores.
        .find(|p| {
            p.is_dir()
                && !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .expect("store directory")
}

fn names_under(dir: &Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return vec![];
    };
    entries
        .flatten()
        .flat_map(|e| {
            let p = e.path();
            if p.is_dir() { names_under(&p) } else { vec![p] }
        })
        .collect()
}

fn files_under(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| {
            let p = e.path();
            if p.is_dir() { files_under(&p) } else { 1 }
        })
        .sum()
}

#[test]
fn gc_repack_converts_large_versions_and_reads_back() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    human(dir, &["init", "-q"]);
    for i in 0..3u8 {
        std::fs::write(dir.join("clip.bin"), version(i)).unwrap();
        human(dir, &["add", "clip.bin"]);
        human(dir, &["commit", "-m", &format!("v{i}")]);
    }
    let objects = store(dir);
    assert!(
        files_under(&objects.join("manifests")) >= 3,
        "the file must be chunked for this test to mean anything"
    );
    let chunks_before = files_under(&objects.join("chunks"));

    let out = takewhale()
        .args(["gc", "--repack", "--yes"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success());

    // The repack step that follows packs the new deltas, so the report is the
    // witness, not the loose `deltas/` directory.
    let report = String::from_utf8_lossy(&out.stdout);
    assert!(
        report.contains("Large files stored as differences: 2"),
        "{report}"
    );
    assert!(
        files_under(&objects.join("chunks")) < chunks_before,
        "the chunks only the old versions used are freed"
    );

    // Every version is still intact: fsck re-hashes each stored object.
    human(dir, &["fsck", "--full"]);
    assert_eq!(std::fs::read(dir.join("clip.bin")).unwrap(), version(2));
    for i in [1u8, 0] {
        human(dir, &["reset", "--hard", "HEAD~1"]);
        assert_eq!(
            std::fs::read(dir.join("clip.bin")).unwrap(),
            version(i),
            "version {i}"
        );
    }
    human(dir, &["fsck", "--full"]);
}

/// `--machine` carries the large-file figures, with the same meaning as the
/// human report.
#[test]
fn gc_machine_report_has_large_fields() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    human(dir, &["init", "-q"]);
    for i in 0..3u8 {
        std::fs::write(dir.join("clip.bin"), version(i)).unwrap();
        human(dir, &["add", "clip.bin"]);
        human(dir, &["commit", "-m", &format!("v{i}")]);
    }
    let run = || {
        let out = takewhale()
            .args(["--machine", "gc", "--repack", "--yes"])
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        v["data"].clone()
    };
    let d = run();
    assert_eq!(d["large_stored_as_differences"], 2, "{d}");
    assert!(d["large_bytes_freed"].as_u64().unwrap() > 0, "{d}");
    assert_eq!(d["chunk_sweep_skipped"], false, "{d}");
    for k in ["large_kept_remote", "large_kept_depth", "large_kept_gain"] {
        assert_eq!(d[k], 0, "{k}: {d}");
    }
    // A second run has nothing new to convert and nothing more to free.
    let d = run();
    assert_eq!(d["large_stored_as_differences"], 0, "{d}");
    assert_eq!(d["large_bytes_freed"], 0, "{d}");
}

fn age_all(dir: &Path) {
    let old = std::time::SystemTime::now() - Duration::from_secs(7200);
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            age_all(&p);
        } else {
            std::fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
    }
}

/// With the default grace period the first `gc --repack` converts but cannot
/// free: the chunks of the converted versions are young orphans. They must
/// stay loose (not be packed with everything else), so a later gc frees them
/// and says how much.
#[test]
fn later_gc_frees_chunks_the_first_repack_left_loose() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    human(dir, &["init", "-q"]);
    for i in 0..3u8 {
        std::fs::write(dir.join("clip.bin"), version(i)).unwrap();
        human(dir, &["add", "clip.bin"]);
        human(dir, &["commit", "-m", &format!("v{i}")]);
    }
    let run = || {
        let out = takewhale()
            .env("TAKEWHALE_GC_GRACE_SECS", "3600")
            .args(["--machine", "gc", "--repack", "--yes"])
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        v["data"].clone()
    };
    let first = run();
    assert_eq!(first["large_stored_as_differences"], 2, "{first}");
    assert_eq!(first["large_bytes_freed"], 0, "{first}");
    assert!(
        files_under(&store(dir).join("chunks")) > 0,
        "the unused chunks were packed instead of left loose"
    );

    age_all(&store(dir));
    let later = run();
    assert!(later["chunks_deleted"].as_u64().unwrap() > 0, "{later}");
    assert!(
        later["chunk_bytes_reclaimed"].as_u64().unwrap() > 0,
        "{later}"
    );
    assert!(
        later["large_bytes_freed"].as_u64().unwrap() > 0,
        "the later run must report what it freed from large files: {later}"
    );

    human(dir, &["fsck", "--full"]);
    assert_eq!(std::fs::read(dir.join("clip.bin")).unwrap(), version(2));
    for i in [1u8, 0] {
        human(dir, &["reset", "--hard", "HEAD~1"]);
        assert_eq!(std::fs::read(dir.join("clip.bin")).unwrap(), version(i));
    }
}

/// The later run that frees the chunks says so in its own text output, even
/// though it converted nothing itself.
#[test]
fn later_gc_text_says_what_it_freed() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    human(dir, &["init", "-q"]);
    for i in 0..3u8 {
        std::fs::write(dir.join("clip.bin"), version(i)).unwrap();
        human(dir, &["add", "clip.bin"]);
        human(dir, &["commit", "-m", &format!("v{i}")]);
    }
    let text = |dir: &Path, args: &[&str]| {
        let out = takewhale()
            .env("TAKEWHALE_GC_GRACE_SECS", "3600")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let first = text(dir, &["gc", "--repack", "--yes"]);
    assert!(first.contains("Freed after the grace period."), "{first}");
    age_all(&store(dir));
    let later = text(dir, &["gc", "--yes"]);
    let line = later
        .lines()
        .find(|l| l.contains("Freed from large files:"))
        .unwrap_or_else(|| panic!("the freeing run printed no freed line: {later}"));
    assert!(
        !line.contains(" 0 B") && !line.contains("0 bytes"),
        "{line}"
    );
}

/// An `add` that trips auto-gc runs gc in its own process. Its shared chunk
/// lock must be gone by then, or the sweep waits out its 30 s and skips the
/// chunk delete.
#[test]
fn add_then_auto_gc_no_stall() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    human(dir, &["init", "-q"]);
    let write_all = |round: u64| {
        std::fs::write(dir.join("big.bin"), random(round, 6 * 1024 * 1024)).unwrap();
        for i in 0..110u32 {
            std::fs::write(dir.join(format!("f{i}.txt")), format!("{round} {i}")).unwrap();
        }
    };
    write_all(1);
    human(dir, &["add", "--all"]);
    let first_chunks = names_under(&store(dir).join("chunks"));
    assert!(!first_chunks.is_empty(), "big.bin must be chunked");

    // Re-staging orphans the first generation: 110+ loose blobs, a manifest
    // and its chunks, so auto-gc passes its threshold and sweeps the chunks.
    write_all(2);
    let start = Instant::now();
    takewhale()
        .env("TAKEWHALE_AUTO_GC_INTERVAL", "1")
        .args(["add", "--all"])
        .current_dir(dir)
        .assert()
        .success();
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "add waited {:?}: it held chunks.lock while auto-gc ran",
        start.elapsed()
    );
    // The first round's chunks (random data: none are shared) are gone.
    let left = first_chunks.iter().filter(|p| p.exists()).count();
    assert_eq!(
        left, 0,
        "the old chunks were not swept: the chunk delete was skipped"
    );
    human(dir, &["fsck", "--full"]);
}
