// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Reading an old version out of a packed ZP chain holds the base and the
//! output, not extra copies of the compressed entry (peak heap, measured with
//! a counting allocator). One test only: the allocator is process wide.

#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use takewhale_storage::mock::MockBackend;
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

const P: usize = 2 * 1024 * 1024;

fn version(i: usize) -> Vec<u8> {
    let mut x: u64 = 0x2545_F491_4F6C_DD1D;
    let mut v: Vec<u8> = (0..P)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect();
    v[i * 4096..i * 4096 + 64].fill(i as u8 + 1);
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn old_version_read_holds_base_and_output_only() {
    let storage = Arc::new(MockBackend::new());
    let odb = ObjectDatabase::with_smart_compression(storage.clone(), 100);
    let mut oids = Vec::new();
    for i in 0..4 {
        oids.push(odb.write(ObjectType::Blob, &version(i)).await.unwrap());
    }
    let map: HashMap<_, _> = oids.windows(2).map(|w| (w[0], w[1])).collect();
    odb.repack_with_bases(0, true, &map, &std::collections::HashSet::new())
        .await
        .unwrap();
    drop(odb);

    // Fresh database: no object cache, no locator.
    let fresh = ObjectDatabase::with_smart_compression(storage.clone(), 100);
    let expect = version(0);
    let before = CUR.load(Relaxed);
    PEAK.store(before, Relaxed);
    let got = fresh.read(&oids[0]).await.unwrap();
    let peak = PEAK.load(Relaxed) - before;
    assert_eq!(got, expect);
    eprintln!("PEAK_EXTRA {} x P", peak as f64 / P as f64);
    // Base + output = 2 x P (it was 4 x P with a cloned and a copied entry).
    assert!(peak <= 2 * P + P / 4, "peak {} x P", peak as f64 / P as f64);
}
