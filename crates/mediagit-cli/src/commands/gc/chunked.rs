// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! `gc --repack`, large files (Hook 2): an old version of a chunked file is
//! stored as a ZP difference from its next newer version
//! (`ObjectDatabase::store_chunked_as_prefix_delta`) when that is smaller than
//! the chunks only it uses. The manifest goes; the sweep (Step 5) frees the
//! chunks, under its grace period and `chunks.lock`.
//!
//! Newest first, so a base is already converted when its older neighbour is
//! looked at. Only versions on every configured remote are touched (a
//! converted version cannot be pushed as it is). The refusals that cannot
//! change on their own are kept in `.mediagit/gc/zp-kept` so a later run does
//! not encode them again.

use super::{GarbageCollector, GcOptions, GcStats};
use anyhow::{Context, Result};
use console::style;
use mediagit_versioning::{CHUNKED_ZP_MAX_DEPTH, Oid};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use tracing::warn;

/// Same limit as the encoder (`PREALLOC_LIMIT`): a bigger version is not tried.
const MAX_CONVERT_BYTES: u64 = 64 * 1024 * 1024;

/// Why a version was left as it is, with the base it was decided against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Kept {
    /// Over the depth cap against `base`. Final for that base.
    Depth { base: Oid },
    /// The difference was not smaller than the `unique` bytes it would free.
    Gate { base: Oid, unique: u64 },
}

/// `.mediagit/gc/zp-kept`: one line per refusal.
/// `<hex> depth <base_hex>` or `<hex> gate <base_hex> <unique_bytes>`.
#[derive(Debug, Default)]
pub(super) struct KeptList(pub(super) BTreeMap<Oid, Kept>);

impl KeptList {
    pub(super) fn path(repo_root: &Path) -> PathBuf {
        repo_root.join(".mediagit").join("gc").join("zp-kept")
    }

    /// A missing or unreadable file is an empty list (everything is decided
    /// again); a line that does not parse is dropped.
    pub(super) fn load(repo_root: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(Self::path(repo_root)) else {
            return Self::default();
        };
        let mut map = BTreeMap::new();
        for line in text.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            let (Some(oid), Some(kind), Some(base)) = (
                f.first().and_then(|h| Oid::from_hex(h).ok()),
                f.get(1),
                f.get(2).and_then(|h| Oid::from_hex(h).ok()),
            ) else {
                continue;
            };
            match (*kind, f.get(3)) {
                ("depth", None) => {
                    map.insert(oid, Kept::Depth { base });
                }
                ("gate", Some(u)) => {
                    if let Ok(unique) = u.parse() {
                        map.insert(oid, Kept::Gate { base, unique });
                    }
                }
                _ => {}
            }
        }
        Self(map)
    }

    pub(super) fn save(&self, repo_root: &Path) -> Result<()> {
        let path = Self::path(repo_root);
        if self.0.is_empty() {
            return match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            };
        }
        let mut text = String::new();
        for (oid, kept) in &self.0 {
            match kept {
                Kept::Depth { base } => {
                    text.push_str(&format!("{} depth {}\n", oid.to_hex(), base.to_hex()))
                }
                Kept::Gate { base, unique } => text.push_str(&format!(
                    "{} gate {} {unique}\n",
                    oid.to_hex(),
                    base.to_hex()
                )),
            }
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path).context("replacing the kept list")
    }
}

/// `.mediagit/gc/zp-freeable`: chunks a conversion made unused that no sweep
/// has deleted yet (grace), and the bytes the differences took that have not
/// been netted against freed bytes. A later gc credits them when it deletes
/// the chunks, so "freed from large files" is reported by the run that frees.
/// Lines: `<chunks/hex> <bytes>`, and one `zp <bytes>`.
pub(super) fn pending_path(repo_root: &Path) -> PathBuf {
    repo_root.join(".mediagit").join("gc").join("zp-freeable")
}

pub(super) fn load_pending(repo_root: &Path, stats: &mut GcStats) {
    let Ok(text) = std::fs::read_to_string(pending_path(repo_root)) else {
        return;
    };
    for line in text.lines() {
        let mut f = line.split_whitespace();
        let (Some(key), Some(n)) = (f.next(), f.next().and_then(|n| n.parse::<u64>().ok())) else {
            continue;
        };
        if key == "zp" {
            stats.large_zp_bytes += n;
        } else {
            stats.note_freeable(key.to_string(), n);
        }
    }
}

