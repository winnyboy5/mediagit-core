// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Push of a large version that `gc --repack` stored as a difference.
//!
//! Such a version has no manifest, so it cannot go up as manifest + chunks. It
//! is read back whole and chunked again into a temp store, with the repo's
//! chunk strategy, CDC seed and the real file name, so the chunk ids match what
//! `add` made. The temp store is uploaded like any chunked object and removed
//! when the push ends, on success or error.

use super::*;
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use takewhale_storage::LocalBackend;

/// Prefix of every temp store directory under `Rechunk::tmp_root`.
pub const RECHUNK_PREFIX: &str = "push-rechunk-";
/// A directory with no `.lock` is a crash between mkdir and lock: it is stale after this.
const NO_LOCK_STALE_AFTER: Duration = Duration::from_secs(3600);
/// A dir younger than this is never touched: its owner may not have taken
/// the lock yet, and a cleaner that locked first would make it fail.
const MIN_AGE: Duration = Duration::from_secs(60);

/// How a push re-chunks a converted version. Set with `ProtocolClient::with_rechunk`.
/// Without it, such a version goes whole in the metadata pack, as before Hook 2.
#[derive(Debug, Clone)]
pub struct Rechunk {
    /// `.takewhale/tmp`: where the temp stores are made.
    pub tmp_root: PathBuf,
    pub strategy: takewhale_versioning::ChunkStrategy,
    pub delta_enabled: bool,
    pub cdc_seed: u64,
}

/// A temp store directory, locked from creation. Field order is drop order: the
/// lock is released before the directory goes (Windows cannot delete an open file).
struct RechunkDir {
    path: PathBuf,
    lock: Option<File>,
}

impl RechunkDir {
    fn create(root: &Path) -> Result<Self> {
        std::fs::create_dir_all(root).context("create push temp root")?;
        let dir = tempfile::Builder::new()
            .prefix(&format!("{RECHUNK_PREFIX}{}-", std::process::id()))
            .tempdir_in(root)
            .context("create push temp store")?
            .keep();
        // Locked before anything else is written, so a concurrent push never sees it as dead.
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(".lock"))
            .context("create push temp lock")?;
        lock.lock().context("lock push temp store")?;
        Ok(Self {
            path: dir,
            lock: Some(lock),
        })
    }
}

