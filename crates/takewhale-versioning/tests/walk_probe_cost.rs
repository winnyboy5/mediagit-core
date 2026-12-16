// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! `walk_reachable` must cost an ordinary object no more storage requests than
//! a plain `read` of it (on S3 every `exists` is a HEAD), and must never
//! reassemble a chunked blob or a `deltas/` difference.

use async_trait::async_trait;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use takewhale_storage::StorageBackend;
use takewhale_storage::mock::MockBackend;
use takewhale_versioning::{ChunkStrategy, ObjectDatabase, ObjectType, Oid, walk_reachable};

#[derive(Debug, Default)]
struct Calls {
    exists: usize,
    gets: Vec<String>,
}

#[derive(Debug)]
struct CountingBackend {
    inner: Arc<MockBackend>,
    calls: Arc<Mutex<Calls>>,
}

impl CountingBackend {
    fn get_logged(&self, key: &str) {
        self.calls.lock().unwrap().gets.push(key.to_string());
    }
}

#[async_trait]
impl StorageBackend for CountingBackend {
    async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
        self.get_logged(key);
        self.inner.get(key).await
    }
    async fn get_range(&self, key: &str, offset: u64, len: u64) -> anyhow::Result<Vec<u8>> {
        self.get_logged(key);
        self.inner.get_range(key, offset, len).await
    }
    async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
        self.inner.put(key, data).await
    }
    async fn exists(&self, key: &str) -> anyhow::Result<bool> {
        self.calls.lock().unwrap().exists += 1;
        self.inner.exists(key).await
    }
    async fn delete(&self, key: &str) -> anyhow::Result<()> {
        self.inner.delete(key).await
    }
    async fn list_objects(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
        self.inner.list_objects(prefix).await
    }
    async fn head(&self, key: &str) -> anyhow::Result<Option<u64>> {
        self.inner.head(key).await
    }
}

fn odb(inner: &Arc<MockBackend>, calls: &Arc<Mutex<Calls>>) -> ObjectDatabase {
    let storage: Arc<dyn StorageBackend> = Arc::new(CountingBackend {
        inner: inner.clone(),
        calls: calls.clone(),
    });
    ObjectDatabase::with_optimizations(
        storage,
        100,
        Some(ChunkStrategy::Fixed { size: 256 * 1024 }),
        false,
        0,
    )
}

fn fresh() -> (Arc<MockBackend>, Arc<Mutex<Calls>>) {
    (
        Arc::new(MockBackend::new()),
        Arc::new(Mutex::new(Calls::default())),
    )
}

fn take(calls: &Arc<Mutex<Calls>>) -> Calls {
    std::mem::take(&mut *calls.lock().unwrap())
}

/// The walk costs the same exists/get calls as reading each object.
#[tokio::test]
async fn walk_over_ordinary_objects_costs_what_read_costs() {
    let (inner, calls) = fresh();
    let writer = odb(&inner, &calls);
    let mut oids = Vec::new();
    for i in 0..20u8 {
        let data = vec![i; 100 + i as usize];
        oids.push(writer.write(ObjectType::Blob, &data).await.unwrap());
    }

    take(&calls);
    let reader = odb(&inner, &calls);
    for oid in &oids {
        reader.read(oid).await.unwrap();
    }
    let read_cost = take(&calls);
    assert_eq!(read_cost.gets.len(), oids.len(), "one get per object");

    let walker = odb(&inner, &calls);
    let seen = walk_reachable(&walker, oids.iter().copied(), &HashSet::new())
        .await
        .unwrap();
    let walk_cost = take(&calls);
    assert_eq!(seen.len(), oids.len());
    assert_eq!(
        walk_cost.exists, read_cost.exists,
        "extra exists per object"
    );
    assert_eq!(walk_cost.gets.len(), read_cost.gets.len());
}

/// A chunked blob and a converted version are leaves: no chunk, no `deltas/`
/// payload, no manifest is ever fetched.
#[tokio::test]
async fn walk_never_reads_large_blobs_whole() {
    let (inner, calls) = fresh();
    let writer = odb(&inner, &calls);
    let mut body = vec![0u8; 2 * 1024 * 1024];
    let mut x = 1u64;
    for b in body.iter_mut() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *b = (x >> 24) as u8;
    }
    let mut oids: Vec<Oid> = Vec::new();
    for i in 0..2usize {
        let mut v = body.clone();
        v[i * 1000..i * 1000 + 64].fill(i as u8 + 1);
        oids.push(
            writer
                .write_chunked(ObjectType::Blob, &v, "f.bin")
                .await
                .unwrap(),
        );
    }
    writer
        .store_chunked_as_prefix_delta(&oids[0], &oids[1], 1, u64::MAX)
        .await
        .unwrap()
        .expect("converted");
    assert!(!writer.is_chunked(&oids[0]).await.unwrap());
    assert!(writer.is_large_blob(&oids[0]).await.unwrap());

    take(&calls);
    let walker = odb(&inner, &calls);
    let seen = walk_reachable(&walker, oids.iter().copied(), &HashSet::new())
        .await
        .unwrap();
    assert_eq!(seen.len(), 2, "both are reached");
    let cost = take(&calls);
    for key in &cost.gets {
        let whole = key.starts_with("chunks/")
            || key.starts_with("manifests/")
            || (key.starts_with("deltas/") && !key.ends_with(".meta"));
        assert!(!whole, "the walk fetched {key}");
    }
}
