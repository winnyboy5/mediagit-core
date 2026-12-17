// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Hook 2 T2: one chunked version is stored as a ZP prefix difference
//! (`store_chunked_as_prefix_delta`). Every test restores every version from a
//! fresh ODB and checks BLAKE3 == oid, and fsck must stay clean.

use async_trait::async_trait;
use std::sync::Arc;
use std::sync::Mutex;
use takewhale_storage::StorageBackend;
use takewhale_storage::mock::MockBackend;
use takewhale_versioning::{
    ChunkStrategy, FsckChecker, FsckOptions, ObjectDatabase, ObjectType, Oid,
};

const SIZE: usize = 2 * 1024 * 1024;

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

/// Version `i`: a shared random body with a distinct edit.
fn version(i: usize) -> Vec<u8> {
    let mut v = xorshift(1, SIZE);
    v[i * 1000..i * 1000 + 64].fill(i as u8 + 1);
    v
}

fn new_odb(storage: Arc<dyn StorageBackend>) -> ObjectDatabase {
    ObjectDatabase::with_optimizations(
        storage,
        100,
        Some(ChunkStrategy::Fixed { size: 256 * 1024 }),
        false,
        0,
    )
}

/// Write versions `0..n` as chunked blobs.
async fn write_versions(odb: &ObjectDatabase, n: usize) -> Vec<Oid> {
    let mut oids = Vec::new();
    for i in 0..n {
        let oid = odb
            .write_chunked(ObjectType::Blob, &version(i), "f.bin")
            .await
            .unwrap();
        assert!(odb.is_chunked(&oid).await.unwrap(), "fixture: manifest {i}");
        oids.push(oid);
    }
    oids
}

/// Every version restores from a fresh ODB, byte-exact, BLAKE3 == oid.
async fn assert_all_read_back(inner: &Arc<MockBackend>, oids: &[Oid]) {
    let fresh = new_odb(inner.clone());
    for (i, oid) in oids.iter().enumerate() {
        let data = fresh
            .read(oid)
            .await
            .unwrap_or_else(|e| panic!("v{i}: {e:#}"));
        assert_eq!(Oid::hash(&data), *oid, "v{i}: BLAKE3 != oid");
        assert_eq!(data, version(i), "v{i}: bytes");
    }
}

async fn assert_fsck_clean(inner: &Arc<MockBackend>, what: &str) {
    for options in [FsckOptions::full(), FsckOptions::default()] {
        let report = FsckChecker::new(inner.clone())
            .check(options)
            .await
            .unwrap();
        assert!(!report.has_errors(), "{what}: fsck: {:?}", report.issues);
    }
}

async fn keys(storage: &Arc<MockBackend>) -> Vec<String> {
    let mut k = storage.list_objects("").await.unwrap();
    k.extend(storage.list_objects("deltas/").await.unwrap());
    k.extend(storage.list_objects("manifests/").await.unwrap());
    k.sort();
    k
}

#[tokio::test]
async fn convert_reads_back() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(storage.clone());
    let oids = write_versions(&odb, 2).await;

    let n = odb
        .store_chunked_as_prefix_delta(&oids[0], &oids[1], 1, u64::MAX)
        .await
        .unwrap()
        .expect("converted");
    assert!(
        n > 0 && (n as usize) < SIZE / 10,
        "tiny difference, got {n}"
    );
    assert!(!odb.is_chunked(&oids[0]).await.unwrap(), "manifest dropped");
    assert!(odb.is_large_blob(&oids[0]).await.unwrap(), "sized meta");
    let meta = storage
        .get(&format!("deltas/{}.meta", oids[0].to_hex()))
        .await
        .unwrap();
    let meta = String::from_utf8(meta).unwrap();
    assert!(meta.contains(":depth:1"), "{meta}");
    assert!(meta.contains(&format!(":size:{SIZE}")), "{meta}");
    assert_all_read_back(&storage, &oids).await;
    assert_fsck_clean(&storage, "after convert").await;
    // A second call has nothing to convert.
    assert!(
        odb.store_chunked_as_prefix_delta(&oids[0], &oids[1], 1, u64::MAX)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn convert_gate_fails_writes_nothing() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(storage.clone());
    let oids = write_versions(&odb, 2).await;
    let before = keys(&storage).await;
    let r = odb
        .store_chunked_as_prefix_delta(&oids[0], &oids[1], 1, 1)
        .await
        .unwrap();
    assert!(r.is_none());
    assert_eq!(keys(&storage).await, before, "nothing written");
    assert_all_read_back(&storage, &oids).await;
}

