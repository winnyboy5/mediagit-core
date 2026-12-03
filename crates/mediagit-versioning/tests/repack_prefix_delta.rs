// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! T3: `gc --repack` stores old versions as ZP prefix deltas against the next
//! newer version (`repack_with_bases`), and only there.

use mediagit_storage::StorageBackend;
use mediagit_storage::mock::MockBackend;
use mediagit_versioning::{ObjectDatabase, ObjectType, Oid, PackReader, PackWriter};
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
    // Keyframes sit at fixed places counted from the oldest version: index 9
    // (v9) is whole, so v0..v8 chain to it and v10, v11 chain to the tip v12.
    // 13 versions, 2 whole, 11 deltas.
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

// ---- T6: gc --repack rewrites old whole-object packs ----

/// Whole-object pack keys: `packs/pack-<64 hex>.pack`.
async fn pack_keys(storage: &Arc<MockBackend>) -> Vec<String> {
    let mut keys: Vec<String> = storage
        .list_objects("packs/")
        .await
        .unwrap()
        .into_iter()
        .filter(|k| k.ends_with(".pack"))
        .collect();
    keys.sort();
    keys
}

async fn pack_oids(storage: &Arc<MockBackend>, key: &str) -> Vec<Oid> {
    PackReader::new(storage.get(key).await.unwrap())
        .unwrap()
        .list_objects()
}

/// v0 -> v1 packed, then v2 written loose. Returns (oids, old pack key).
async fn old_pack_then_loose(
    storage: &Arc<MockBackend>,
    odb: &ObjectDatabase,
    first_map: bool,
) -> (Vec<Oid>, String) {
    let (mut oids, map) = write_chain(odb, 2).await;
    let m = if first_map { map } else { HashMap::new() };
    odb.repack_with_bases(0, true, &m).await.unwrap();
    let old = pack_keys(storage).await;
    assert_eq!(old.len(), 1);
    oids.push(odb.write(ObjectType::Blob, &version(2)).await.unwrap());
    (oids, old[0].clone())
}

fn chain_map(oids: &[Oid]) -> HashMap<Oid, Oid> {
    oids.windows(2).map(|w| (w[0], w[1])).collect()
}

#[tokio::test]
async fn rewrite_incremental_reencodes_old_versions() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(&storage);
    let (oids, old_key) = old_pack_then_loose(&storage, &odb, true).await;
    assert_eq!(zp_entries(&storage).await, 1, "first pack: v0 against v1");
    let stats = odb
        .repack_with_bases(0, true, &chain_map(&oids))
        .await
        .unwrap();
    assert_eq!(stats.delta_objects, 2, "v0 and v1 are deltas, v2 is full");
    let keys = pack_keys(&storage).await;
    assert_eq!(keys.len(), 1, "old pack must be gone");
    assert_ne!(keys[0], old_key);
    assert_eq!(zp_entries(&storage).await, 2);
    assert_reads_back(&storage, &oids).await;
}

#[tokio::test]
async fn rewrite_carries_unreachable_entries() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(&storage);
    let stray = odb
        .write(ObjectType::Blob, &xorshift(99, 20_000))
        .await
        .unwrap();
    let (oids, _) = old_pack_then_loose(&storage, &odb, false).await;
    // `stray` and v0 appear neither as keys nor as values of the map.
    let map = HashMap::from([(oids[1], oids[2])]);
    odb.repack_with_bases(0, true, &map).await.unwrap();
    let keys = pack_keys(&storage).await;
    assert_eq!(keys.len(), 1);
    let held = pack_oids(&storage, &keys[0]).await;
    for oid in oids.iter().chain([&stray]) {
        assert!(held.contains(oid), "{oid} dropped by the rewrite");
    }
    let fresh = new_odb(&storage);
    assert_eq!(fresh.read(&stray).await.unwrap(), xorshift(99, 20_000));
}

#[tokio::test]
async fn rewrite_decodes_old_delta_entries() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(&storage);
    // Old pack: v0 is a ZP delta against v1.
    let (oids, _) = old_pack_then_loose(&storage, &odb, true).await;
    assert_eq!(zp_entries(&storage).await, 1);
    // New map points both old versions at v2: v0 must be re-encoded.
    let map = HashMap::from([(oids[0], oids[2]), (oids[1], oids[2])]);
    odb.repack_with_bases(0, true, &map).await.unwrap();
    let bytes = storage.get(&pack_keys(&storage).await[0]).await.unwrap();
    let on_v2 = bytes
        .windows(40)
        .filter(|w| &w[..5] == b"DELTA" && w[5..37] == *oids[2].as_bytes())
        .count();
    assert_eq!(on_v2, 2, "v0 and v1 are both deltas against v2");
    assert_reads_back(&storage, &oids).await;
}

