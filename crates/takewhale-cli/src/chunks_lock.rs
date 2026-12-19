// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! `.takewhale/chunks.lock`: keeps the chunk sweep of `gc` from deleting a chunk
//! that a writer has just chosen to reuse.
//!
//! A writer (`add`, `stash`, `pull`, `fetch`, `clone`) checks whether a chunk
//! exists, skips the upload if it does, and only later writes the manifest that
//! names it. In between, `gc` may see that chunk as an orphan. Writers hold the
//! lock **shared** from their first chunk-exists check to their last manifest
//! write; the sweep takes it **exclusive**, re-lists the manifests, and deletes
//! only chunks no manifest names.
//!
//! A writer must drop its guard before calling `auto_gc::maybe_run`, which runs
//! gc in the same process: the sweep would wait for the writer's own guard.
//!
//! The lock is a local file. A second machine writing the same bucket is not
//! covered (as for gc before this lock existed).

use anyhow::{Context, Result};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long the sweep waits for writers before it skips the chunk delete.
pub const SWEEP_WAIT: Duration = Duration::from_secs(30);

/// A held lock; released when dropped (the OS also drops it on exit).
#[derive(Debug)]
pub struct ChunksLock {
    _file: File,
}

fn open(repo_root: &Path, name: &str) -> Result<File> {
    let path: PathBuf = repo_root.join(".takewhale").join(name);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))
}

/// Take the lock shared. Waits while a sweep holds it (the sweep is bounded by
/// its own work, not by this wait).
pub async fn shared(repo_root: &Path) -> Result<ChunksLock> {
    let file = open(repo_root, "chunks.lock")?;
    tokio::task::spawn_blocking(move || file.lock_shared().map(|()| file))
        .await?
        .map(|file| ChunksLock { _file: file })
        .context("locking chunks.lock (shared)")
}

/// Take `name` exclusive, polling for up to `wait`. `None` if it is still held.
async fn poll_exclusive(
    repo_root: &Path,
    name: &str,
    wait: Duration,
) -> Result<Option<ChunksLock>> {
    let file = open(repo_root, name)?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(ChunksLock { _file: file })),
            Err(TryLockError::WouldBlock) => {
                if start.elapsed() >= wait {
                    return Ok(None);
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(TryLockError::Error(e)) => {
                return Err(e).with_context(|| format!("locking {name} (exclusive)"));
            }
        }
    }
}

/// Take the lock exclusive, polling for up to `wait`. `None` if writers still
/// hold it: the caller skips the chunk delete and the next gc retries.
pub async fn exclusive(repo_root: &Path, wait: Duration) -> Result<Option<ChunksLock>> {
    poll_exclusive(repo_root, "chunks.lock", wait).await
}

/// How long a manual gc waits for another gc before `gc_running`.
pub const GC_WAIT: Duration = Duration::from_secs(10);

/// `.takewhale/gc.lock`: one gc per repository, held for the whole run.
/// Writers never take it. Order is always gc.lock, then chunks.lock.
pub async fn gc(repo_root: &Path, wait: Duration) -> Result<Option<ChunksLock>> {
    poll_exclusive(repo_root, "gc.lock", wait).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shared_locks_coexist_and_block_exclusive() {
        let tmp = tempfile::tempdir().unwrap();
        let a = shared(tmp.path()).await.unwrap();
        let b = shared(tmp.path()).await.unwrap();
        assert!(
            exclusive(tmp.path(), Duration::from_millis(150))
                .await
                .unwrap()
                .is_none(),
            "writers hold it"
        );
        drop(a);
        assert!(
            exclusive(tmp.path(), Duration::from_millis(150))
                .await
                .unwrap()
                .is_none(),
            "one writer still holds it"
        );
        drop(b);
        assert!(
            exclusive(tmp.path(), Duration::from_millis(150))
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn gc_lock_is_exclusive_and_waits() {
        let tmp = tempfile::tempdir().unwrap();
        let first = gc(tmp.path(), Duration::ZERO).await.unwrap().expect("free");
        let t = Instant::now();
        assert!(
            gc(tmp.path(), Duration::from_millis(150))
                .await
                .unwrap()
                .is_none(),
            "held"
        );
        assert!(t.elapsed() >= Duration::from_millis(150), "waited");
        drop(first);
        assert!(gc(tmp.path(), Duration::ZERO).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn shared_waits_for_exclusive() {
        let tmp = tempfile::tempdir().unwrap();
        let sweep = exclusive(tmp.path(), Duration::from_millis(10))
            .await
            .unwrap()
            .unwrap();
        let root = tmp.path().to_path_buf();
        let writer = tokio::spawn(async move { shared(&root).await.unwrap() });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!writer.is_finished(), "a writer must wait for the sweep");
        drop(sweep);
        tokio::time::timeout(Duration::from_secs(5), writer)
            .await
            .expect("writer proceeds once the sweep is done")
            .unwrap();
    }
}
