// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Integration tests for P4a: pHash-guided delta-base nomination.
//!
//! The images are generated here, so these tests run on every machine and
//! cannot pass by skipping. A quality-90/quality-85 re-export of one picture
//! is perceptually near-identical and byte-dissimilar (exactly the case plain
//! byte-sampling similarity detection misses, and the case pHash exists for).

use assert_cmd::Command;
use std::fs;
use std::path::{Path, PathBuf};
use takewhale_versioning::Oid;
use tempfile::TempDir;

/// A photo-like picture (smooth gradient plus noise), JPEG-encoded.
fn photo_jpeg(quality: u8) -> Vec<u8> {
    let img = image::RgbImage::from_fn(1024, 768, |x, y| {
        let n = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503)).wrapping_mul(2246822519) >> 27;
        image::Rgb([
            ((x / 5) as u8).saturating_add(n as u8),
            ((y / 4) as u8).saturating_add(n as u8),
            (((x + y) / 8) as u8).saturating_add(n as u8),
        ])
    });
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
        .encode_image(&img)
        .unwrap();
    out
}

/// The same encode with a COM (comment) segment right after SOI: only
/// metadata changed, the compressed image data is untouched.
fn with_comment(jpeg: &[u8]) -> Vec<u8> {
    let text = b"edited metadata";
    let len = (text.len() + 2) as u16;
    let mut out = jpeg[..2].to_vec();
    out.extend_from_slice(&[0xFF, 0xFE]);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(text);
    out.extend_from_slice(&jpeg[2..]);
    out
}

/// Mirrors the private `Entry` layout in `takewhale_cli::phash_index` — same
/// field order/types, so postcard decodes it identically without needing to
/// expose the type. Used only to verify the index round-tripped real data.
#[derive(serde::Deserialize)]
struct IndexEntry {
    #[allow(dead_code)]
    hash: u64,
    oid: [u8; 32],
}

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

/// Where the filesystem storage backend actually lands the `deltas/<hex>.meta`
/// key under layout v2: namespaced under the repo's sanitized directory
/// basename, then sharded on the *hash itself* (not the key string) —
/// `.takewhale/objects/<ns>/deltas/<h0:2>/<h2:4>/<hex>.meta` — co-located
/// with its binary sibling at the same shard (`local.rs::object_path`).
fn delta_meta_path(repo_root: &Path, oid: &Oid) -> PathBuf {
    let ns = takewhale_storage::sanitize_namespace(
        &repo_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    );
    let hex = oid.to_hex();
    repo_root
        .join(".takewhale")
        .join("objects")
        .join(ns)
        .join("deltas")
        .join(&hex[0..2])
        .join(&hex[2..4])
        .join(format!("{}.meta", hex))
}

fn read_index_entries(repo_root: &Path) -> Vec<IndexEntry> {
    let idx_path = repo_root.join(".takewhale").join("phash.idx");
    let bytes =
        fs::read(&idx_path).unwrap_or_else(|_| panic!("phash.idx not found at {idx_path:?}"));
    assert_eq!(bytes.first(), Some(&1u8), "format version byte must be 1");
    postcard::from_bytes(&bytes[1..]).expect("phash.idx should decode as Vec<IndexEntry>")
}