/// Ranged reads of any pack key outside `good` return garbage.
#[derive(Debug)]
struct CorruptNewPacks {
    inner: Arc<MockBackend>,
    good: Vec<String>,
}

#[async_trait::async_trait]
impl StorageBackend for CorruptNewPacks {
    async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
        self.inner.get(key).await
    }
    async fn get_range(&self, key: &str, offset: u64, len: u64) -> anyhow::Result<Vec<u8>> {
        let mut bytes = self.inner.get_range(key, offset, len).await?;
        if key.starts_with("packs/") && !self.good.iter().any(|g| g == key) {
            bytes.iter_mut().for_each(|b| *b ^= 0xFF);
        }
        Ok(bytes)
    }
    async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
        self.inner.put(key, data).await
    }
    async fn exists(&self, key: &str) -> anyhow::Result<bool> {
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

#[tokio::test]
async fn rewrite_keeps_old_pack_when_readback_fails() {
    let storage = Arc::new(MockBackend::new());
    let (oids, old_key) = old_pack_then_loose(&storage, &new_odb(&storage), false).await;
    let wrapped: Arc<dyn StorageBackend> = Arc::new(CorruptNewPacks {
        inner: storage.clone(),
        good: vec![old_key.clone()],
    });
    let odb = ObjectDatabase::with_smart_compression(wrapped.clone(), 100);
    let stats = odb
        .repack_with_bases(0, true, &chain_map(&oids))
        .await
        .unwrap();
    assert!(
        storage.exists(&old_key).await.unwrap(),
        "old pack deleted although the new pack does not read back"
    );
    assert_eq!(stats.packs_rewritten, 0);
    assert!(
        stats.warnings.iter().any(|w| w.contains("Old pack kept")),
        "the failed read-back must reach the report: {:?}",
        stats.warnings
    );
    let fresh = ObjectDatabase::with_smart_compression(wrapped, 100);
    for (i, oid) in oids.iter().enumerate() {
        assert_eq!(fresh.read(oid).await.unwrap(), version(i), "version {i}");
    }
}

/// A cloud pack (`packs/<64 hex>`), with or without its `.jsonl` sidecar.
async fn put_cloud_pack(storage: &Arc<MockBackend>, with_jsonl: bool) -> (Oid, Vec<String>) {
    let content = xorshift(7, 4096);
    let oid = Oid::hash(&content);
    let mut w = PackWriter::new();
    w.add_object(oid, ObjectType::Blob, &content);
    let bytes = w.finalize();
    let hex = Oid::hash(&bytes).to_hex();
    let mut keys = vec![format!("packs/{hex}")];
    storage.put(&keys[0], &bytes).await.unwrap();
    if with_jsonl {
        let side = format!("packs/{}/{hex}.jsonl", &hex[..2]);
        storage.put(&side, b"{}\n").await.unwrap();
        keys.push(side);
    }
    (oid, keys)
}

async fn assert_cloud_pack_untouched(with_jsonl: bool) {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(&storage);
    let (cloud_oid, keys) = put_cloud_pack(&storage, with_jsonl).await;
    let mut before = Vec::new();
    for k in &keys {
        before.push(storage.get(k).await.unwrap());
    }
    let (oids, _) = old_pack_then_loose(&storage, &odb, false).await;
    odb.repack_with_bases(0, true, &chain_map(&oids))
        .await
        .unwrap();
    for (k, b) in keys.iter().zip(&before) {
        assert_eq!(&storage.get(k).await.unwrap(), b, "{k} changed");
    }
    let keys = pack_keys(&storage).await;
    assert_eq!(keys.len(), 1);
    assert!(
        !pack_oids(&storage, &keys[0]).await.contains(&cloud_oid),
        "cloud pack entry was pulled into the rewrite"
    );
    assert_reads_back(&storage, &oids).await;
}

#[tokio::test]
async fn rewrite_never_touches_cloud_packs() {
    assert_cloud_pack_untouched(true).await;
}

#[tokio::test]
async fn rewrite_ignores_orphan_cloud_pack_without_jsonl() {
    assert_cloud_pack_untouched(false).await;
}

#[tokio::test]
async fn rewrite_dedupes_oid_in_two_packs() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(&storage);
    let (oids, _) = write_chain(&odb, 2).await;
    // Keep loose copies: two packs now hold v0 and v1 (a crash leftover).
    odb.repack_with_bases(0, false, &HashMap::new())
        .await
        .unwrap();
    let v2 = odb.write(ObjectType::Blob, &version(2)).await.unwrap();
    odb.repack_with_bases(0, false, &HashMap::new())
        .await
        .unwrap();
    assert_eq!(pack_keys(&storage).await.len(), 2);
    let all = [oids[0], oids[1], v2];
    let stats = odb
        .repack_with_bases(0, true, &chain_map(&all))
        .await
        .unwrap();
    assert_eq!(stats.objects_packed, 3, "each oid is written once");
    let keys = pack_keys(&storage).await;
    assert_eq!(keys.len(), 1, "both old packs deleted");
    let held = pack_oids(&storage, &keys[0]).await;
    assert_eq!(held.len(), 3, "each oid exactly once");
    assert_reads_back(&storage, &all).await;
}