#[tokio::test]
async fn convert_over_cap_skipped() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(storage.clone());
    let oids = write_versions(&odb, 2).await;
    let before = keys(&storage).await;
    let r = odb
        .store_chunked_as_prefix_delta(&oids[0], &oids[1], 5, u64::MAX)
        .await
        .unwrap();
    assert!(r.is_none(), "depth 5 is over the cap of 4");
    assert_eq!(keys(&storage).await, before, "nothing written");
    // The depth must be the base's depth plus one: a whole base is depth 0.
    let r = odb
        .store_chunked_as_prefix_delta(&oids[0], &oids[1], 4, u64::MAX)
        .await
        .unwrap();
    assert!(
        r.is_none(),
        "depth 4 over a whole base is not base depth + 1"
    );
    assert_eq!(keys(&storage).await, before, "nothing written");
}

#[tokio::test]
async fn convert_chain_of_four_reads_back() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(storage.clone());
    let oids = write_versions(&odb, 5).await;
    // Newest first: v4 stays chunked; v3 on v4 (depth 1), v2 on v3 (2), ...
    for i in (0..4).rev() {
        let depth = (4 - i) as u8;
        odb.store_chunked_as_prefix_delta(&oids[i], &oids[i + 1], depth, u64::MAX)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("v{i} converted"));
    }
    assert_all_read_back(&storage, &oids).await;
    assert_fsck_clean(&storage, "chain of four").await;
    // One more hop is over the cap.
    let extra = odb
        .write_chunked(ObjectType::Blob, &version(5), "f.bin")
        .await
        .unwrap();
    assert!(
        odb.store_chunked_as_prefix_delta(&extra, &oids[0], 5, u64::MAX)
            .await
            .unwrap()
            .is_none()
    );
}

/// A keyed repo seals the payload like any other delta it writes.
#[tokio::test]
async fn convert_keyed_repo_sealed() {
    use takewhale_compression::EncryptionKey;
    let key = || EncryptionKey::from_bytes(vec![0xa7; 32]).unwrap();
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(storage.clone()).with_at_rest_key(Some(key()));
    let oids = write_versions(&odb, 2).await;
    odb.store_chunked_as_prefix_delta(&oids[0], &oids[1], 1, u64::MAX)
        .await
        .unwrap()
        .expect("converted");
    let payload = storage
        .get(&format!("deltas/{}", oids[0].to_hex()))
        .await
        .unwrap();
    assert!(
        takewhale_security::envelope::is_sealed(&payload),
        "the delta payload of a keyed repo must be sealed"
    );
    let fresh = new_odb(storage.clone()).with_at_rest_key(Some(key()));
    for (i, oid) in oids.iter().enumerate() {
        let data = fresh.read(oid).await.unwrap();
        assert_eq!(Oid::hash(&data), *oid, "v{i}");
        assert_eq!(data, version(i));
    }
}

// ---- failure injection --------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
enum Op {
    Put,
    Get,
    Delete,
}

enum Fault {
    /// The process dies at this operation on this key: it fails, and every
    /// later write or delete fails too (nothing ran after the crash).
    Crash(Op, String),
    /// The first read of this key returns bytes with one flipped.
    CorruptRead(String),
}

type Gate = (String, Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);

