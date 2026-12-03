// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! T3: `gc --repack` stores old versions as ZP prefix deltas against the next
//! newer version (`repack_with_bases`), and only there.

use mediagit_storage::StorageBackend;
use mediagit_storage::mock::MockBackend;
use mediagit_versioning::{ObjectDatabase, ObjectType, Oid};
use std::collections::HashMap;
use std::sync::Arc;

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

/// Version `i` of one file: a shared random body with a distinct edit.
fn version(i: usize) -> Vec<u8> {
    let mut v = xorshift(1, 300 * 1024);
    v[i * 1000..i * 1000 + 64].fill(i as u8 + 1);
    v
}

fn new_odb(storage: &Arc<MockBackend>) -> ObjectDatabase {
    ObjectDatabase::with_smart_compression(storage.clone(), 100)
}

/// Write versions `0..n`; returns their oids and the oldest-to-newest map.
async fn write_chain(odb: &ObjectDatabase, n: usize) -> (Vec<Oid>, HashMap<Oid, Oid>) {
    let mut oids = Vec::new();
    for i in 0..n {
        oids.push(odb.write(ObjectType::Blob, &version(i)).await.unwrap());
    }
    let map = oids.windows(2).map(|w| (w[0], w[1])).collect();
    (oids, map)
}

/// ZP delta entries in every pack: `DELTA` + 32-byte base oid + "ZP" v1.
async fn zp_entries(storage: &Arc<MockBackend>) -> usize {
    let mut n = 0;
    for key in storage.list_objects("packs/").await.unwrap() {
        let bytes = storage.get(&key).await.unwrap();
        n += bytes
            .windows(40)
            .filter(|w| &w[..5] == b"DELTA" && w[37..40] == [0x5A, 0x50, 1])
            .count();
    }
    n
}

async fn assert_reads_back(storage: &Arc<MockBackend>, oids: &[Oid]) {
    let fresh = new_odb(storage);
    for (i, oid) in oids.iter().enumerate() {
        assert_eq!(fresh.read(oid).await.unwrap(), version(i), "version {i}");
        assert!(
            !storage.exists(&oid.to_hex()).await.unwrap(),
            "loose {i} kept"
        );
    }
}

#[tokio::test]
async fn repack_chain_reverse_zp() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(&storage);
    let (oids, map) = write_chain(&odb, 4).await;
    let stats = odb.repack_with_bases(0, true, &map).await.unwrap();
    assert_eq!(stats.delta_objects, 3, "v1-v3 are deltas, v4 is full");
    assert_eq!(zp_entries(&storage).await, 3);
    assert_reads_back(&storage, &oids).await;
}

#[tokio::test]
async fn repack_depth_keyframe() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(&storage);
    let (oids, map) = write_chain(&odb, 13).await;
    let stats = odb.repack_with_bases(0, true, &map).await.unwrap();
    // Distances 1..=10 from the tip are deltas; distance 11 is a keyframe
    // (its base is already at depth 10); distance 12 deltas against it.
    assert_eq!(stats.delta_objects, 11);
    assert_eq!(zp_entries(&storage).await, 11);
    assert_reads_back(&storage, &oids).await;
}

#[tokio::test]
async fn repack_gate_keeps_full_when_zp_bigger() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(&storage);
    let a = odb
        .write(ObjectType::Blob, &xorshift(11, 50_000))
        .await
        .unwrap();
    let b = odb
        .write(ObjectType::Blob, &xorshift(22, 50_000))
        .await
        .unwrap();
    let stats = odb
        .repack_with_bases(0, true, &HashMap::from([(a, b)]))
        .await
        .unwrap();
    assert_eq!(stats.delta_objects, 0, "unrelated bytes: ZP is not smaller");
    let fresh = new_odb(&storage);
    assert_eq!(fresh.read(&a).await.unwrap(), xorshift(11, 50_000));
}

#[tokio::test]
async fn repack_base_not_in_pack_stays_full() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(&storage);
    let newer = odb.write(ObjectType::Blob, &version(1)).await.unwrap();
    odb.repack_with_bases(0, true, &HashMap::new())
        .await
        .unwrap();
    let older = odb.write(ObjectType::Blob, &version(0)).await.unwrap();
    let stats = odb
        .repack_with_bases(0, true, &HashMap::from([(older, newer)]))
        .await
        .unwrap();
    assert_eq!(stats.delta_objects, 0, "base lives in another pack");
    assert_eq!(zp_entries(&storage).await, 0);
    assert_reads_back(&storage, &[older, newer]).await;
}

#[tokio::test]
async fn repack_cycle_in_map_stays_full() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(&storage);
    let (oids, _) = write_chain(&odb, 2).await;
    let cyc = HashMap::from([(oids[0], oids[1]), (oids[1], oids[0])]);
    let stats = odb.repack_with_bases(0, true, &cyc).await.unwrap();
    assert_eq!(
        stats.delta_objects, 0,
        "a base chain must never reach itself"
    );
    assert_reads_back(&storage, &oids).await;
}

#[tokio::test]
async fn repack_without_bases_makes_no_zp() {
    // Plain `repack` (what add and auto-gc could reach) never builds deltas,
    // however similar the loose objects are.
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(&storage);
    let (oids, _) = write_chain(&odb, 3).await;
    assert!(
        storage.list_objects("packs/").await.unwrap().is_empty(),
        "write must not pack"
    );
    let stats = odb.repack(0, true).await.unwrap();
    assert_eq!(stats.delta_objects, 0);
    assert_eq!(zp_entries(&storage).await, 0);
    assert_reads_back(&storage, &oids).await;
}
