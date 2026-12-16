// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! A second `ObjectDatabase` on the same store (gc keeps one for its scan and
//! one for the repack) holds a pack locator that goes stale when the repack
//! rewrite deletes a pack. Its next packed read must neither log a failed
//! read nor lose a byte.

use std::collections::HashMap;
use std::io::Write;
use std::sync::{Arc, Mutex};
use takewhale_storage::StorageBackend;
use takewhale_storage::mock::MockBackend;
use takewhale_versioning::{ObjectDatabase, ObjectType, Oid};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);
impl Write for Capture {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Capture {
        self.clone()
    }
}

fn version(i: usize) -> Vec<u8> {
    let mut x: u64 = 1;
    let mut v: Vec<u8> = (0..300 * 1024)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect();
    v[i * 1000..i * 1000 + 64].fill(i as u8 + 1);
    v
}

fn odb(storage: &Arc<MockBackend>) -> ObjectDatabase {
    ObjectDatabase::with_smart_compression(storage.clone(), 100)
}

#[tokio::test]
async fn read_after_another_instance_rewrote_packs_logs_no_failed_read() {
    let storage = Arc::new(MockBackend::new());
    let a = odb(&storage);
    let mut oids: Vec<Oid> = Vec::new();
    for i in 0..3 {
        oids.push(a.write(ObjectType::Blob, &version(i)).await.unwrap());
    }
    let map: HashMap<Oid, Oid> = oids.windows(2).map(|w| (w[0], w[1])).collect();
    a.repack_with_bases(0, true, &map, &std::collections::HashSet::new())
        .await
        .unwrap();
    // A's locator now knows the first pack.
    assert_eq!(a.read(&oids[0]).await.unwrap(), version(0));
    let old_packs = storage.list_objects("packs/").await.unwrap();
    assert!(!old_packs.is_empty());

    // Another instance adds a newer version and rewrites the packs.
    let b = odb(&storage);
    oids.push(b.write(ObjectType::Blob, &version(3)).await.unwrap());
    let map: HashMap<Oid, Oid> = oids.windows(2).map(|w| (w[0], w[1])).collect();
    b.repack_with_bases(0, true, &map, &std::collections::HashSet::new())
        .await
        .unwrap();
    let new_packs = storage.list_objects("packs/").await.unwrap();
    assert!(
        old_packs.iter().any(|k| !new_packs.contains(k)),
        "fixture: the rewrite must delete an old pack"
    );

    let cap = Capture::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(cap.clone())
        .with_ansi(false)
        .finish();
    let _g = tracing::subscriber::set_default(sub);
    for (i, oid) in oids.iter().enumerate() {
        a.invalidate_cache(oid).await;
        let got = a.read(oid).await.unwrap();
        assert_eq!(Oid::hash(&got), *oid, "version {i} byte-exact");
        assert_eq!(got, version(i));
    }
    let log = String::from_utf8_lossy(&cap.0.lock().unwrap()).to_string();
    assert!(!log.contains("Packed entry read failed"), "log: {log}");
}

#[tokio::test]
async fn a_pack_that_is_really_gone_still_warns_and_errors() {
    let storage = Arc::new(MockBackend::new());
    let a = odb(&storage);
    let oid = a.write(ObjectType::Blob, &version(0)).await.unwrap();
    a.repack_with_bases(0, true, &HashMap::new(), &std::collections::HashSet::new())
        .await
        .unwrap();
    assert_eq!(a.read(&oid).await.unwrap(), version(0)); // locator loaded
    a.invalidate_cache(&oid).await;
    for key in storage.list_objects("packs/").await.unwrap() {
        storage.delete(&key).await.unwrap(); // no replacement
    }

    let cap = Capture::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(cap.clone())
        .with_ansi(false)
        .finish();
    let _g = tracing::subscriber::set_default(sub);
    assert!(a.read(&oid).await.is_err());
    let log = String::from_utf8_lossy(&cap.0.lock().unwrap()).to_string();
    assert!(log.contains("Packed entry read failed"), "log: {log}");
}