struct Flaky {
    inner: Arc<MockBackend>,
    fault: Mutex<Option<Fault>>,
    dead: Mutex<bool>,
    /// The first `get` of a key with this prefix tells `reached`, then waits for `go`.
    gate: Mutex<Option<Gate>>,
}

impl Flaky {
    fn new(inner: Arc<MockBackend>, fault: Fault) -> Arc<Self> {
        Arc::new(Self {
            inner,
            fault: Mutex::new(Some(fault)),
            dead: Mutex::new(false),
            gate: Mutex::new(None),
        })
    }

    fn gated(
        inner: Arc<MockBackend>,
        prefix: &str,
        reached: Arc<tokio::sync::Notify>,
        go: Arc<tokio::sync::Notify>,
    ) -> Arc<Self> {
        let f = Self::new(inner, Fault::CorruptRead(String::new()));
        *f.fault.lock().unwrap() = None;
        *f.gate.lock().unwrap() = Some((prefix.to_string(), reached, go));
        f
    }

    fn crash_check(&self, op: Op, key: &str) -> anyhow::Result<()> {
        let hit = matches!(&*self.fault.lock().unwrap(),
            Some(Fault::Crash(fop, fkey)) if *fop == op && fkey == key);
        let mut dead = self.dead.lock().unwrap();
        if hit {
            *dead = true;
        }
        if hit || (*dead && op != Op::Get) {
            anyhow::bail!("injected crash at {op:?} {key}");
        }
        Ok(())
    }
}

#[async_trait]
impl StorageBackend for Flaky {
    async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
        self.crash_check(Op::Get, key)?;
        let gate = {
            let mut g = self.gate.lock().unwrap();
            if matches!(&*g, Some((p, ..)) if key.starts_with(p.as_str())) {
                g.take()
            } else {
                None
            }
        };
        if let Some((_, reached, go)) = gate {
            reached.notify_one();
            go.notified().await;
        }
        let mut data = self.inner.get(key).await?;
        let mut fault = self.fault.lock().unwrap();
        if let Some(Fault::CorruptRead(k)) = &*fault
            && k == key
        {
            let mid = data.len() / 2;
            data[mid] ^= 0xFF;
            *fault = None;
        }
        Ok(data)
    }
    async fn get_range(&self, key: &str, offset: u64, len: u64) -> anyhow::Result<Vec<u8>> {
        self.inner.get_range(key, offset, len).await
    }
    async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
        self.crash_check(Op::Put, key)?;
        self.inner.put(key, data).await
    }
    async fn exists(&self, key: &str) -> anyhow::Result<bool> {
        self.inner.exists(key).await
    }
    async fn delete(&self, key: &str) -> anyhow::Result<()> {
        self.crash_check(Op::Delete, key)?;
        self.inner.delete(key).await
    }
    async fn list_objects(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
        self.inner.list_objects(prefix).await
    }
    async fn head(&self, key: &str) -> anyhow::Result<Option<u64>> {
        self.inner.head(key).await
    }
}

impl std::fmt::Debug for Flaky {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Flaky")
    }
}

#[tokio::test]
async fn convert_readback_failure_rolls_back() {
    let inner = Arc::new(MockBackend::new());
    let setup = new_odb(inner.clone());
    let oids = write_versions(&setup, 2).await;
    let key = format!("deltas/{}", oids[0].to_hex());
    let flaky = Flaky::new(inner.clone(), Fault::CorruptRead(key));
    let odb = new_odb(flaky);
    let err = odb
        .store_chunked_as_prefix_delta(&oids[0], &oids[1], 1, u64::MAX)
        .await
        .expect_err("a read-back that does not match must fail");
    assert!(!format!("{err:#}").is_empty());
    assert!(
        inner.list_objects("deltas/").await.unwrap().is_empty(),
        "delta and meta rolled back"
    );
    assert!(odb.is_chunked(&oids[0]).await.unwrap(), "manifest kept");
    assert_all_read_back(&inner, &oids).await;
    assert_fsck_clean(&inner, "after rollback").await;
}

