// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! #122: `gc --repack` peak heap does not grow with the pack. A 48 MiB pack
//! is built and stored on a local store with a few objects' worth of heap
//! (counting allocator; one test per file: the allocator is process wide).
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use takewhale_versioning::{ObjectDatabase, ObjectType};

struct Counting;
static CUR: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            let now = CUR.fetch_add(l.size(), Relaxed) + l.size();
            PEAK.fetch_max(now, Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        CUR.fetch_sub(l.size(), Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, new) };
        if !q.is_null() {
            let now = if new >= l.size() {
                CUR.fetch_add(new - l.size(), Relaxed) + (new - l.size())
            } else {
                CUR.fetch_sub(l.size() - new, Relaxed) - (l.size() - new)
            };
            PEAK.fetch_max(now, Relaxed);
        }
        q
    }
}

#[global_allocator]
static A: Counting = Counting;

/// One object: 1 MiB of incompressible bytes.
const OBJ: usize = 1024 * 1024;
/// Objects packed: the pack is ~48 MiB.
const COUNT: usize = 48;

fn object(i: usize) -> Vec<u8> {
    let mut x: u64 = 0x2545_F491_4F6C_DD1D ^ (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (0..OBJ)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// Write COUNT loose objects, then repack them with a fresh database and
/// return (objects packed, pack bytes, peak extra heap during the repack).
async fn repack_peak(storage: Arc<dyn takewhale_storage::StorageBackend>) -> (usize, u64, usize) {
    {
        let writer = ObjectDatabase::new(storage.clone(), 100);
        for i in 0..COUNT {
            writer.write(ObjectType::Blob, &object(i)).await.unwrap();
        }
    }
    let odb = ObjectDatabase::new(storage, 100);
    let before = CUR.load(Relaxed);
    PEAK.store(before, Relaxed);
    // one_pass keeps the (bounded, 512 MiB) object cache out of the figure,
    // so what is left is the pack build and store.
    let stats = ObjectDatabase::one_pass(odb.repack(0, true)).await.unwrap();
    let peak = PEAK.load(Relaxed) - before;
    eprintln!(
        "REPACK pack={} MiB peak_extra={:.1} MiB",
        stats.pack_size / OBJ as u64,
        peak as f64 / OBJ as f64
    );
    (stats.objects_packed, stats.pack_size, peak)
}

#[tokio::test(flavor = "multi_thread")]
async fn repack_peak_heap_is_flat_in_pack_size_on_local_store() {
    let dir = tempfile::TempDir::new().unwrap();
    let storage = Arc::new(
        takewhale_storage::LocalBackend::new(dir.path())
            .await
            .unwrap(),
    );
    let (packed, pack_size, peak) = repack_peak(storage).await;
    assert_eq!(packed, COUNT);
    assert!(pack_size >= (COUNT * OBJ) as u64, "pack {pack_size}");
    // A handful of objects (read, compress, write buffers), not the pack.
    assert!(
        peak < 12 * OBJ,
        "repack peak {:.1} MiB for a {} MiB pack",
        peak as f64 / OBJ as f64,
        pack_size / OBJ as u64
    );
}
