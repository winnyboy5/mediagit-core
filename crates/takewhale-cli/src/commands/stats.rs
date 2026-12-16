// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

use super::super::repo::{create_storage_backend, find_repo_root};
use super::utils::{categorize_extension, format_duration_ago};
use anyhow::Result;
use clap::Parser;
use console::style;
use indicatif::HumanBytes;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use takewhale_storage::StorageBackend;
use takewhale_versioning::{Commit, ObjectDatabase, Oid, RefDatabase, Tree};

/// Show repository statistics
#[derive(Parser, Debug)]
pub struct StatsCmd {
    /// Show storage statistics
    #[arg(long)]
    pub storage: bool,

    /// Show file statistics
    #[arg(long)]
    pub files: bool,

    /// Show commit statistics
    #[arg(long)]
    pub commits: bool,

    /// Show branch statistics
    #[arg(long)]
    pub branches: bool,

    /// Show author statistics
    #[arg(long)]
    pub authors: bool,

    /// Show compression metrics
    #[arg(long)]
    pub compression: bool,

    /// All statistics
    #[arg(long)]
    pub all: bool,

    /// Format as JSON
    #[arg(long)]
    pub json: bool,

    /// Format as Prometheus
    #[arg(long)]
    pub prometheus: bool,

    /// Quiet mode (minimal output)
    #[arg(short, long)]
    pub quiet: bool,

    /// Verbose mode
    #[arg(short, long)]
    pub verbose: bool,
}

/// `--machine` data for `stats`. There is no separate dedup figure: the
/// compression ratio is original bytes over bytes stored (chunk dedup included).
#[derive(Debug, Clone, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct StatsReport {
    #[cfg_attr(test, ts(type = "number"))]
    pub total_bytes: u64,
    /// Pre-compression bytes from chunk manifests (0 when nothing is chunked).
    #[cfg_attr(test, ts(type = "number"))]
    pub original_bytes: u64,
    /// `original_bytes / total_bytes`; `None` when either is 0.
    pub compression_ratio: Option<f64>,
    #[cfg_attr(test, ts(type = "number"))]
    pub loose_objects: u64,
    #[cfg_attr(test, ts(type = "number"))]
    pub chunks: u64,
    #[cfg_attr(test, ts(type = "number"))]
    pub deltas: u64,
    #[cfg_attr(test, ts(type = "number"))]
    pub pack_files: u64,
    #[cfg_attr(test, ts(type = "number"))]
    pub commits: u64,
    /// Unix seconds.
    #[cfg_attr(test, ts(type = "number | null"))]
    pub first_commit_time: Option<i64>,
    #[cfg_attr(test, ts(type = "number | null"))]
    pub last_commit_time: Option<i64>,
    #[cfg_attr(test, ts(type = "number"))]
    pub local_branches: u64,
    #[cfg_attr(test, ts(type = "number"))]
    pub remote_branches: u64,
    #[cfg_attr(test, ts(type = "number"))]
    pub tags: u64,
    #[cfg_attr(test, ts(type = "number"))]
    pub files: u64,
    #[cfg_attr(test, ts(type = "number"))]
    pub media_files: u64,
    pub authors: Vec<StatsAuthorReport>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct StatsAuthorReport {
    pub name: String,
    pub email: String,
    #[cfg_attr(test, ts(type = "number"))]
    pub commits: u64,
}

/// Storage statistics gathered from disk
#[derive(Debug, Default)]
struct StorageStats {
    loose_object_count: u64,
    loose_bytes: u64,
    pack_count: u64,
    pack_bytes: u64,
    chunk_count: u64,
    chunk_bytes: u64,
    delta_count: u64,
    delta_bytes: u64,
    manifest_count: u64,
    /// Original (pre-compression) bytes summed from chunk manifests
    original_bytes: u64,
    /// Per file-category: (original_bytes, file_count)
    category_stats: std::collections::HashMap<String, (u64, u64)>,
    /// Largest single hash-shard bucket observed (category + first 2 hex
    /// chars of the hash), with its entry count. Layout-agnostic fanout
    /// diagnostic: a large value here means real-world data is defeating
    /// the 256-way shard fanout and directories are growing unbounded again.
    largest_shard_bucket: Option<(String, u64)>,
}