pub(super) fn save_pending(repo_root: &Path, stats: &GcStats) -> Result<()> {
    let path = pending_path(repo_root);
    if stats.large_freeable.is_empty() && stats.large_zp_bytes == 0 {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    let mut text = format!(
        "zp {}
",
        stats.large_zp_bytes
    );
    for (key, n) in &stats.large_freeable {
        text.push_str(&format!(
            "{key} {n}
"
        ));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path).context("replacing the freeable list")
}

/// Does a kept line still hold? `base` is today's next newer version and
/// `unique_now` what freeing this version would free today. A line whose base
/// changed is decided again; a depth line with the same base is final; a gate
/// line is decided again only when `unique_now` grew.
pub(super) fn kept_still_holds(kept: &Kept, base: &Oid, unique_now: impl FnOnce() -> u64) -> bool {
    match kept {
        Kept::Depth { base: b } => b == base,
        Kept::Gate { base: b, unique } => b == base && unique_now() <= *unique,
    }
}

/// `base:<hex>[:depth:n][:size:m]` -> the base.
fn meta_base(meta: &str) -> Option<Oid> {
    Oid::from_hex(meta.trim().strip_prefix("base:")?.split(':').next()?).ok()
}

/// The state one run works on, updated as versions are converted.
struct World {
    /// manifest oid -> chunks its closure holds (own chunks plus chunk-delta bases)
    closure: HashMap<Oid, Vec<Oid>>,
    /// chunk -> manifests whose closure holds it
    refcount: HashMap<Oid, u32>,
    /// stored blob delta -> its base
    base_of: HashMap<Oid, Oid>,
    /// base -> versions stored on it
    children: HashMap<Oid, Vec<Oid>>,
    /// chunk -> bytes its loose copy takes (0 in a pack)
    chunk_bytes: HashMap<Oid, u64>,
}

impl World {
    /// Depth a stored version sits at today. A version with a manifest is read
    /// from it, so it is 0 whatever a leftover pair says. `None`: a loop.
    fn depth_of(&self, oid: &Oid) -> Option<u8> {
        let mut cur = *oid;
        let mut depth = 0u8;
        while !self.closure.contains_key(&cur) {
            let Some(base) = self.base_of.get(&cur) else {
                return Some(depth);
            };
            depth += 1;
            if depth > 32 {
                return None;
            }
            cur = *base;
        }
        Some(depth)
    }

    /// Longest run of stored versions below `oid`.
    fn below(&self, oid: &Oid, left: u8) -> u8 {
        if left == 0 {
            return 0;
        }
        self.children.get(oid).map_or(0, |c| {
            c.iter()
                .map(|k| 1 + self.below(k, left - 1))
                .max()
                .unwrap_or(0)
        })
    }
}

fn chain_loops(oid: &Oid, next_newer: &HashMap<Oid, Oid>) -> bool {
    let mut cur = *oid;
    for _ in 0..=next_newer.len() {
        match next_newer.get(&cur) {
            Some(next) if next == oid => return true,
            Some(next) => cur = *next,
            None => return false,
        }
    }
    true
}

/// Steps from `oid` to the newest version of its path.
fn steps_to_head(oid: &Oid, next_newer: &HashMap<Oid, Oid>) -> usize {
    let (mut cur, mut steps) = (*oid, 0usize);
    while let Some(next) = next_newer.get(&cur) {
        steps += 1;
        if steps > next_newer.len() {
            break;
        }
        cur = *next;
    }
    steps
}

impl GarbageCollector {
    /// Versions every configured remote has (reachable from its tracking
    /// refs); `None` when no remote is configured.
    async fn versions_on_every_remote(&self, repo_root: &Path) -> Result<Option<HashSet<Oid>>> {
        let config = mediagit_config::Config::load(repo_root).await?;
        let remotes = config.list_remotes();
        if remotes.is_empty() {
            return Ok(None);
        }
        let mut tips: HashMap<String, Vec<Oid>> = HashMap::new();
        for name in self.refdb.list("remotes").await? {
            let Some(rest) = name.strip_prefix("refs/remotes/") else {
                continue;
            };
            let Some((remote, _)) = rest.split_once('/') else {
                continue;
            };
            if let Ok(r) = self.refdb.read(&name).await
                && let Some(oid) = r.oid
            {
                tips.entry(remote.to_string()).or_default().push(oid);
            }
        }
        let mut common: Option<HashSet<Oid>> = None;
        for remote in remotes {
            // Wrapped here, not in `walk_reachable`: the server's have-walk calls
            // that and keeps its caching.
            let seen =
                mediagit_versioning::ObjectDatabase::one_pass(mediagit_versioning::walk_reachable(
                    &self.odb,
                    tips.remove(&remote).unwrap_or_default(),
                    &HashSet::new(),
                ))
                .await?;
            common = Some(match common {
                None => seen,
                Some(c) => c.intersection(&seen).copied().collect(),
            });
        }
        Ok(common)
    }

    /// Every manifest's closure, the chunk refcounts, the stored blob deltas.
    async fn load_world(&self) -> Result<World> {
        let mut base_of = HashMap::new();
        let mut children: HashMap<Oid, Vec<Oid>> = HashMap::new();
        for key in self.keys("deltas/").await? {
            let Some(hex) = key
                .strip_prefix("deltas/")
                .and_then(|k| k.strip_suffix(".meta"))
            else {
                continue;
            };
            let (Ok(oid), Ok(meta)) = (Oid::from_hex(hex), self.storage.get(&key).await) else {
                continue;
            };
            if let Some(base) = std::str::from_utf8(&meta).ok().and_then(meta_base) {
                base_of.insert(oid, base);
                children.entry(base).or_default().push(oid);
            }
        }

        let mut chunk_base: HashMap<Oid, Oid> = HashMap::new();
        for key in self.keys("chunk-deltas/").await? {
            let Some(hex) = key
                .strip_prefix("chunk-deltas/")
                .and_then(|k| k.strip_suffix(".meta"))
            else {
                continue;
            };
            let meta = self
                .storage
                .get(&key)
                .await
                .with_context(|| format!("reading {key}"))?;
            let base = std::str::from_utf8(&meta)
                .ok()
                .and_then(meta_base)
                .with_context(|| format!("cannot read the base in {key}"))?;
            chunk_base.insert(Oid::from_hex(hex)?, base);
        }

        let mut closure = HashMap::new();
        let mut refcount: HashMap<Oid, u32> = HashMap::new();
        for (oid, _) in self.list_all_manifests().await? {
            let manifest = self
                .odb
                .get_chunk_manifest(&oid)
                .await?
                .with_context(|| format!("manifest {oid} vanished"))?;
            let mut ids: HashSet<Oid> = manifest.chunks.iter().map(|c| c.id).collect();
            let mut stack: Vec<Oid> = ids.iter().copied().collect();
            while let Some(id) = stack.pop() {
                if let Some(base) = chunk_base.get(&id)
                    && ids.insert(*base)
                {
                    stack.push(*base);
                }
            }
            for id in &ids {
                *refcount.entry(*id).or_default() += 1;
            }
            // A version over the conversion cap is never converted, so its
            // closure is never read; keep the key only (`depth_of` and the
            // candidate filter test it). Large files would otherwise hold
            // every chunk id of every version here.
            let ids = if manifest.total_size > MAX_CONVERT_BYTES {
                Vec::new()
            } else {
                ids.into_iter().collect()
            };
            closure.insert(oid, ids);
        }
        Ok(World {
            closure,
            refcount,
            base_of,
            children,
            chunk_bytes: HashMap::new(),
        })
    }

    /// Bytes the loose copy of a chunk takes: the chunk, or its chunk delta
    /// and meta. A chunk in a pack counts 0 (gc never deletes pack members).
    async fn stored_chunk_bytes(&self, world: &mut World, id: &Oid) -> u64 {
        if let Some(n) = world.chunk_bytes.get(id) {
            return *n;
        }
        let hex = id.to_hex();
        let n = match self.storage.head(&format!("chunks/{hex}")).await {
            Ok(Some(n)) => n,
            _ => {
                self.size_of(&format!("chunk-deltas/{hex}")).await
                    + self.size_of(&format!("chunk-deltas/{hex}.meta")).await
            }
        };
        world.chunk_bytes.insert(*id, n);
        n
    }

    /// What freeing `oid` would free: its manifest, plus the stored size of
    /// every chunk of its closure that no other manifest names.
    async fn unique_bytes(&self, world: &mut World, oid: &Oid) -> u64 {
        let mut total = self.size_of(&format!("manifests/{}", oid.to_hex())).await;
        let ids = world.closure.get(oid).cloned().unwrap_or_default();
        for id in ids {
            if world.refcount.get(&id).copied() == Some(1) {
                total += self.stored_chunk_bytes(world, &id).await;
            }
        }
        total
    }

    /// `gc --repack` step for large files. Never fails the gc run: a problem
    /// is recorded in `stats.errors` and the versions stay as they are.
    pub(super) async fn chunked_differences_step(
        &self,
        repo_root: &Path,
        opts: &GcOptions,
        stats: &mut GcStats,
    ) {
        if opts.dry_run {
            return;
        }
        // One converter at a time (see `store_chunked_as_prefix_delta`).
        let _gc_lock = match crate::chunks_lock::convert(repo_root) {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                warn!("Another gc is converting large files; skipped");
                if !opts.quiet {
                    println!(
                        "{} Another gc holds the convert lock; large files left as they are",
                        style("ℹ").blue()
                    );
                }
                return;
            }
            Err(e) => {
                stats
                    .errors
                    .push(format!("Large-file differences skipped: {e:#}"));
                return;
            }
        };
        if let Err(e) = self.chunked_differences(repo_root, opts, stats).await {
            warn!("Large-file differences skipped: {e:#}");
            stats
                .errors
                .push(format!("Large-file differences skipped: {e:#}"));
        }
    }

    async fn chunked_differences(
        &self,
        repo_root: &Path,
        opts: &GcOptions,
        stats: &mut GcStats,
    ) -> Result<()> {
        let tips = self.collect_tips().await?;
        let next_newer = mediagit_versioning::next_newer_versions(&self.odb, &tips).await?;
        let eligible = self.versions_on_every_remote(repo_root).await?;
        let mut world = self.load_world().await?;
        let mut kept = KeptList::load(repo_root);

        let mut candidates: Vec<Oid> = next_newer
            .keys()
            .filter(|oid| world.closure.contains_key(oid))
            .copied()
            .collect();
        candidates.sort_by_key(|oid| (steps_to_head(oid, &next_newer), *oid));

        let mut next_kept: BTreeMap<Oid, Kept> = BTreeMap::new();
        let mut converted = 0u64;
        let mut not_on_remote = 0u64;
        for oid in candidates {
            let base = next_newer[&oid];
            if let Some(line) = kept.0.remove(&oid) {
                // Only a gate line needs today's figure (a few `head` calls).
                let unique_now = match line {
                    Kept::Gate { .. } => self.unique_bytes(&mut world, &oid).await,
                    Kept::Depth { .. } => 0,
                };
                let holds = kept_still_holds(&line, &base, || unique_now);
                if holds {
                    next_kept.insert(oid, line);
                    continue;
                }
            }
            if eligible.as_ref().is_some_and(|set| !set.contains(&oid)) {
                not_on_remote += 1;
                continue;
            }
            let Some(manifest) = self.odb.get_chunk_manifest(&oid).await? else {
                continue;
            };
            if manifest.total_size > MAX_CONVERT_BYTES {
                continue;
            }
            // A chunk that is not here (a lazy clone) cannot be read back.
            let mut all_here = true;
            for c in &manifest.chunks {
                if !self.odb.chunk_exists(&c.id).await.unwrap_or(false) {
                    all_here = false;
                    break;
                }
            }
            if !all_here {
                continue;
            }

            let (Some(base_depth), true) = (world.depth_of(&base), !chain_loops(&oid, &next_newer))
            else {
                next_kept.insert(oid, Kept::Depth { base });
                continue;
            };
            let below = world.below(&oid, CHUNKED_ZP_MAX_DEPTH);
            if base_depth + 1 + below > CHUNKED_ZP_MAX_DEPTH {
                next_kept.insert(oid, Kept::Depth { base });
                continue;
            }

            let unique = self.unique_bytes(&mut world, &oid).await;
            stats.large_encode_calls += 1;
            let written = match self
                .odb
                .store_chunked_as_prefix_delta(&oid, &base, base_depth + 1, unique)
                .await
            {
                Ok(Some(n)) => n,
                Ok(None) => {
                    next_kept.insert(oid, Kept::Gate { base, unique });
                    continue;
                }
                Err(e) => {
                    stats
                        .errors
                        .push(format!("Large file {oid} kept as it was: {e:#}"));
                    continue;
                }
            };

            converted += 1;
            stats.large_zp_bytes += written;
            world.base_of.insert(oid, base);
            world.children.entry(base).or_default().push(oid);
            for id in world.closure.remove(&oid).unwrap_or_default() {
                let n = world.refcount.entry(id).or_default();
                *n = n.saturating_sub(1);
                if *n == 0 {
                    let bytes = self.stored_chunk_bytes(&mut world, &id).await;
                    stats.note_freeable(format!("chunks/{}", id.to_hex()), bytes);
                }
            }
        }
        // Lines for versions no longer candidates are dropped with `kept`.
        stats.large_kept_remote = not_on_remote;
        stats.large_kept_depth = next_kept
            .values()
            .filter(|k| matches!(k, Kept::Depth { .. }))
            .count() as u64;
        stats.large_kept_gain = next_kept.len() as u64 - stats.large_kept_depth;
        KeptList(next_kept).save(repo_root)?;
        // A pending chunk that is gone (deleted another way) is not freeable.
        let mut still_there = HashMap::new();
        for (key, n) in std::mem::take(&mut stats.large_freeable) {
            if self.storage.exists(&key).await.unwrap_or(true) {
                still_there.insert(key, n);
            }
        }
        stats.large_freeable = still_there;
        save_pending(repo_root, stats)?;

        stats.large_stored_as_differences += converted;
        if converted > 0 && !opts.quiet {
            println!(
                "{} {}: {}",
                style("✓").green(),
                super::words::STORED,
                converted
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mediagit_storage::StorageBackend;
    use mediagit_versioning::{
        ChunkStrategy, Commit, FileMode, ObjectDatabase, ObjectType, Ref, Signature, Tree,
        TreeEntry,
    };
    use std::sync::Arc;
    use std::time::Duration;

    const BLOCK: usize = 256 * 1024;

    fn block(seed: u64) -> Vec<u8> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..BLOCK)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    /// Six blocks, so a version is 1.5 MiB and chunks (fixed 256 KiB) line up.
    fn blocks(seeds: [u64; 6]) -> Vec<u8> {
        seeds.iter().flat_map(|s| block(*s)).collect()
    }

    /// Version `i` of the file: the shared body with a 64-byte edit in chunk 0.
    fn version(i: usize) -> Vec<u8> {
        let mut d = blocks([1, 2, 3, 4, 5, 6]);
        d[100 * i..100 * i + 64].fill(i as u8 + 1);
        d
    }

    fn age_all(dir: &Path) {
        let old = std::time::SystemTime::now() - Duration::from_secs(7200);
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                age_all(&p);
            } else {
                std::fs::File::options()
                    .write(true)
                    .open(&p)
                    .unwrap()
                    .set_modified(old)
                    .unwrap();
            }
        }
    }

    struct Repo {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        storage: Arc<dyn StorageBackend>,
        gc: GarbageCollector,
        writer: ObjectDatabase,
        blobs: Vec<Oid>,
        data: Vec<Vec<u8>>,
        commits: Vec<Oid>,
    }

    impl Repo {
        async fn new() -> Self {
            let tmp = tempfile::TempDir::new().unwrap();
            let root = tmp.path().to_path_buf();
            let objects = root.join(".mediagit").join("objects");
            let storage: Arc<dyn StorageBackend> =
                Arc::new(mediagit_storage::LocalBackend::new(&objects).await.unwrap());
            let gc = GarbageCollector::new(storage.clone(), &root.join(".mediagit"));
            let writer = ObjectDatabase::with_optimizations(
                storage.clone(),
                100,
                Some(ChunkStrategy::Fixed { size: BLOCK }),
                false,
                0,
            );
            Self {
                _tmp: tmp,
                root,
                storage,
                gc,
                writer,
                blobs: vec![],
                data: vec![],
                commits: vec![],
            }
        }

        /// One more version of `f.bin`, committed on `main`.
        async fn commit(&mut self, data: Vec<u8>) -> Oid {
            let blob = self
                .writer
                .write_chunked(ObjectType::Blob, &data, "f.bin")
                .await
                .unwrap();
            assert!(self.writer.is_chunked(&blob).await.unwrap());
            let mut tree = Tree::new();
            tree.add_entry(TreeEntry::new("f.bin".into(), FileMode::Regular, blob));
            let tree_oid = tree.write(&self.writer).await.unwrap();
            let sig = Signature::new("t".into(), "t@example.com".into(), chrono::Utc::now());
            let mut commit =
                Commit::new(tree_oid, sig.clone(), sig, format!("v{}", self.blobs.len()));
            commit.parents = self.commits.last().copied().into_iter().collect();
            let commit_oid = commit.write(&self.writer).await.unwrap();
            self.gc
                .refdb
                .write(&Ref::new_direct("refs/heads/main".into(), commit_oid))
                .await
                .unwrap();
            self.blobs.push(blob);
            self.data.push(data);
            self.commits.push(commit_oid);
            blob
        }

        async fn with_versions(n: usize) -> Self {
            let mut r = Self::new().await;
            for i in 0..n {
                r.commit(version(i)).await;
            }
            r
        }

        fn opts() -> GcOptions {
            GcOptions {
                repack: true,
                quiet: true,
                ..Default::default()
            }
        }

        async fn run(&self) -> GcStats {
            let mut stats = GcStats::default();
            self.gc
                .chunked_differences_step(&self.root, &Self::opts(), &mut stats)
                .await;
            stats
        }

        async fn stored_depth(&self, i: usize) -> Option<u8> {
            let meta = self
                .storage
                .get(&format!("deltas/{}.meta", self.blobs[i].to_hex()))
                .await
                .ok()?;
            let meta = String::from_utf8(meta).unwrap();
            assert!(meta.contains(":size:"), "{meta}");
            meta.split(":depth:")
                .nth(1)?
                .split(':')
                .next()?
                .parse()
                .ok()
        }

        async fn converted(&self, i: usize) -> bool {
            !self.writer.is_chunked(&self.blobs[i]).await.unwrap()
        }

        /// Every version restores from a fresh ODB, BLAKE3 == oid; fsck is clean.
        async fn assert_intact(&self) {
            let fresh = ObjectDatabase::with_smart_compression(self.storage.clone(), 100);
            for (i, oid) in self.blobs.iter().enumerate() {
                let got = fresh
                    .read(oid)
                    .await
                    .unwrap_or_else(|e| panic!("v{i}: {e:#}"));
                assert_eq!(Oid::hash(&got), *oid, "v{i}: BLAKE3 != oid");
                assert_eq!(got, self.data[i], "v{i}: bytes");
            }
            let report = mediagit_versioning::FsckChecker::new(self.storage.clone())
                .check(mediagit_versioning::FsckOptions::full())
                .await
                .unwrap();
            assert!(!report.has_errors(), "fsck: {:?}", report.issues);
        }

        /// The rest of gc after the step: scan, then the locked sweep.
        async fn sweep(&self) -> GcStats {
            let mut reachable = self.gc.build_reachability_set(&self.root).await.unwrap();
            let scan = self.gc.scan(&mut reachable).await.unwrap();
            self.gc
                .sweep_chunks(
                    &self.root,
                    &scan.orphan_manifests,
                    &scan.orphan_chunks,
                    Duration::from_secs(5),
                    false,
                )
                .await
                .unwrap()
        }

        /// Hops from version `i` to a stored-whole version, counted by walking
        /// the metas (never by the `depth:` number a meta carries).
        async fn real_depth(&self, i: usize) -> usize {
            let (mut cur, mut hops) = (self.blobs[i], 0);
            while !self.writer.is_chunked(&cur).await.unwrap() {
                let meta = self
                    .storage
                    .get(&format!("deltas/{}.meta", cur.to_hex()))
                    .await
                    .unwrap();
                cur = meta_base(std::str::from_utf8(&meta).unwrap()).unwrap();
                hops += 1;
                assert!(hops < 20, "loop");
            }
            hops
        }

        async fn assert_chains_capped(&self) {
            for i in 0..self.blobs.len() {
                let d = self.real_depth(i).await;
                assert!(d <= CHUNKED_ZP_MAX_DEPTH as usize, "v{i} chain is {d} hops");
            }
        }

        fn kept_text(&self) -> String {
            std::fs::read_to_string(KeptList::path(&self.root)).unwrap_or_default()
        }

        fn set_remotes(&self, names: &[&str]) {
            let mut c = mediagit_config::Config::default();
            for n in names {
                c.set_remote(*n, "http://example.invalid/r");
            }
            c.save(&self.root).unwrap();
        }

        async fn track(&self, remote: &str, commit: Oid) {
            self.gc
                .refdb
                .write(&Ref::new_direct(
                    format!("refs/remotes/{remote}/main"),
                    commit,
                ))
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn chunked_step_converts_chain_newest_first() {
        let repo = Repo::with_versions(6).await;
        let stats = repo.run().await;
        assert!(stats.errors.is_empty(), "{:?}", stats.errors);
        assert_eq!(stats.large_stored_as_differences, 4);
        // v2..v5 sit at depths 4,3,2,1 on their next newer version.
        for (i, depth) in [(1, 4), (2, 3), (3, 2), (4, 1)] {
            assert_eq!(repo.stored_depth(i).await, Some(depth), "v{}", i + 1);
        }
        assert!(!repo.converted(0).await, "v1 is over the cap");
        assert!(!repo.converted(5).await, "the tip stays whole");
        assert_eq!(
            repo.kept_text(),
            format!(
                "{} depth {}\n",
                repo.blobs[0].to_hex(),
                repo.blobs[1].to_hex()
            )
        );
        repo.assert_intact().await;
    }

    #[tokio::test]
    async fn chunked_step_second_run_encodes_only_new_old_version() {
        let mut repo = Repo::with_versions(3).await;
        let first = repo.run().await;
        assert_eq!(first.large_stored_as_differences, 2);
        repo.commit(version(3)).await;
        let second = repo.run().await;
        assert_eq!(second.large_encode_calls, 1, "only v3 is new");
        assert_eq!(second.large_stored_as_differences, 1);
        assert_eq!(repo.stored_depth(2).await, Some(1));
        assert_eq!(
            repo.stored_depth(1).await,
            Some(1),
            "stored form never changes"
        );
        assert_eq!(repo.stored_depth(0).await, Some(2));
        let third = repo.run().await;
        assert_eq!(third.large_encode_calls, 0);
        repo.assert_intact().await;
    }

    /// The sweep frees only what the conversions made unused, and only past
    /// the grace period; shared chunks and every version survive.
    #[tokio::test]
    async fn chunked_step_never_frees_shared_chunk() {
        let repo = Repo::with_versions(6).await;
        let mut stats = repo.run().await;
        let objects = repo.root.join(".mediagit").join("objects");

        // Fresh chunks are inside the grace period: nothing is freed.
        let young = repo.sweep().await;
        assert_eq!(young.chunks_deleted, 0);
        stats.credit_large_freed(&young.deleted_chunk_keys);
        assert_eq!(stats.large_bytes_freed, 0, "counts deleted bytes only");

        age_all(&objects);
        let old = repo.sweep().await;
        assert_eq!(old.chunks_deleted, 4, "chunk 0 of v2..v5, nothing shared");
        let expected: u64 = stats.large_freeable.values().sum::<u64>() - stats.large_zp_bytes;
        stats.credit_large_freed(&old.deleted_chunk_keys);
        assert!(stats.large_bytes_freed > 0);
        assert_eq!(stats.large_bytes_freed, expected);
        assert!(stats.large_freeable.is_empty(), "credited entries are done");
        assert_eq!(
            stats.large_zp_bytes, 0,
            "the differences' bytes are netted once"
        );
        repo.assert_intact().await;
    }

    #[tokio::test]
    async fn chunked_step_needs_every_remote() {
        let repo = Repo::with_versions(3).await;
        repo.set_remotes(&["origin", "backup"]);
        repo.track("origin", repo.commits[2]).await;
        repo.track("backup", repo.commits[0]).await; // only v1 is there
        let stats = repo.run().await;
        assert!(stats.errors.is_empty(), "{:?}", stats.errors);
        assert!(repo.converted(0).await, "v1 is on both");
        assert!(!repo.converted(1).await, "v2 is only on origin");
        repo.assert_intact().await;
    }

    #[tokio::test]
    async fn remote_refusal_retries_after_push() {
        let repo = Repo::with_versions(3).await;
        repo.set_remotes(&["origin"]);
        let first = repo.run().await;
        assert_eq!(first.large_stored_as_differences, 0, "nothing is on origin");
        assert_eq!(repo.kept_text(), "", "a remote refusal is not recorded");
        repo.track("origin", repo.commits[2]).await; // the push
        let second = repo.run().await;
        assert_eq!(second.large_stored_as_differences, 2);
        repo.assert_intact().await;
    }

    /// A version whose chunks are all shared and whose difference is large is
    /// refused by the gate and recorded with its base and `unique_bytes`.
    #[tokio::test]
    async fn kept_list_holds_gate_refusal() {
        let mut repo = Repo::new().await;
        let tip = blocks([1, 2, 3, 4, 5, 6]);
        let mid = blocks([1, 2, 3, 4, 5, 77]); // block 5 unlike the tip's
        let mut old = mid.clone();
        old[10..74].fill(9); // 64-byte edit in chunk 0
        repo.commit(old).await;
        repo.commit(mid).await;
        repo.commit(tip).await;
        let stats = repo.run().await;
        assert!(stats.errors.is_empty(), "{:?}", stats.errors);
        // mid (v2): only chunks old/tip share, but its difference from the tip
        // is a whole unrelated block.
        assert!(!repo.converted(1).await, "mid must fail the gate");
        let kept = KeptList::load(&repo.root);
        let line = kept.0.get(&repo.blobs[1]).expect("gate line for mid");
        assert!(
            matches!(line, Kept::Gate { base, unique } if *base == repo.blobs[2] && *unique > 0),
            "{line:?}"
        );
        assert_eq!(kept.0.len(), 1, "only the gate refusal is listed");
        repo.assert_intact().await;
    }

    #[test]
    fn kept_line_redecided_when_base_changes() {
        let (a, b) = (Oid::hash(b"a"), Oid::hash(b"b"));
        let depth = Kept::Depth { base: a };
        assert!(kept_still_holds(&depth, &a, || 0));
        assert!(!kept_still_holds(&depth, &b, || 0), "base changed");
        let gate = Kept::Gate {
            base: a,
            unique: 100,
        };
        assert!(kept_still_holds(&gate, &a, || 100), "unchanged");
        assert!(kept_still_holds(&gate, &a, || 50), "smaller");
        assert!(!kept_still_holds(&gate, &a, || 101), "unique grew");
        assert!(!kept_still_holds(&gate, &b, || 0), "base changed");
    }

    /// Seeded lines against a version that would convert: a stale gate line
    /// (unique grew since) and a line for another base are decided again; a
    /// current gate line is not.
    #[tokio::test]
    async fn kept_lines_are_honoured_or_redecided() {
        let repo = Repo::with_versions(3).await;
        let (v1, v2) = (repo.blobs[0], repo.blobs[1]);
        let seed = |kept: Kept| {
            let mut m = BTreeMap::new();
            m.insert(v1, kept);
            KeptList(m).save(&repo.root).unwrap();
        };

        seed(Kept::Gate {
            base: v2,
            unique: u64::MAX,
        });
        let honoured = repo.run().await;
        assert_eq!(
            honoured.large_encode_calls, 1,
            "only v2 is encoded; v1 is kept"
        );
        assert!(!repo.converted(0).await);

        seed(Kept::Gate {
            base: v2,
            unique: 1,
        });
        let grew = repo.run().await;
        assert_eq!(
            grew.large_stored_as_differences, 1,
            "unique grew: decided again"
        );
        assert!(repo.converted(0).await);
        repo.assert_intact().await;

        let repo = Repo::with_versions(3).await;
        let (v1, other) = (repo.blobs[0], Oid::hash(b"some other base"));
        let mut m = BTreeMap::new();
        m.insert(v1, Kept::Depth { base: other });
        KeptList(m).save(&repo.root).unwrap();
        let moved = repo.run().await;
        assert_eq!(
            moved.large_stored_as_differences, 2,
            "base changed: decided again"
        );
        repo.assert_intact().await;
    }

    #[tokio::test]
    async fn chunked_step_missing_chunk_skips() {
        let repo = Repo::with_versions(3).await;
        let manifest = repo
            .gc
            .odb
            .get_chunk_manifest(&repo.blobs[0])
            .await
            .unwrap()
            .unwrap();
        repo.storage
            .delete(&format!("chunks/{}", manifest.chunks[0].id.to_hex()))
            .await
            .unwrap();
        let stats = repo.run().await;
        assert!(stats.errors.is_empty(), "{:?}", stats.errors);
        assert!(!repo.converted(0).await, "its chunk is not here");
        assert!(repo.converted(1).await);
        assert_eq!(repo.kept_text(), "");
    }

    #[tokio::test]
    async fn chunked_step_dry_run_writes_nothing() {
        let repo = Repo::with_versions(3).await;
        let before = repo.storage.list_objects("").await.unwrap();
        let mut stats = GcStats::default();
        let opts = GcOptions {
            dry_run: true,
            ..Repo::opts()
        };
        repo.gc
            .chunked_differences_step(&repo.root, &opts, &mut stats)
            .await;
        assert_eq!(repo.storage.list_objects("").await.unwrap(), before);
        assert!(!KeptList::path(&repo.root).exists());
        assert_eq!(stats.large_stored_as_differences, 0);
    }

    /// A chunk's delta base is named only by the chunk delta's `.meta`: it is
    /// part of every closure that holds the delta chunk.
    #[tokio::test]
    async fn closure_includes_chunk_delta_bases() {
        let repo = Repo::new().await;
        let (x, y) = (Oid::hash(b"x chunk"), Oid::hash(b"y base"));
        repo.storage
            .put(
                &format!("chunk-deltas/{}.meta", x.to_hex()),
                format!("base:{}", y.to_hex()).as_bytes(),
            )
            .await
            .unwrap();
        for name in ["m1", "m2"] {
            let manifest = mediagit_versioning::ChunkManifest {
                chunks: vec![mediagit_versioning::ChunkRef {
                    id: x,
                    offset: 0,
                    size: 1,
                    chunk_type: mediagit_versioning::ChunkType::Generic,
                    codec_hint: Default::default(),
                }],
                total_size: 1,
                filename: None,
            };
            repo.storage
                .put(
                    &format!("manifests/{}", Oid::hash(name.as_bytes()).to_hex()),
                    &manifest.to_bytes().unwrap(),
                )
                .await
                .unwrap();
        }
        let world = repo.gc.load_world().await.unwrap();
        assert_eq!(world.refcount.get(&x), Some(&2));
        assert_eq!(
            world.refcount.get(&y),
            Some(&2),
            "the base is held by both manifests, so converting one frees nothing"
        );
    }

    /// Repacks over time lengthen the chains of versions converted earlier.
    /// Whatever the grouping of commits and gc runs, no real chain passes the
    /// cap and every version reads back.
    #[tokio::test]
    async fn real_chain_stays_capped_across_repacks() {
        for group in [1usize, 2, 6] {
            let mut repo = Repo::new().await;
            for i in 0..6 {
                repo.commit(version(i)).await;
                if (i + 1) % group == 0 {
                    let stats = repo.run().await;
                    assert!(stats.errors.is_empty(), "{:?}", stats.errors);
                    repo.assert_chains_capped().await;
                }
            }
            assert!(
                !repo.converted(5).await,
                "group {group}: the tip stays whole"
            );
            assert!(repo.real_depth(0).await <= 4, "group {group}");
            assert!(
                !repo.kept_text().contains(" gate "),
                "group {group}: false gate line"
            );
            repo.assert_intact().await;
        }
        // One run per commit: v5 on v6 would put v1 five hops down.
        let mut repo = Repo::new().await;
        for i in 0..6 {
            repo.commit(version(i)).await;
            repo.run().await;
        }
        assert!(
            !repo.converted(4).await,
            "v4 on v5 would put v0 five hops down"
        );
        assert_eq!(repo.real_depth(0).await, 4);
        assert!(
            repo.kept_text().contains(&repo.blobs[4].to_hex()),
            "depth refusal recorded"
        );
    }

    /// A base converted later has a longer real chain than its meta says. The
    /// next convert on it must use the real depth, not the stored number.
    #[tokio::test]
    async fn convert_on_base_whose_stored_depth_is_stale() {
        let mut repo = Repo::with_versions(4).await;
        // Hold v1 back so v2 and v0 are converted around it.
        let hold = |base: Oid| {
            let mut m = BTreeMap::new();
            m.insert(repo.blobs[1], Kept::Depth { base });
            KeptList(m).save(&repo.root).unwrap();
        };
        hold(repo.blobs[2]);
        repo.run().await;
        assert!(repo.converted(2).await && !repo.converted(1).await);
        repo.commit(version(4)).await;
        repo.run().await; // v3 on v4: v2 is now two hops down, its meta says 1
        assert_eq!(repo.real_depth(2).await, 2);
        KeptList::default().save(&repo.root).unwrap();
        let stats = repo.run().await;
        assert!(stats.errors.is_empty(), "{:?}", stats.errors);
        assert!(
            repo.converted(1).await,
            "v1 converts on v2 at its real depth"
        );
        assert_eq!(repo.real_depth(1).await, 3);
        assert_eq!(repo.kept_text(), "", "no false gate line");
        repo.assert_chains_capped().await;
        repo.assert_intact().await;
    }

    #[tokio::test]
    async fn held_convert_lock_skips_the_step() {
        let repo = Repo::with_versions(3).await;
        let held = crate::chunks_lock::convert(&repo.root).unwrap().unwrap();
        let stats = repo.run().await;
        assert_eq!(stats.large_encode_calls, 0);
        assert!(!repo.converted(0).await);
        drop(held);
        assert_eq!(repo.run().await.large_stored_as_differences, 2);
        repo.assert_intact().await;
    }

    /// A chunk freed, re-used by a writer, then freed again is credited once.
    #[test]
    fn a_chunk_freed_twice_is_credited_once() {
        let mut stats = GcStats::default();
        stats.note_freeable("chunks/aa".into(), 100);
        stats.note_freeable("chunks/aa".into(), 100);
        stats.note_freeable("chunks/bb".into(), 50);
        assert_eq!(stats.large_freeable.len(), 2);
        stats.credit_large_freed(&["chunks/aa".to_string(), "chunks/bb".to_string()]);
        assert_eq!(stats.large_bytes_freed, 150);
    }

    /// Conversions made in one run are credited by the run that deletes the
    /// chunks, with the differences' bytes netted once.
    #[tokio::test]
    async fn later_run_credits_chunks_an_earlier_conversion_freed() {
        let repo = Repo::with_versions(3).await;
        let first = repo.run().await;
        assert_eq!(first.large_stored_as_differences, 2);
        assert!(pending_path(&repo.root).exists());
        age_all(&repo.root.join(".mediagit").join("objects"));
        let swept = repo.sweep().await;
        assert!(swept.chunks_deleted > 0);

        let mut later = GcStats::default();
        load_pending(&repo.root, &mut later);
        assert_eq!(later.large_freeable.len(), first.large_freeable.len());
        let gross: u64 = later.large_freeable.values().sum();
        let zp = later.large_zp_bytes;
        later.credit_large_freed(&swept.deleted_chunk_keys);
        assert_eq!(later.large_bytes_freed, gross.saturating_sub(zp));
        assert!(later.large_bytes_freed > 0);
        save_pending(&repo.root, &later).unwrap();
        assert!(
            !pending_path(&repo.root).exists(),
            "nothing pending is left"
        );
        repo.assert_intact().await;
    }
}