#[test]
fn test_phash_nominates_and_records_reexported_jpeg() {
    let v1_data = photo_jpeg(90);
    let v2_data = photo_jpeg(85);

    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    let v1_oid = Oid::hash(&v1_data);
    let v2_oid = Oid::hash(&v2_data);

    let dest = temp_dir.path().join("photo.jpg");

    // Commit v1 first, so it exists in the ODB as a candidate base.
    fs::write(&dest, &v1_data).unwrap();
    takewhale()
        .arg("add")
        .arg("photo.jpg")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("v1")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // Unrelated noise files alongside, so the add batch isn't just the one
    // image (mirrors a real mixed-content commit).
    fs::write(temp_dir.path().join("noise1.bin"), vec![7u8; 4096]).unwrap();
    fs::write(temp_dir.path().join("noise2.bin"), vec![9u8; 8192]).unwrap();

    // Overwrite with the re-exported v2 and add everything.
    fs::write(&dest, &v2_data).unwrap();
    takewhale()
        .arg("add")
        .arg(".")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // 1) The index must exist and have recorded both jpg versions —
    // this is the mechanism engaging, independent of the 80% gate outcome.
    let entries = read_index_entries(temp_dir.path());
    let recorded_oids: Vec<[u8; 32]> = entries.iter().map(|e| e.oid).collect();
    assert!(
        recorded_oids.contains(v1_oid.as_bytes()),
        "phash index should have recorded jpg_v1"
    );
    assert!(
        recorded_oids.contains(v2_oid.as_bytes()),
        "phash index should have recorded jpg_v2"
    );

    // 2) The 80% delta gate is the real decider, and for a RE-ENCODED pair it
    // must REJECT: quality-90 -> quality-85 re-quantizes every coefficient, so
    // the two files share almost no byte-level content (measured delta ≈ 95%
    // of original). pHash correctly nominates, the gate correctly declines —
    // pin that, so a future gate change that starts storing near-full-size
    // "deltas" for re-encodes gets caught here.
    let meta_path = delta_meta_path(temp_dir.path(), &v2_oid);
    assert!(
        !meta_path.exists(),
        "re-encoded JPEG pair shares too few bytes for delta; the 80% gate \
         must reject the pHash-nominated attempt"
    );
    let _ = v1_oid;
}

/// The case pHash actually unlocks: a byte-similar image edit (here a COM
/// metadata segment injected into the same JPEG encode — compressed image
/// data untouched). `should_use_delta()` categorically skips jpg, so before
/// P4a this file could never delta at all; with pHash nominating the prior
/// version, the delta passes the 80% gate easily and gets stored.
#[test]
fn test_phash_delta_accepted_for_metadata_edit() {
    let v1_data = photo_jpeg(90);
    let v2_data = with_comment(&v1_data);

    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    let v1_oid = Oid::hash(&v1_data);
    let v2_oid = Oid::hash(&v2_data);

    let dest = temp_dir.path().join("photo.jpg");
    fs::write(&dest, &v1_data).unwrap();
    takewhale()
        .arg("add")
        .arg("photo.jpg")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("v1")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    fs::write(&dest, &v2_data).unwrap();
    takewhale()
        .arg("add")
        .arg("photo.jpg")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    let meta_path = delta_meta_path(temp_dir.path(), &v2_oid);
    assert!(
        meta_path.exists(),
        "metadata-edit JPEG is byte-similar; the pHash-nominated delta must \
         pass the 80% gate and be stored"
    );
    let meta = fs::read_to_string(&meta_path).unwrap();
    assert!(
        meta.contains(&v1_oid.to_hex()),
        "delta metadata should reference jpg_v1 as base, got: {meta}"
    );
}

#[test]
fn test_phash_kill_switch_restores_prior_behavior() {
    let v1_data = photo_jpeg(90);
    let v2_data = photo_jpeg(85);

    let temp_dir = TempDir::new().unwrap();
    init_repo(temp_dir.path());

    let v2_oid = Oid::hash(&v2_data);

    let dest = temp_dir.path().join("photo.jpg");
    fs::write(&dest, &v1_data).unwrap();
    takewhale()
        .arg("add")
        .env("TAKEWHALE_PHASH", "0")
        .arg("photo.jpg")
        .current_dir(temp_dir.path())
        .assert()
        .success();
    takewhale()
        .arg("commit")
        .arg("-m")
        .arg("v1")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    fs::write(&dest, &v2_data).unwrap();
    takewhale()
        .arg("add")
        .env("TAKEWHALE_PHASH", "0")
        .arg("photo.jpg")
        .current_dir(temp_dir.path())
        .assert()
        .success();

    // With the kill switch set: no index file at all, and no delta attempt
    // for jpg_v2 (should_use_delta() already forbids delta for jpg/png
    // unconditionally, so this must be exactly the pre-P4a behavior).
    let idx_path = temp_dir.path().join(".takewhale").join("phash.idx");
    assert!(
        !idx_path.exists(),
        "TAKEWHALE_PHASH=0 must not create the index at all"
    );

    let meta_path = delta_meta_path(temp_dir.path(), &v2_oid);
    assert!(
        !meta_path.exists(),
        "TAKEWHALE_PHASH=0 must not attempt a delta for jpg (matches pre-P4a behavior)"
    );
}