/// Commit history statistics
#[derive(Debug, Default)]
struct CommitStats {
    total_commits: u64,
    first_commit_date: Option<chrono::DateTime<chrono::Utc>>,
    last_commit_date: Option<chrono::DateTime<chrono::Utc>>,
}

/// Author statistics
#[derive(Debug, Clone)]
struct AuthorStat {
    name: String,
    email: String,
    commit_count: u64,
}

/// File statistics from tree
#[derive(Debug, Default)]
struct FileStats {
    total_files: u64,
    media_files: u64,
    text_files: u64,
    other_files: u64,
    /// Per media-type counts (video/audio/image/creative/3d/...), keyed by
    /// `categorize_extension`'s category name.
    media_by_category: HashMap<String, u64>,
}

impl StatsCmd {
    pub async fn execute(&self) -> Result<()> {
        if self.quiet && !crate::output::machine_mode() {
            return Ok(());
        }

        let repo_root = find_repo_root()?;
        let storage_path = repo_root.join(".takewhale");
        let storage = create_storage_backend(&repo_root).await?;
        let refdb = RefDatabase::new(&storage_path);
        let odb = ObjectDatabase::with_smart_compression(storage.clone(), 1000);

        if crate::output::machine_mode() {
            return self.output_machine(&storage, &odb, &refdb).await;
        }

        // Handle Prometheus format output
        if self.prometheus {
            return self.output_prometheus(&storage, &odb, &refdb).await;
        }

        // Handle JSON format output
        if self.json {
            return self.output_json(&storage, &odb, &refdb).await;
        }

        println!("{} Repository Statistics\n", style("📊").cyan().bold());

        let show_all = self.all
            || (!self.storage
                && !self.files
                && !self.commits
                && !self.branches
                && !self.authors
                && !self.compression);

        // Operation Statistics from persisted data
        if show_all {
            self.show_operation_stats(&storage_path);
        }

        // Storage statistics (real data from disk)
        if self.storage || show_all {
            let stats = self.compute_storage_stats(&storage).await?;
            println!("{}", style("Storage:").bold());

            let total_objects = stats.loose_object_count + stats.chunk_count + stats.delta_count;
            let total_stored =
                stats.loose_bytes + stats.pack_bytes + stats.chunk_bytes + stats.delta_bytes;

            println!(
                "  Total objects: {} ({} loose, {} chunks, {} deltas)",
                total_objects, stats.loose_object_count, stats.chunk_count, stats.delta_count
            );

            // Show original size vs stored size
            if stats.original_bytes > 0 {
                println!("  Original size: {}", HumanBytes(stats.original_bytes));
                println!("  Storage used:  {}", HumanBytes(total_stored));
                if stats.original_bytes > total_stored {
                    let ratio = total_stored as f64 / stats.original_bytes as f64;
                    let saved_pct = (1.0 - ratio) * 100.0;
                    println!(
                        "  Compression:   {:.1}x ratio ({:.1}% saved)",
                        1.0 / ratio.max(0.001),
                        saved_pct
                    );
                } else {
                    let overhead_pct = ((total_stored - stats.original_bytes) as f64
                        / stats.original_bytes as f64)
                        * 100.0;
                    println!(
                        "  Compression:   none (stored size is {:.1}% above the original)",
                        overhead_pct
                    );
                }
            } else {
                println!("  Storage used: {}", HumanBytes(total_stored));
            }

            if self.verbose {
                println!(
                    "  Breakdown: loose: {}, packs: {}, chunks: {}, deltas: {}",
                    HumanBytes(stats.loose_bytes),
                    HumanBytes(stats.pack_bytes),
                    HumanBytes(stats.chunk_bytes),
                    HumanBytes(stats.delta_bytes)
                );
                if stats.pack_count > 0 {
                    println!("  Pack files: {}", stats.pack_count);
                }
                if stats.manifest_count > 0 {
                    println!("  Chunk manifests: {}", stats.manifest_count);
                }
                if let Some((bucket, count)) = &stats.largest_shard_bucket {
                    println!("  Largest shard directory: {} entries in {}", count, bucket);
                }

                let metrics = odb.metrics().await;
                println!("  Session writes: {}", metrics.total_writes);
                println!("  Session bytes: {}", metrics.bytes_written);
                println!("  Cache hits: {}", metrics.cache_hits);
                println!("  Cache misses: {}", metrics.cache_misses);
                if metrics.cache_hits + metrics.cache_misses > 0 {
                    let hit_rate = (metrics.cache_hits as f64
                        / (metrics.cache_hits + metrics.cache_misses) as f64)
                        * 100.0;
                    println!("  Cache hit rate: {:.2}%", hit_rate);
                }
            }
            println!();
        }

        // Branch statistics
        if self.branches || show_all {
            println!("{}", style("Branches:").bold());
            match refdb.list("heads").await {
                Ok(branches) => println!("  Local branches: {}", branches.len()),
                Err(_) => println!("  Local branches: 0"),
            }
            match refdb.list("remotes").await {
                Ok(remotes) => println!("  Remote branches: {}", remotes.len()),
                Err(_) => println!("  Remote branches: 0"),
            }
            match refdb.list("tags").await {
                Ok(tags) => println!("  Tags: {}", tags.len()),
                Err(_) => println!("  Tags: 0"),
            }
            println!();
        }

        // Commit statistics (real data from walking history)
        if self.commits || show_all {
            println!("{}", style("Commits:").bold());
            match self.compute_commit_stats(&odb, &refdb).await {
                Ok(stats) => {
                    if stats.total_commits > 0 {
                        println!("  Total commits: {}", stats.total_commits);
                        if let Some(first) = stats.first_commit_date {
                            println!("  First commit: {}", first.format("%Y-%m-%d"));
                        }
                        if let Some(last) = stats.last_commit_date {
                            println!("  Last commit: {}", last.format("%Y-%m-%d"));
                        }
                    } else {
                        println!("  No commits yet");
                    }
                }
                Err(_) => println!("  No commits yet"),
            }
            println!();
        }

        // File statistics (real data from HEAD tree)
        if self.files || show_all {
            println!("{}", style("Files:").bold());
            match self.compute_file_stats(&odb, &refdb).await {
                Ok(stats) => {
                    println!("  Tracked files: {}", stats.total_files);
                    if stats.media_files > 0 || stats.text_files > 0 {
                        println!("  Media files: {}", stats.media_files);
                        println!("  Text files: {}", stats.text_files);
                        if stats.other_files > 0 {
                            println!("  Other files: {}", stats.other_files);
                        }
                        if crate::media_meta::media_meta_enabled()
                            && !stats.media_by_category.is_empty()
                        {
                            println!("  By media type:");
                            let mut categories: Vec<(&String, &u64)> =
                                stats.media_by_category.iter().collect();
                            categories.sort_by(|a, b| b.1.cmp(a.1));
                            for (category, count) in categories {
                                println!("    {:8}: {}", category, count);
                            }
                        }
                    }
                }
                Err(_) => println!("  No files tracked"),
            }
            println!();
        }

        // Author statistics (real data from commit history)
        if self.authors || show_all {
            println!("{}", style("Authors:").bold());
            match self.compute_author_stats(&odb, &refdb).await {
                Ok(authors) => {
                    if authors.is_empty() {
                        println!("  No authors yet");
                    } else {
                        for author in authors.iter().take(10) {
                            println!(
                                "  {} <{}>: {} commit{}",
                                author.name,
                                author.email,
                                author.commit_count,
                                if author.commit_count == 1 { "" } else { "s" }
                            );
                        }
                        if authors.len() > 10 {
                            println!("  ... and {} more", authors.len() - 10);
                        }
                    }
                }
                Err(_) => println!("  No authors yet"),
            }
            println!();
        }

        // Compression statistics (from storage analysis)
        if self.compression || show_all {
            self.show_compression_stats(&storage).await?;
        }

        if !self.quiet {
            println!("{}", style("Repository is operational").green());
        }

        Ok(())
    }

