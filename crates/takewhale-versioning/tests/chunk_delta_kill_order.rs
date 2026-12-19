// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! QA-live R-03: the app is killed during an add, between the two writes of
//! a chunk delta. Every existence probe reads only `chunk-deltas/<id>.meta`,
//! so if `.meta` lands before its payload the chunk reports present but cannot
//! be read: the next add dedups against it, the commit succeeds, and checkout
//! fails. The payload must land first.

use async_trait::async_trait;
use std::sync::Arc;
use std::sync::Mutex;
use takewhale_storage::StorageBackend;
use takewhale_storage::mock::MockBackend;
use takewhale_versioning::{ChunkStrategy, ObjectDatabase, ObjectType, Oid};

const SIZE: usize = 4 * 1024 * 1024;

fn xorshift(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

fn version(i: usize) -> Vec<u8> {
    // Edits spread over the file, so most chunks change a little and are
    // stored as deltas of the previous version's chunks.
    let mut v = xorshift(1, SIZE);
    for k in (0..SIZE).step_by(65_536) {
        v[k..k + 64].fill(i as u8 + 1);
    }
    v
}

fn killing(inner: &Arc<MockBackend>) -> Arc<KilledAfterFirstDeltaWrite> {
    Arc::new(KilledAfterFirstDeltaWrite {
        inner: inner.clone(),
        armed: Mutex::new(true),
        dead: Mutex::new(false),
    })
}

/// No `.meta` may exist without its payload.
async fn assert_no_meta_without_payload(inner: &MockBackend) {
    let keys = inner.list_objects("chunk-deltas/").await.unwrap();
    for meta in keys.iter().filter(|k| k.ends_with(".meta")) {
        let payload = meta.trim_end_matches(".meta");
        assert!(
            keys.iter().any(|k| k == payload),
            "{meta} exists but {payload} does not"
        );
    }
}

fn new_odb(storage: Arc<dyn StorageBackend>) -> ObjectDatabase {
    ObjectDatabase::with_optimizations(
        storage,
        10_000_000,
        Some(ChunkStrategy::MediaAware),
        true,
        0,
    )
}

/// Dies right after the first `chunk-deltas/` write lands: every later
/// write or delete fails, as nothing runs after a kill.
struct KilledAfterFirstDeltaWrite {
    inner: Arc<MockBackend>,
    /// Off while the fixture's first version is written.
    armed: Mutex<bool>,
    dead: Mutex<bool>,
}

#[async_trait]
impl StorageBackend for KilledAfterFirstDeltaWrite {
    async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
        self.inner.get(key).await
    }
    async fn get_range(&self, key: &str, offset: u64, len: u64) -> anyhow::Result<Vec<u8>> {
        self.inner.get_range(key, offset, len).await
    }
    async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
        {
            let mut dead = self.dead.lock().unwrap();
            if *dead {
                anyhow::bail!("killed");
            }
            if key.starts_with("chunk-deltas/") && *self.armed.lock().unwrap() {
                *dead = true;
            }
        }
        self.inner.put(key, data).await
    }
    async fn exists(&self, key: &str) -> anyhow::Result<bool> {
        self.inner.exists(key).await
    }
    async fn delete(&self, key: &str) -> anyhow::Result<()> {
        if *self.dead.lock().unwrap() {
            anyhow::bail!("killed");
        }
        self.inner.delete(key).await
    }
    async fn list_objects(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
        self.inner.list_objects(prefix).await
    }
    async fn head(&self, key: &str) -> anyhow::Result<Option<u64>> {
        self.inner.head(key).await
    }
}

impl std::fmt::Debug for KilledAfterFirstDeltaWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KilledAfterFirstDeltaWrite")
    }
}

#[derive(Clone, Copy)]
enum Add {
    Sequential,
    Parallel,
    FromFile,
}

async fn add(odb: &ObjectDatabase, how: Add, i: usize) -> anyhow::Result<Oid> {
    match how {
        Add::Sequential => {
            odb.write_chunked(ObjectType::Blob, &version(i), "asset.psd")
                .await
        }
        Add::Parallel => {
            odb.write_chunked_parallel(ObjectType::Blob, &version(i), "asset.psd")
                .await
        }
        Add::FromFile => {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("asset.psd");
            std::fs::write(&path, version(i))?;
            odb.write_chunked_from_file(&path, "asset.psd", None, None)
                .await
        }
    }
}

/// Kill the add of version 1 between the two writes of its first chunk
/// delta, then add it again as the restarted app would.
async fn kill_add_then_readd(how: Add) {
    let inner = Arc::new(MockBackend::new());
    // One ODB for both versions: the similarity index that finds delta
    // bases lives in memory.
    let killing = killing(&inner);
    *killing.armed.lock().unwrap() = false;
    let odb = new_odb(killing.clone());
    add(&odb, how, 0).await.unwrap();
    *killing.armed.lock().unwrap() = true;
    let _ = add(&odb, how, 1).await;
    assert!(
        *killing.dead.lock().unwrap(),
        "fixture: version 1 must try to store a chunk delta"
    );

    assert_no_meta_without_payload(&inner).await;

    let oid = add(&new_odb(inner.clone()), how, 1).await.unwrap();
    assert_eq!(new_odb(inner.clone()).read(&oid).await.unwrap(), version(1));
}

#[tokio::test]
async fn kill_in_sequential_add_leaves_store_readable() {
    kill_add_then_readd(Add::Sequential).await;
}

#[tokio::test]
async fn kill_in_parallel_add_leaves_store_readable() {
    kill_add_then_readd(Add::Parallel).await;
}

#[tokio::test]
async fn kill_in_add_from_file_leaves_store_readable() {
    kill_add_then_readd(Add::FromFile).await;
}

/// Same kill on the path a pull and the server's delta upload take.
#[tokio::test]
async fn kill_between_received_delta_writes_leaves_store_readable() {
    let inner = Arc::new(MockBackend::new());
    let base_data = vec![0xABu8; 64 * 1024];
    let base = Oid::hash(&base_data);
    new_odb(inner.clone())
        .write_full_chunk(&base, &base_data)
        .await
        .unwrap();
    let mut data = base_data.clone();
    data.extend_from_slice(b"edit");
    let child = Oid::hash(&data);
    let payload = takewhale_compression::TypeAwareCompressor::compress_typed(
        &takewhale_compression::SmartCompressor::new(),
        &takewhale_versioning::DeltaEncoder::encode(&base_data, &data).to_bytes(),
        takewhale_compression::ObjectType::Unknown,
    )
    .unwrap();

    let killing = killing(&inner);
    let _ = new_odb(killing.clone())
        .write_chunk_delta(&child, &base, &payload)
        .await;
    assert!(
        *killing.dead.lock().unwrap(),
        "fixture: a delta write must start"
    );

    assert_no_meta_without_payload(&inner).await;
    let delta_key = format!("chunk-deltas/{}", child.to_hex());
    assert!(
        inner.exists(&delta_key).await.unwrap(),
        "the payload landed"
    );
    assert!(
        !new_odb(inner.clone()).chunk_exists(&child).await.unwrap(),
        "a chunk whose .meta never landed must not report present"
    );
}