#[tokio::test]
async fn rewrite_stale_locator_other_process() {
    let storage = Arc::new(MockBackend::new());
    let a = new_odb(&storage);
    let (oids, _) = old_pack_then_loose(&storage, &a, false).await;
    // B indexes the old pack, then A rewrites it away.
    let b = new_odb(&storage);
    assert_eq!(b.read(&oids[0]).await.unwrap(), version(0));
    a.repack_with_bases(0, true, &chain_map(&oids))
        .await
        .unwrap();
    b.clear_cache().await;
    for (i, oid) in oids.iter().enumerate() {
        assert_eq!(b.read(oid).await.unwrap(), version(i), "version {i}");
    }
}

#[tokio::test]
async fn rewrite_leaves_chunked_files_alone() {
    // A chunked file is a manifest plus chunks, never a bare whole object, so
    // it is neither a ZP target nor a ZP base and is never reassembled into a
    // pack (hook 2 territory).
    use mediagit_versioning::ChunkStrategy;
    let storage = Arc::new(MockBackend::new());
    let mk = || {
        ObjectDatabase::with_optimizations(
            storage.clone(),
            100,
            Some(ChunkStrategy::Fixed { size: 64 * 1024 }),
            false,
            0,
        )
    };
    let odb = mk();
    let mut oids = Vec::new();
    let mut bodies = Vec::new();
    for i in 0..3 {
        // Over the 1 MiB chunking threshold.
        let mut body = xorshift(1, 1_200_000);
        body[i * 1000..i * 1000 + 64].fill(i as u8 + 1);
        oids.push(
            odb.write_chunked(ObjectType::Blob, &body, "big.bin")
                .await
                .unwrap(),
        );
        bodies.push(body);
    }
    assert!(
        odb.is_chunked(&oids[0]).await.unwrap(),
        "fixture must be chunked"
    );
    let stats = odb
        .repack_with_bases(0, true, &chain_map(&oids))
        .await
        .unwrap();
    assert_eq!(stats.delta_objects, 0);
    assert_eq!(zp_entries(&storage).await, 0);
    for key in storage.list_objects("packs/").await.unwrap() {
        if key.ends_with(".jsonl") {
            continue; // chunk-pack index sidecar, not a pack
        }
        let held = PackReader::new(storage.get(&key).await.unwrap())
            .unwrap()
            .list_objects();
        assert!(
            oids.iter().all(|o| !held.contains(o)),
            "{key} holds a reassembled chunked file"
        );
    }
    let fresh = mk();
    for (oid, body) in oids.iter().zip(&bodies) {
        assert_eq!(&fresh.read(oid).await.unwrap(), body);
    }
}