    /// Compute storage statistics via the `StorageBackend` abstraction.
    ///
    /// Layout-agnostic and backend-agnostic: classifies every key returned by
    /// `list_objects("")` by its logical prefix (`chunks/`, `chunk-deltas/`,
    /// `manifests/`, `deltas/`, `packs/`; anything else is a bare-OID loose
    /// object). This replaced a v1 implementation that `walkdir`'d
    /// `.takewhale/{packs,objects}` directly and classified by an encoded
    /// filename prefix (`chunks__...`) — both directories moved under a
    /// per-repo namespace folder in layout v2, and pack files were *already*
    /// nested one level deeper than that code assumed even pre-v2
    /// (`base_path` config points at `.takewhale/objects`, so real pack files
    /// lived at `.takewhale/objects/packs/`, not `.takewhale/packs/` — the v1
    /// pack-count fix only worked in tests that hand-planted a pack file at
    /// the path the buggy code expected). Going through `list_objects`
    /// sidesteps both bugs and works for cloud backends too.
    async fn compute_storage_stats(
        &self,
        storage: &Arc<dyn StorageBackend>,
    ) -> Result<StorageStats> {
        let mut stats = StorageStats::default();
        let keys = storage.list_objects("").await.unwrap_or_default();

        let mut manifest_keys: Vec<String> = Vec::new();
        // (category, shard1) -> count, for the fanout diagnostic.
        let mut shard_buckets: HashMap<(String, String), u64> = HashMap::new();

        for key in &keys {
            let size = storage.head(key).await.unwrap_or(None).unwrap_or(0);

            let category = if key.starts_with("packs/") {
                stats.pack_count += 1;
                stats.pack_bytes += size;
                "packs"
            } else if key.starts_with("chunks/") {
                stats.chunk_count += 1;
                stats.chunk_bytes += size;
                "chunks"
            } else if key.starts_with("chunk-deltas/") {
                if !key.ends_with(".meta") {
                    stats.delta_count += 1;
                    stats.delta_bytes += size;
                }
                "chunk-deltas"
            } else if key.starts_with("deltas/") {
                if !key.ends_with(".meta") {
                    stats.delta_count += 1;
                    stats.delta_bytes += size;
                }
                "deltas"
            } else if key.starts_with("manifests/") {
                stats.manifest_count += 1;
                manifest_keys.push(key.clone());
                "manifests"
            } else {
                // Bare OID loose object (commits/trees/blobs).
                stats.loose_object_count += 1;
                stats.loose_bytes += size;
                "objects"
            };

            let hash_part = key.rsplit('/').next().unwrap_or(key);
            let hash_part = hash_part.strip_suffix(".meta").unwrap_or(hash_part);
            if hash_part.len() >= 2 {
                *shard_buckets
                    .entry((category.to_string(), hash_part[0..2].to_string()))
                    .or_insert(0) += 1;
            }
        }

        stats.largest_shard_bucket = shard_buckets
            .into_iter()
            .max_by_key(|(_, count)| *count)
            .map(|((cat, shard), count)| (format!("{cat}/{shard}"), count));

        // Read manifests to extract original file sizes (per-category
        // compression-ratio breakdown).
        for manifest_key in &manifest_keys {
            // On a keyed repo the stored manifest is sealed (DC-7). This loop
            // works from storage keys rather than OIDs, so it opens the bytes
            // with the same primitive `ObjectDatabase` uses rather than going
            // back through the ODB by OID.
            if let Ok(data) = storage.get(manifest_key).await
                && let Ok(plain) = takewhale_compression::open_at_rest(&data)
                && let Ok(manifest) = takewhale_versioning::ChunkManifest::from_bytes(&plain)
            {
                stats.original_bytes += manifest.total_size;

                let category = manifest
                    .filename
                    .as_deref()
                    .and_then(|f| std::path::Path::new(f).extension())
                    .and_then(|e| e.to_str())
                    .map(|ext| categorize_extension(ext))
                    .unwrap_or("other");
                let cat_entry = stats
                    .category_stats
                    .entry(category.to_string())
                    .or_insert((0, 0));
                cat_entry.0 += manifest.total_size;
                cat_entry.1 += 1;
            }
        }

        // Also add non-chunked (loose) original sizes — for loose objects we
        // don't know the original uncompressed size without decompressing,
        // so we only add original_bytes from manifests (chunked files).
        // The loose_bytes already represents their on-disk (compressed) size.

        Ok(stats)
    }

