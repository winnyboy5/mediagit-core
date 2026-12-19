// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! #114: refusing a decompression bomb costs memory in line with the cap, not
//! with the bomb. A 512 MiB zstd bomb against a 1 MiB cap must stay within a
//! few MiB. Lives here because takewhale-compression forbids unsafe code and a
//! counting allocator needs it. Counting allocator, so one test per file.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use takewhale_compression::{CompressionError, SmartCompressor};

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
fn refusing_a_bomb_costs_about_the_cap() {
    // Built from a reader, so making the bomb never holds 512 MiB either.
    let bomb = zstd::stream::encode_all(std::io::repeat(0).take(512 * MIB as u64), 3).unwrap();
    let sc = SmartCompressor::new();

    let base = CUR.load(Relaxed);
    PEAK.store(base, Relaxed);
    let r = sc.decompress_bounded(&bomb, MIB);
    let peak = PEAK.load(Relaxed) - base;

    assert!(
        matches!(r, Err(CompressionError::OutputTooLarge(l)) if l == MIB),
        "{r:?}"
    );
    assert!(
        peak < 4 * MIB,
        "refusing a 512 MiB bomb at a 1 MiB cap peaked at {} MiB",
        peak / MIB
    );
}