/// Stop the process after each step in turn: after the delta put (the meta put
/// fails), at the read-back, and at the manifest delete. Rollback cannot run
/// (the process is dead), so the half-written pair stays. A fresh ODB must read
/// every version byte-exact and fsck must report no error.
#[tokio::test]
async fn convert_crash_points_all_readable() {
    for point in ["meta put", "read-back", "manifest delete"] {
        let inner = Arc::new(MockBackend::new());
        let setup = new_odb(inner.clone());
        let oids = write_versions(&setup, 3).await;
        let hex = oids[1].to_hex();
        let fault = match point {
            "meta put" => Fault::Crash(Op::Put, format!("deltas/{hex}.meta")),
            "read-back" => Fault::Crash(Op::Get, format!("deltas/{hex}")),
            _ => Fault::Crash(Op::Delete, format!("manifests/{hex}")),
        };
        let odb = new_odb(Flaky::new(inner.clone(), fault));
        let r = odb
            .store_chunked_as_prefix_delta(&oids[1], &oids[2], 1, u64::MAX)
            .await;
        assert!(r.is_err(), "{point}: the crash must surface as an error");
        assert_all_read_back(&inner, &oids).await;
        assert_fsck_clean(&inner, point).await;
        // The next attempt on a healthy store finishes the job.
        let healthy = new_odb(inner.clone());
        healthy
            .store_chunked_as_prefix_delta(&oids[1], &oids[2], 1, u64::MAX)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("{point}: retry converts"));
        assert_all_read_back(&inner, &oids).await;
        assert_fsck_clean(&inner, &format!("{point}, after retry")).await;
    }
}

/// v3 keeps its manifest next to a corrupt `deltas/<v3>` + meta (an aborted
/// convert). v2 is converted on base v3: reading v2 takes v3 from the manifest.
#[tokio::test]
async fn converted_version_over_base_with_stale_delta() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(storage.clone());
    let oids = write_versions(&odb, 4).await;
    let (v2, v3) = (oids[2], oids[3]);
    storage
        .put(&format!("deltas/{}", v3.to_hex()), b"corrupt payload")
        .await
        .unwrap();
    storage
        .put(
            &format!("deltas/{}.meta", v3.to_hex()),
            format!("base:{}:depth:1:size:{SIZE}", oids[0].to_hex()).as_bytes(),
        )
        .await
        .unwrap();
    odb.store_chunked_as_prefix_delta(&v2, &v3, 1, u64::MAX)
        .await
        .unwrap()
        .expect("v2 converted");
    assert_all_read_back(&storage, &oids).await;
}

#[tokio::test]
async fn leftover_delta_is_reverified() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(storage.clone());
    let oids = write_versions(&odb, 3).await;
    let v1 = oids[1];
    storage
        .put(&format!("deltas/{}", v1.to_hex()), b"corrupt payload")
        .await
        .unwrap();
    storage
        .put(
            &format!("deltas/{}.meta", v1.to_hex()),
            format!("base:{}:depth:1:size:{SIZE}", oids[2].to_hex()).as_bytes(),
        )
        .await
        .unwrap();
    odb.store_chunked_as_prefix_delta(&v1, &oids[2], 1, u64::MAX)
        .await
        .unwrap()
        .expect("re-encoded over the corrupt leftover");
    odb.verify_blob_delta(&v1).await.unwrap();
    assert!(!odb.is_chunked(&v1).await.unwrap());
    assert_all_read_back(&storage, &oids).await;
    assert_fsck_clean(&storage, "after leftover replaced").await;
}