    /// Compute commit statistics by walking commit history from HEAD
    async fn compute_commit_stats(
        &self,
        odb: &ObjectDatabase,
        refdb: &RefDatabase,
    ) -> Result<CommitStats> {
        let mut stats = CommitStats::default();

        // Get HEAD commit OID
        let head_oid = self.resolve_head(refdb).await?;

        // Walk commit history
        let mut visited = HashSet::new();
        let mut queue = vec![head_oid];

        while let Some(oid) = queue.pop() {
            if visited.contains(&oid) {
                continue;
            }
            visited.insert(oid);

            // Read commit
            match Commit::read(odb, &oid).await {
                Ok(commit) => {
                    stats.total_commits += 1;

                    // Track date range
                    let commit_date = commit.author.timestamp;
                    match stats.first_commit_date {
                        None => stats.first_commit_date = Some(commit_date),
                        Some(first) if commit_date < first => {
                            stats.first_commit_date = Some(commit_date)
                        }
                        _ => {}
                    }
                    match stats.last_commit_date {
                        None => stats.last_commit_date = Some(commit_date),
                        Some(last) if commit_date > last => {
                            stats.last_commit_date = Some(commit_date)
                        }
                        _ => {}
                    }

                    // Add parents to queue
                    for parent in &commit.parents {
                        queue.push(*parent);
                    }
                }
                Err(_) => continue, // Skip unreadable commits
            }
        }

        Ok(stats)
    }