impl Drop for RechunkDir {
    fn drop(&mut self) {
        drop(self.lock.take());
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// The re-chunked versions of one push. Dropping it removes the temp store.
#[doc(hidden)]
pub struct Rechunked {
    pub odb: ObjectDatabase,
    /// The versions that now have a manifest in `odb`.
    pub oids: Vec<Oid>,
    _dir: RechunkDir,
}

impl Rechunked {
    /// The temp store directory (for tests).
    #[doc(hidden)]
    pub fn dir(&self) -> &Path {
        &self._dir.path
    }
}

/// Remove temp stores of pushes that no longer run, if older than a minute: a
/// `.lock` that can be taken (the OS drops a dead process's lock), or no
/// `.lock` and older than an hour.
pub fn clean_stale_rechunk_dirs(root: &Path) {
    clean_stale(root, MIN_AGE, NO_LOCK_STALE_AFTER);
}

fn clean_stale(root: &Path, min_age: Duration, no_lock_stale_after: Duration) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        let is_ours = entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with(RECHUNK_PREFIX));
        if !is_ours || !dir.is_dir() {
            continue;
        }
        let age = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok());
        if age.is_none_or(|a| a < min_age) {
            continue;
        }
        let stale = match File::options().write(true).open(dir.join(".lock")) {
            // Take the probe lock, drop it, then delete.
            Ok(f) => f.try_lock().is_ok(),
            Err(_) => age.is_some_and(|a| a > no_lock_stale_after),
        };
        if stale {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

impl ProtocolClient {
    /// Re-chunk `candidates` (large versions stored as differences) into a temp
    /// store. A version the chunker would not chunk is left out of the result:
    /// the caller sends it whole.
    #[doc(hidden)]
    pub async fn rechunk_converted(
        &self,
        odb: &ObjectDatabase,
        cfg: &Rechunk,
        candidates: &[Oid],
        trees: &[Oid],
    ) -> Result<Rechunked> {
        // The real file name, from the new trees: the chunker picks its rules by extension.
        let mut names: HashMap<Oid, String> = HashMap::new();
        for tree_oid in trees {
            let data = odb
                .read(tree_oid)
                .await
                .context(format!("Failed to read tree {tree_oid}"))?;
            let tree: Tree = takewhale_versioning::format::deserialize(&data)
                .context(format!("Failed to deserialize tree {tree_oid}"))?;
            for entry in tree.entries.values() {
                names.entry(entry.oid).or_insert_with(|| entry.name.clone());
            }
        }

        let dir = RechunkDir::create(&cfg.tmp_root)?;
        let backend = LocalBackend::new(dir.path.join("odb")).await?;
        let temp = ObjectDatabase::with_optimizations(
            Arc::new(backend),
            100,
            Some(cfg.strategy),
            cfg.delta_enabled,
            cfg.cdc_seed,
        );

        // ponytail: every candidate is re-chunked before the first upload, so temp
        // disk is the unique chunk bytes of ALL converted versions in this push
        // (up to the history's total size when a whole history goes to an empty
        // remote). Re-chunk and upload in byte-bounded batches if that bites.
        let mut done = Vec::new();
        for oid in candidates {
            // One at a time: the decode is the memory peak, about the file's size twice.
            let data = odb
                .read(oid)
                .await
                .context(format!("Failed to read large version {oid}"))?;
            let name = names.get(oid).map_or("", String::as_str);
            let written = temp
                .write_chunked(ObjectType::Blob, &data, name)
                .await
                .context(format!("Failed to re-chunk {oid}"))?;
            drop(data);
            anyhow::ensure!(written == *oid, "re-chunk of {oid} stored {written}");
            if temp.is_chunked(oid).await.unwrap_or(false) {
                done.push(*oid);
            }
        }
        Ok(Rechunked {
            odb: temp,
            oids: done,
            _dir: dir,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn dirs_are_unique_and_locked_before_anything_else() {
        let root = tempfile::tempdir().unwrap();
        let a = RechunkDir::create(root.path()).unwrap();
        let b = RechunkDir::create(root.path()).unwrap();
        assert_ne!(a.path, b.path);
        for d in [&a, &b] {
            assert_eq!(entries(&d.path), [".lock"], "the lock is the first entry");
            let probe = File::options()
                .write(true)
                .open(d.path.join(".lock"))
                .unwrap();
            assert!(probe.try_lock().is_err(), "the lock is held");
        }
    }

    #[test]
    fn drop_removes_the_dir() {
        let root = tempfile::tempdir().unwrap();
        let d = RechunkDir::create(root.path()).unwrap();
        std::fs::write(d.path.join("chunk"), b"x").unwrap();
        let path = d.path.clone();
        drop(d);
        assert!(!path.exists());
    }

    #[test]
    fn stale_dirs_are_removed_and_live_ones_kept() {
        let root = tempfile::tempdir().unwrap();
        // Dead owner: a .lock nobody holds.
        let dead = root.path().join("push-rechunk-1-aa");
        std::fs::create_dir(&dead).unwrap();
        File::create(dead.join(".lock")).unwrap();
        // Crash between mkdir and lock: no .lock, old.
        let no_lock = root.path().join("push-rechunk-2-bb");
        std::fs::create_dir(&no_lock).unwrap();
        // Live owner: the lock is held by an open handle.
        let live = RechunkDir::create(root.path()).unwrap();
        // Not ours.
        let other = root.path().join("keep-me");
        std::fs::create_dir(&other).unwrap();

        std::thread::sleep(Duration::from_millis(20));
        clean_stale(
            root.path(),
            Duration::from_millis(5),
            Duration::from_millis(10),
        );
        assert!(!dead.exists(), "unlocked .lock is dead");
        assert!(!no_lock.exists(), "no .lock and old is stale");
        assert!(live.path.exists(), "a held lock is alive");
        assert!(other.exists(), "other dirs are left alone");
    }

    #[test]
    fn a_young_dir_with_a_free_lock_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let young = root.path().join("push-rechunk-4-dd");
        std::fs::create_dir(&young).unwrap();
        File::create(young.join(".lock")).unwrap();
        clean_stale_rechunk_dirs(root.path());
        assert!(young.exists(), "a cleaner must not lock a fresh dir first");
    }

    #[test]
    fn a_young_dir_without_a_lock_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let young = root.path().join("push-rechunk-3-cc");
        std::fs::create_dir(&young).unwrap();
        clean_stale_rechunk_dirs(root.path());
        assert!(young.exists(), "a push between mkdir and lock must survive");
    }
}