/// An fsck that runs while a convert is writing sees either order of a
/// half-written pair; neither is an error while the manifest still stands.
#[tokio::test]
async fn fsck_tolerates_half_written_convert() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(storage.clone());
    let oids = write_versions(&odb, 2).await;
    odb.store_chunked_as_prefix_delta(&oids[0], &oids[1], 1, u64::MAX)
        .await
        .unwrap()
        .unwrap();
    let hex = oids[0].to_hex();
    let payload = storage.get(&format!("deltas/{hex}")).await.unwrap();
    let meta = storage.get(&format!("deltas/{hex}.meta")).await.unwrap();
    for (name, keep_payload, keep_meta) in
        [("payload only", true, false), ("meta only", false, true)]
    {
        let s = Arc::new(MockBackend::new());
        let o = new_odb(s.clone());
        write_versions(&o, 2).await;
        if keep_payload {
            s.put(&format!("deltas/{hex}"), &payload).await.unwrap();
        }
        if keep_meta {
            s.put(&format!("deltas/{hex}.meta"), &meta).await.unwrap();
        }
        assert_fsck_clean(&s, name).await;
    }

    // With the manifest gone, a payload without a meta is real damage.
    let s = Arc::new(MockBackend::new());
    let o = new_odb(s.clone());
    write_versions(&o, 2).await;
    s.put(&format!("deltas/{hex}"), &payload).await.unwrap();
    s.delete(&format!("manifests/{hex}")).await.unwrap();
    let report = FsckChecker::new(s.clone())
        .check(FsckOptions::full())
        .await
        .unwrap();
    assert!(
        report.has_errors(),
        "no manifest, no meta: {:?}",
        report.issues
    );
}

/// Converter B passes its manifest check, converter A finishes the same oid,
/// then B goes on. B must leave A's valid pair alone.
#[tokio::test]
async fn second_converter_leaves_a_finished_pair_alone() {
    let inner = Arc::new(MockBackend::new());
    let setup = new_odb(inner.clone());
    let oids = write_versions(&setup, 2).await;
    let (reached, go) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let b_odb = new_odb(Flaky::gated(
        inner.clone(),
        "chunks/",
        reached.clone(),
        go.clone(),
    ));
    let (o0, o1) = (oids[0], oids[1]);
    let b = tokio::spawn(async move {
        b_odb
            .store_chunked_as_prefix_delta(&o0, &o1, 1, u64::MAX)
            .await
    });
    reached.notified().await; // B has read the manifest and is reading chunks
    let a = new_odb(inner.clone())
        .store_chunked_as_prefix_delta(&oids[0], &oids[1], 1, u64::MAX)
        .await
        .unwrap();
    assert!(a.is_some(), "A converts");
    let pair = inner.list_objects("deltas/").await.unwrap();
    go.notify_one();
    let b = b.await.unwrap().unwrap();
    assert!(b.is_none(), "B finds the manifest gone and stops");
    assert_eq!(inner.list_objects("deltas/").await.unwrap(), pair);
    assert_all_read_back(&inner, &oids).await;
    assert_fsck_clean(&inner, "after interleave").await;
}

/// #154 review: `read_unless_large` must answer `None` for a sized
/// difference even when a whole copy sits in the memory cache, so a filtered
/// pack does not depend on what the server happened to read earlier. A small
/// cached object is still served from the cache.
#[tokio::test]
async fn read_unless_large_ignores_a_cached_copy_of_a_large_blob() {
    let storage = Arc::new(MockBackend::new());
    let odb = new_odb(storage.clone());
    let oids = write_versions(&odb, 2).await;
    odb.store_chunked_as_prefix_delta(&oids[0], &oids[1], 1, u64::MAX)
        .await
        .unwrap()
        .expect("converted");

    // A whole read puts the 2 MiB version in the cache (limit 10 MiB).
    assert_eq!(odb.read(&oids[0]).await.unwrap(), version(0));
    assert!(
        odb.read_unless_large(&oids[0]).await.unwrap().is_none(),
        "a cached sized difference is still large"
    );

    let small = odb.write(ObjectType::Blob, b"small").await.unwrap();
    assert_eq!(odb.read(&small).await.unwrap(), b"small");
    assert_eq!(
        odb.read_unless_large(&small).await.unwrap().as_deref(),
        Some(&b"small"[..])
    );
}