    /// Compute author statistics from commit history
    async fn compute_author_stats(
        &self,
        odb: &ObjectDatabase,
        refdb: &RefDatabase,
    ) -> Result<Vec<AuthorStat>> {
        let mut author_counts: HashMap<String, (String, String, u64)> = HashMap::new();

        // Get HEAD commit OID
        let head_oid = self.resolve_head(refdb).await?;

        // Walk commit history
        let mut visited = HashSet::new();
        let mut queue = vec![head_oid];

        while let Some(oid) = queue.pop() {
            if visited.contains(&oid) {
                continue;
            }
            visited.insert(oid);

            // Read commit
            if let Ok(commit) = Commit::read(odb, &oid).await {
                let key = format!("{}|{}", commit.author.name, commit.author.email);
                let entry = author_counts.entry(key).or_insert_with(|| {
                    (commit.author.name.clone(), commit.author.email.clone(), 0)
                });
                entry.2 += 1;

                // Add parents to queue
                for parent in &commit.parents {
                    queue.push(*parent);
                }
            }
        }

        // Convert to vec and sort by commit count
        let mut authors: Vec<AuthorStat> = author_counts
            .into_values()
            .map(|(name, email, count)| AuthorStat {
                name,
                email,
                commit_count: count,
            })
            .collect();
        authors.sort_by_key(|b| std::cmp::Reverse(b.commit_count));

        Ok(authors)
    }

    /// Compute file statistics from HEAD tree
    async fn compute_file_stats(
        &self,
        odb: &ObjectDatabase,
        refdb: &RefDatabase,
    ) -> Result<FileStats> {
        let mut stats = FileStats::default();

        // Get HEAD commit
        let head_oid = self.resolve_head(refdb).await?;
        let commit = Commit::read(odb, &head_oid).await?;

        // Walk tree recursively
        self.walk_tree_for_stats(odb, &commit.tree, &mut stats)
            .await?;

        Ok(stats)
    }

