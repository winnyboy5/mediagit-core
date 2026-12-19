// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! #114 review: an ENCRYPTED bomb through the bounded streaming decoder (the
//! one background pack verification uses) must also cost about the cap, not
//! the bomb. Lives here because takewhale-compression forbids unsafe code and a
//! counting allocator needs it. Counting allocator, so one test per file.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use takewhale_compression::{EncryptionKey, SmartCompressor};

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

const MIB: usize = 1024 * 1024;

#[test]
fn a_sealed_bomb_through_bounded_streaming_costs_about_the_cap() {
    let bomb = zstd::stream::encode_all(std::io::repeat(0).take(256 * MIB as u64), 3).unwrap();
    let sc = SmartCompressor::new().with_key(EncryptionKey::from_bytes(vec![9u8; 32]).unwrap());
    let sealed = sc.seal_bytes(bomb).unwrap();

    let base = CUR.load(Relaxed);
    PEAK.store(base, Relaxed);
    let r = sc.decompress_streaming_bounded(&sealed[..], std::io::sink(), MIB);
    let peak = PEAK.load(Relaxed) - base;

    assert!(r.is_err(), "a 256 MiB bomb must not pass a 1 MiB cap");
    assert!(
        peak < 4 * MIB + 2 * sealed.len(),
        "a sealed 256 MiB bomb at a 1 MiB cap peaked at {} MiB",
        peak / MIB
    );
}