#[tokio::test]
async fn rewrite_skips_packs_with_nothing_to_gain() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(&storage);
    let (oids, _) = old_pack_then_loose(&storage, &odb, true).await;
    let map = chain_map(&oids);
    let first = odb.repack_with_bases(0, true, &map).await.unwrap();
    let packs_after_first = pack_keys(&storage).await;
    assert_eq!(packs_after_first.len(), 1);
    let bytes_after_first = storage.get(&packs_after_first[0]).await.unwrap();

    // A loose object that cannot gain: the old pack is not rewritten.
    let idle_obj = odb
        .write(ObjectType::Blob, &xorshift(4, 10_000))
        .await
        .unwrap();
    let idle = odb.repack_with_bases(0, true, &map).await.unwrap();
    assert!(pack_keys(&storage).await.contains(&packs_after_first[0]));
    assert_eq!(idle.carried_objects, 0);
    assert_eq!(
        new_odb(&storage).read(&idle_obj).await.unwrap(),
        xorshift(4, 10_000)
    );

    // Nothing loose at all: nothing is read or written.
    let before = pack_keys(&storage).await;
    let nothing = odb.repack_with_bases(0, true, &map).await.unwrap();
    assert_eq!(pack_keys(&storage).await, before);
    assert_eq!(nothing.packs_rewritten, 0);

    // Something new that is unrelated to the old versions: the old pack has
    // nothing to gain, so it is left byte for byte as it was.
    let extra = odb
        .write(ObjectType::Blob, &xorshift(5, 10_000))
        .await
        .unwrap();
    let third = odb.repack_with_bases(0, true, &map).await.unwrap();
    let keys = pack_keys(&storage).await;
    assert!(
        keys.contains(&packs_after_first[0]),
        "old pack was rewritten for nothing"
    );
    assert_eq!(keys.len(), 3, "one new pack per run beside the old one");
    assert_eq!(
        storage.get(&packs_after_first[0]).await.unwrap(),
        bytes_after_first
    );
    assert_eq!(
        new_odb(&storage).read(&extra).await.unwrap(),
        xorshift(5, 10_000)
    );
    assert_reads_back(&storage, &oids).await;
    assert_eq!(first.packs_rewritten, 1);
    assert_eq!(idle.packs_rewritten, 0);
    assert_eq!(third.packs_rewritten, 0);
    assert_eq!(third.carried_objects, 0);
}

/// Ranged reads of one pack key fail, so its index cannot be read.
#[derive(Debug)]
struct FailRangeOn {
    inner: Arc<MockBackend>,
    key: String,
}

#[async_trait::async_trait]
impl StorageBackend for FailRangeOn {
    async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
        self.inner.get(key).await
    }
    async fn get_range(&self, key: &str, offset: u64, len: u64) -> anyhow::Result<Vec<u8>> {
        if key == self.key {
            anyhow::bail!("injected: range read of {key} fails");
        }
        self.inner.get_range(key, offset, len).await
    }
    async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
        self.inner.put(key, data).await
    }
    async fn exists(&self, key: &str) -> anyhow::Result<bool> {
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

#[tokio::test]
async fn rewrite_leaves_pack_with_unreadable_index_alone() {
    let storage = Arc::new(MockBackend::new());
    let (oids, old_key) = old_pack_then_loose(&storage, &new_odb(&storage), false).await;
    let old_bytes = storage.get(&old_key).await.unwrap();
    let wrapped: Arc<dyn StorageBackend> = Arc::new(FailRangeOn {
        inner: storage.clone(),
        key: old_key.clone(),
    });
    let odb = ObjectDatabase::with_smart_compression(wrapped, 100);
    let stats = odb
        .repack_with_bases(0, true, &chain_map(&oids))
        .await
        .unwrap();
    // v1 (the base of nothing here) and v0 live in the unreadable pack, so v2
    // has no base in the new pack: it stays full, and the old pack stays.
    assert_eq!(stats.delta_objects, 0);
    assert_eq!(stats.packs_rewritten, 0);
    assert_eq!(storage.get(&old_key).await.unwrap(), old_bytes);
    assert_reads_back_keeping_old(&storage, &oids).await;
}

/// `assert_reads_back` without the loose check (v0 and v1 were never loose here).
async fn assert_reads_back_keeping_old(storage: &Arc<MockBackend>, oids: &[Oid]) {
    let fresh = new_odb(storage);
    for (i, oid) in oids.iter().enumerate() {
        assert_eq!(fresh.read(oid).await.unwrap(), version(i), "version {i}");
    }
}

#[tokio::test]
async fn rewrite_reencodes_a_constant_number_per_run() {
    // Repack after every commit. Keyframes sit at fixed places along the
    // chain (every 10th version counted from the oldest), so existing entries
    // never change form: each run re-encodes at most the old tip. Everything
    // else is copied as it is, and reads stay within the depth cap.
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(&storage);
    let mut oids = Vec::new();
    let mut counts = Vec::new();
    for i in 0..25 {
        oids.push(odb.write(ObjectType::Blob, &version(i)).await.unwrap());
        let s = odb
            .repack_with_bases(0, true, &chain_map(&oids))
            .await
            .unwrap();
        counts.push(s.reencoded);
    }
    assert_eq!(counts[0], 0, "first run: nothing in an old pack");
    assert!(
        counts.iter().all(|c| *c <= 2),
        "re-encodes per run grew with history: {counts:?}"
    );
    // About one full copy per 10 versions, plus the tip.
    let full = 25 - zp_entries(&storage).await;
    assert!(full <= 25usize.div_ceil(10) + 1, "{full} full entries");
    // Every version reads back, within the chain-depth cap of the reader.
    assert_reads_back(&storage, &oids).await;
}