    /// Recursively walk tree to count files
    async fn walk_tree_for_stats(
        &self,
        odb: &ObjectDatabase,
        tree_oid: &Oid,
        stats: &mut FileStats,
    ) -> Result<()> {
        let tree = Tree::read(odb, tree_oid).await?;

        for entry in tree.iter() {
            if entry.is_tree() {
                // Recursively walk subdirectory
                Box::pin(self.walk_tree_for_stats(odb, &entry.oid, stats)).await?;
            } else {
                stats.total_files += 1;

                // Categorize by filename extension
                let name = entry.name.to_lowercase();
                let is_media = name.ends_with(".mp4")
                    || name.ends_with(".mov")
                    || name.ends_with(".avi")
                    || name.ends_with(".mkv")
                    || name.ends_with(".mp3")
                    || name.ends_with(".wav")
                    || name.ends_with(".flac")
                    || name.ends_with(".aac")
                    || name.ends_with(".ogg")
                    || name.ends_with(".jpg")
                    || name.ends_with(".jpeg")
                    || name.ends_with(".png")
                    || name.ends_with(".gif")
                    || name.ends_with(".webp")
                    || name.ends_with(".psd")
                    || name.ends_with(".tiff")
                    || name.ends_with(".raw")
                    || name.ends_with(".blend")
                    || name.ends_with(".fbx")
                    || name.ends_with(".obj")
                    || name.ends_with(".gltf")
                    || name.ends_with(".safetensors")
                    || name.ends_with(".parquet")
                    || name.ends_with(".npz")
                    || name.ends_with(".onnx")
                    || name.ends_with(".gguf");

                let is_text = name.ends_with(".txt")
                    || name.ends_with(".md")
                    || name.ends_with(".json")
                    || name.ends_with(".yaml")
                    || name.ends_with(".yml")
                    || name.ends_with(".toml")
                    || name.ends_with(".xml")
                    || name.ends_with(".csv")
                    || name.ends_with(".rs")
                    || name.ends_with(".py")
                    || name.ends_with(".js")
                    || name.ends_with(".ts")
                    || name.ends_with(".html")
                    || name.ends_with(".css");

                if is_media {
                    stats.media_files += 1;
                    // nosemgrep: rust.actix.path-traversal.tainted-path.tainted-path -- no fs access (extension only)
                    if let Some(ext) = Path::new(&name).extension().and_then(|e| e.to_str()) {
                        let category = categorize_extension(ext);
                        if category != "other" {
                            *stats
                                .media_by_category
                                .entry(category.to_string())
                                .or_insert(0) += 1;
                        }
                    }
                } else if is_text {
                    stats.text_files += 1;
                } else {
                    stats.other_files += 1;
                }
            }
        }

        Ok(())
    }

    /// Resolve HEAD to a commit OID
    async fn resolve_head(&self, refdb: &RefDatabase) -> Result<Oid> {
        let head = refdb.read("HEAD").await?;

        if let Some(target) = head.target {
            // Symbolic ref (e.g., refs/heads/main)
            let branch = refdb.read(&target).await?;
            branch
                .oid
                .ok_or_else(|| anyhow::anyhow!("Branch has no commit"))
        } else {
            // Detached HEAD
            head.oid
                .ok_or_else(|| anyhow::anyhow!("HEAD has no commit"))
        }
    }

    fn show_operation_stats(&self, storage_path: &std::path::Path) {
        use crate::progress::OperationStats;

        println!("{}", style("Recent Operations:").bold());

        // Load and display last pull
        match OperationStats::load_last_by_type(storage_path, "pull") {
            Ok(Some(stats)) => {
                let time_ago = chrono::Utc::now().signed_duration_since(stats.timestamp);
                let time_str = format_duration_ago(time_ago);
                println!("  Last pull: {} ({})", stats.summary(), time_str);
            }
            _ => println!("  Last pull: No history"),
        }

        // Load and display last push
        match OperationStats::load_last_by_type(storage_path, "push") {
            Ok(Some(stats)) => {
                let time_ago = chrono::Utc::now().signed_duration_since(stats.timestamp);
                let time_str = format_duration_ago(time_ago);
                println!("  Last push: {} ({})", stats.summary(), time_str);
            }
            _ => println!("  Last push: No history"),
        }

        // Load and display last branch switch
        match OperationStats::load_last_by_type(storage_path, "switch") {
            Ok(Some(stats)) => {
                let time_ago = chrono::Utc::now().signed_duration_since(stats.timestamp);
                let time_str = format_duration_ago(time_ago);
                println!("  Last branch switch: {} ({})", stats.summary(), time_str);
            }
            _ => println!("  Last branch switch: No history"),
        }

        println!();
    }