/// BUG-001: an image whose bytes are already stored is not hashed again
/// (no second index entry for identical content under another name).
#[test]
fn test_phash_skips_already_stored_object() {
    let img =
        image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(x * 4) as u8, (y * 5) as u8, 7]));
    let tmp = TempDir::new().unwrap();
    init_repo(tmp.path());
    img.save(tmp.path().join("a.png")).unwrap();
    takewhale()
        .args(["add", "a.png"])
        .current_dir(tmp.path())
        .assert()
        .success();
    fs::copy(tmp.path().join("a.png"), tmp.path().join("b.png")).unwrap();
    takewhale()
        .args(["add", "b.png"])
        .current_dir(tmp.path())
        .assert()
        .success();
    assert_eq!(read_index_entries(tmp.path()).len(), 1);
}

/// A failed add still saves the pHash entries of the images it stored: the
/// objects exist, and "already stored" would skip them on the next run.
#[cfg(windows)]
#[test]
fn test_phash_saved_when_add_fails_midway() {
    use std::os::windows::fs::OpenOptionsExt;
    let img =
        image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(x * 4) as u8, (y * 5) as u8, 7]));
    let tmp = TempDir::new().unwrap();
    init_repo(tmp.path());
    img.save(tmp.path().join("a.png")).unwrap();
    fs::write(tmp.path().join("z.bin"), "locked").unwrap();
    // Nobody else may open it, so reading it fails (not an "untrackable" file).
    let _lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(tmp.path().join("z.bin"))
        .unwrap();
    takewhale()
        .args(["add", "--no-parallel", "a.png", "z.bin"])
        .current_dir(tmp.path())
        .assert()
        .failure();
    assert_eq!(read_index_entries(tmp.path()).len(), 1);
}

/// F2: `commit --include` stages images through the same worker as add, so it
/// saves their pHash entries too.
#[test]
fn test_phash_saved_by_commit_include() {
    let img =
        image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(x * 4) as u8, (y * 5) as u8, 7]));
    let tmp = TempDir::new().unwrap();
    init_repo(tmp.path());
    img.save(tmp.path().join("a.png")).unwrap();
    takewhale()
        .args(["commit", "-m", "img", "--include", "a.png"])
        .current_dir(tmp.path())
        .assert()
        .success();
    assert_eq!(read_index_entries(tmp.path()).len(), 1);
}

/// F2, error path: a failed `commit --include` still saves the entries of the
/// images it stored.
#[cfg(windows)]
#[test]
fn test_phash_saved_when_commit_include_fails_midway() {
    use std::os::windows::fs::OpenOptionsExt;
    let img =
        image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(x * 4) as u8, (y * 5) as u8, 7]));
    let tmp = TempDir::new().unwrap();
    init_repo(tmp.path());
    img.save(tmp.path().join("a.png")).unwrap();
    fs::write(tmp.path().join("z.bin"), "locked").unwrap();
    let _lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(tmp.path().join("z.bin"))
        .unwrap();
    takewhale()
        .args([
            "commit",
            "-m",
            "img",
            "--include",
            "a.png",
            "--include",
            "z.bin",
        ])
        .current_dir(tmp.path())
        .assert()
        .failure();
    assert_eq!(read_index_entries(tmp.path()).len(), 1);
}