    async fn show_compression_stats(&self, storage: &Arc<dyn StorageBackend>) -> Result<()> {
        println!("{}", style("Compression:").bold());

        let stats = self.compute_storage_stats(storage).await?;
        let total_stored =
            stats.loose_bytes + stats.pack_bytes + stats.chunk_bytes + stats.delta_bytes;

        if total_stored == 0 {
            println!("  No compressed data yet");
            println!();
            return Ok(());
        }

        println!("  Algorithm: zstd (type-aware, store for pre-compressed)");
        println!("  Storage used: {}", HumanBytes(total_stored));

        // Show chunked file compression ratios from manifest data
        if stats.manifest_count > 0 && stats.original_bytes > 0 {
            if stats.original_bytes > stats.chunk_bytes {
                let ratio = stats.chunk_bytes as f64 / stats.original_bytes as f64;
                let space_saved = (1.0 - ratio) * 100.0;
                println!(
                    "  Chunked files: {} manifests, {} original → {} stored ({:.1}x, {:.1}% saved)",
                    stats.manifest_count,
                    HumanBytes(stats.original_bytes),
                    HumanBytes(stats.chunk_bytes),
                    1.0 / ratio.max(0.001),
                    space_saved,
                );
            } else {
                let overhead_pct = ((stats.chunk_bytes - stats.original_bytes) as f64
                    / stats.original_bytes as f64)
                    * 100.0;
                println!(
                    "  Chunked files: {} manifests, {} original → {} stored (+{:.1}% overhead)",
                    stats.manifest_count,
                    HumanBytes(stats.original_bytes),
                    HumanBytes(stats.chunk_bytes),
                    overhead_pct,
                );
            }

            // Per-category breakdown (sorted by original size descending)
            if !stats.category_stats.is_empty() {
                println!("  By file type:");
                let mut categories: Vec<(&String, &(u64, u64))> =
                    stats.category_stats.iter().collect();
                categories.sort_by_key(|b| std::cmp::Reverse(b.1.0));
                for (cat, (orig_bytes, file_count)) in &categories {
                    println!(
                        "    {:8}: {} files, {} original",
                        cat,
                        file_count,
                        HumanBytes(*orig_bytes),
                    );
                }
            }
        } else if stats.manifest_count > 0 {
            println!(
                "  Chunked files: {} manifests, {} stored",
                stats.manifest_count,
                HumanBytes(stats.chunk_bytes)
            );
        }

        println!();
        Ok(())
    }

    async fn output_prometheus(
        &self,
        storage: &Arc<dyn StorageBackend>,
        odb: &ObjectDatabase,
        refdb: &RefDatabase,
    ) -> Result<()> {
        let storage_stats = self.compute_storage_stats(storage).await?;
        let commit_stats = self
            .compute_commit_stats(odb, refdb)
            .await
            .unwrap_or_default();

        let total_bytes =
            storage_stats.loose_bytes + storage_stats.pack_bytes + storage_stats.chunk_bytes;
        let total_objects = storage_stats.loose_object_count + storage_stats.chunk_count;

        println!("# HELP takewhale_storage_bytes_total Total storage bytes");
        println!("# TYPE takewhale_storage_bytes_total gauge");
        println!("takewhale_storage_bytes_total {}", total_bytes);

        println!("# HELP takewhale_objects_total Total objects stored");
        println!("# TYPE takewhale_objects_total gauge");
        println!("takewhale_objects_total {}", total_objects);

        println!("# HELP takewhale_commits_total Total commits");
        println!("# TYPE takewhale_commits_total gauge");
        println!("takewhale_commits_total {}", commit_stats.total_commits);

        println!("# HELP takewhale_packs_total Pack files");
        println!("# TYPE takewhale_packs_total gauge");
        println!("takewhale_packs_total {}", storage_stats.pack_count);

        println!("# HELP takewhale_chunks_total Chunks stored");
        println!("# TYPE takewhale_chunks_total gauge");
        println!("takewhale_chunks_total {}", storage_stats.chunk_count);

        Ok(())
    }

    async fn output_machine(
        &self,
        storage: &Arc<dyn StorageBackend>,
        odb: &ObjectDatabase,
        refdb: &RefDatabase,
    ) -> Result<()> {
        let s = self.compute_storage_stats(storage).await?;
        let commits = self
            .compute_commit_stats(odb, refdb)
            .await
            .unwrap_or_default();
        let authors = self
            .compute_author_stats(odb, refdb)
            .await
            .unwrap_or_default();
        let files = self
            .compute_file_stats(odb, refdb)
            .await
            .unwrap_or_default();
        let total_bytes = s.loose_bytes + s.pack_bytes + s.chunk_bytes + s.delta_bytes;
        crate::output::emit_ok(&StatsReport {
            total_bytes,
            original_bytes: s.original_bytes,
            compression_ratio: (s.original_bytes > 0 && total_bytes > 0)
                .then(|| s.original_bytes as f64 / total_bytes as f64),
            loose_objects: s.loose_object_count,
            chunks: s.chunk_count,
            deltas: s.delta_count,
            pack_files: s.pack_count,
            commits: commits.total_commits,
            first_commit_time: commits.first_commit_date.map(|d| d.timestamp()),
            last_commit_time: commits.last_commit_date.map(|d| d.timestamp()),
            local_branches: refdb.list("heads").await.unwrap_or_default().len() as u64,
            remote_branches: refdb.list("remotes").await.unwrap_or_default().len() as u64,
            tags: refdb.list("tags").await.unwrap_or_default().len() as u64,
            files: files.total_files,
            media_files: files.media_files,
            authors: authors
                .iter()
                .map(|a| StatsAuthorReport {
                    name: a.name.clone(),
                    email: a.email.clone(),
                    commits: a.commit_count,
                })
                .collect(),
        })
    }

    async fn output_json(
        &self,
        storage: &Arc<dyn StorageBackend>,
        odb: &ObjectDatabase,
        refdb: &RefDatabase,
    ) -> Result<()> {
        let storage_stats = self.compute_storage_stats(storage).await?;
        let commit_stats = self
            .compute_commit_stats(odb, refdb)
            .await
            .unwrap_or_default();
        let author_stats = self
            .compute_author_stats(odb, refdb)
            .await
            .unwrap_or_default();
        let file_stats = self
            .compute_file_stats(odb, refdb)
            .await
            .unwrap_or_default();

        // Get branch counts
        let local_branches = refdb.list("heads").await.unwrap_or_default().len();
        let remote_branches = refdb.list("remotes").await.unwrap_or_default().len();
        let tags = refdb.list("tags").await.unwrap_or_default().len();

        let total_bytes = storage_stats.loose_bytes
            + storage_stats.pack_bytes
            + storage_stats.chunk_bytes
            + storage_stats.delta_bytes;

        let json = serde_json::json!({
            "storage": {
                "total_bytes": total_bytes,
                "original_bytes": storage_stats.original_bytes,
                "loose_bytes": storage_stats.loose_bytes,
                "pack_bytes": storage_stats.pack_bytes,
                "chunk_bytes": storage_stats.chunk_bytes,
                "delta_bytes": storage_stats.delta_bytes,
                "loose_objects": storage_stats.loose_object_count,
                "pack_files": storage_stats.pack_count,
                "chunks": storage_stats.chunk_count,
                "deltas": storage_stats.delta_count,
                "manifests": storage_stats.manifest_count,
                "largest_shard_bucket": storage_stats.largest_shard_bucket.as_ref().map(|(b, c)| serde_json::json!({"bucket": b, "count": c}))
            },
            "commits": {
                "total": commit_stats.total_commits,
                "first_date": commit_stats.first_commit_date.map(|d| d.to_rfc3339()),
                "last_date": commit_stats.last_commit_date.map(|d| d.to_rfc3339())
            },
            "branches": {
                "local": local_branches,
                "remote": remote_branches,
                "tags": tags
            },
            "files": {
                "total": file_stats.total_files,
                "media": file_stats.media_files,
                "text": file_stats.text_files,
                "other": file_stats.other_files
            },
            "authors": author_stats.iter().map(|a| serde_json::json!({
                "name": a.name,
                "email": a.email,
                "commits": a.commit_count
            })).collect::<Vec<_>>()
        });

        println!("{}", serde_json::to_string_pretty(&json)?);

        Ok(())
    }
}
