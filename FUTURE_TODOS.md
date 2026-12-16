# FUTURE_TODOS.md

Consolidated and **priority-ordered** registry of planned features, code-level TODOs, and
known limitations for Takewhale. Items are sourced from documentation and source code;
each entry cites the file it was verified against.

> Last updated: 2026-11-02 | v0.7.0-rc.1 | Every open item re-verified against code on this date.
> Closed items (6, 16, 21-24, 26, 27, 29, 32, 33, 34, 37, 38, 41) were removed; their record is in CHANGELOG.md and git history.
> Item 45 added 2026-12-01 (v0.8.0-rc.1 GA follow-ups, GitHub #112-#118); the other items were not re-verified on that date.

**Priority levels:**
- **P0** — Quick win or active blocker — ≤1 day effort, implement immediately
- **P1** — High impact, near-term — 1-2 weeks, next milestone target
- **P2** — Medium impact or complex — 2-6 weeks, planned but not urgent
- **P3** — Low priority / long-term — deferred until triggered by demand

## Quick Reference — Priority Matrix

| # | Item | Priority | Effort | Blocks / Enables |
|---|------|----------|--------|-----------------|
| 2 | HTTP/3 via reqwest feature flag | **P3** | 1 day | When reqwest `http3` stabilizes (~2026 Q4) |
| 3 | Git migration tooling (rewrite filter/install/track) | **P3** | 2-3 wk | Crate deleted in `c5d0a23`; rewrite, not re-integration. The SaaS readiness review ranks a Git LFS importer as roadmap Phase 1: re-prioritize when started |
| 4 | `takewhale://` URL scheme | **P3** | 1 day | Post-HTTP/3 adoption |
| 5 | Differential checkout (only changed files) | **P3** | 1-2 wk | 70% branch switch latency reduction |
| 7 | Pack file format documentation | **P3** | 0.5 day | Book completeness |
| 8 | TOML-configurable similarity thresholds | **P3** | 0.5-3 day | User tunability; ~32 values across 2 tables, not 3 |
| 9 | Windows ARM64 native binaries | **P3** | — | Blocked on GitHub runner availability |
| 10 | macOS Metal GPU acceleration | **P3** | 2-3 wk | Apple Silicon image processing |
| 11 | Security / Audit enhancements (v0.3.0+) | **P3** | — | Compliance, SIEM |
| 12 | GA knob-policy execution (remove/keep each `TAKEWHALE_*` knob) | **P1** (at GA) | 1 day | `docs/next-set/knob-policy.md` is the decision record (gitignored, local-only) |
| 13 | SSO integration, multi-region, Web UI (v1.0.0) | **P3** | — | Enterprise features |
| 14 | FBX Objects-descending walker (or delete walker at GA) | **P3** | 1-2 wk | Fair trial closed 2026-07-07: top-level cuts ≈ CDC (+0.003pp) |
| 15 | EXR structure-aware chunking | **P3** | 3-5 days | Needs real EXR fixtures first (creating them requires the `exr` crate) |
| 17 | Video pHash (keyframe extract + image_hasher) | **P3** | 1-2 wk | No viable video-phash crate (verified 2026-07-07) |
| 18 | Cross-process chunk-delta write lock | **P3** | 2-3 days | In-process race fixed 2026-07-07; multi-process writers to one local repo could still race (CLI never does this) |
| 19 | phash.idx compaction | **P3** | 0.5 day | Append-only today; only matters >1M entries (~16 MB) |
| 20 | PSD spot-color channel parse failure | **P3** | Unscoped (needs upstream fix or crate swap) | `psd` crate 0.3.5 errors "invalid channel id 3" on PSDs with a spot-color channel; found 2026-07-10, M5b |
| 25 | Truth-up the prose in `book/src/cli/` (39 pages) | **P3** (partial) | 1-2 days | Mechanical claims swept v0.4.0. **Narrative behavioural prose across the 39 pages is still unswept.** See the Known Limitations row |

---

## P3 — Low Priority / Long-Term

### 2. HTTP/3 Support via reqwest Feature Flag
*Source: protocol R&D analysis 2026-03; `crates/takewhale-protocol/src/streaming.rs`*

**Trigger**: reqwest `http3` feature hitting stable/production-ready (~2026 Q3-Q4).

Zero code changes needed beyond a feature flag:
```toml
# crates/takewhale-protocol/Cargo.toml
[features]
http3 = ["reqwest/http3"]
```

reqwest handles QUIC/HTTP/3 negotiation internally via Alt-Svc discovery. Recommended
deployment: **Caddy** reverse proxy in front of Axum for HTTP/3 termination — Axum keeps
speaking HTTP/2, Caddy handles QUIC.

Native HTTP/3 in the server (using `h3` + `quinn`) should only be pursued if `h3` reaches
1.0 and Caddy becomes a bottleneck. Effort: **1 day** (when triggered).

---

### 3. Git Migration Tooling (rewrite `filter`/`install`/`track` from scratch)
*Source: `c5d0a23` (2026-07-29) — corrected 2026-08-26*

**The `takewhale-git` crate no longer exists.** Earlier revisions of this entry said it
"remains in the workspace and compiles independently" — it was deleted in `c5d0a23`, and
not for being merely unused. `FilterDriver::clean` read a file from stdin, hashed it, wrote
a pointer to stdout and **never stored the content anywhere** (a "NOTE: Object storage
integration pending" comment sat in the gap), then logged success. Installed as the git
filter its own README documented, it would have destroyed every file it touched while
reporting that it had worked.

So this is a **from-scratch rewrite, not a re-integration**, and the deleted code must not
be resurrected as a starting point. Two things also depend on it staying gone: deleting it
removed `git2` and `openssl-sys` from the dependency graph entirely (it was the only path
in, via git2's vendored-openssl), which retired RUSTSEC-2026-0183/-0184 from the
`.cargo/audit.toml` ignore list and made `deny.toml`'s `openssl-sys` ban enforceable
instead of pre-broken. Re-adding a git2-based importer re-opens all of that.

Git/git-LFS import is currently documented as **unsupported**, which is a decision rather
than an omission — Takewhale is a standalone VCS for media.

Trigger: user requests for git/git-LFS → Takewhale migration tooling. **Update 2026-10-26:**
The SaaS readiness review makes a one-way Git LFS importer roadmap Phase 1 (the
on-ramp for LFS users), so this trigger is effectively met once that phase starts. Effort: **2-3 weeks**
(rewrite + a dependency path that does not reintroduce openssl).

---

### 4. `takewhale://` URL Scheme
*Source: protocol R&D analysis 2026-03*

A native `takewhale://` URL scheme for brand identity, post-HTTP/3 adoption. Maps to
`https://` or `quic://` internally. Effort: **1 day** (low value until HTTP/3 is live).

---

### 5. Differential Checkout (Tree-Diff, Not Per-File Hashing)
*Source: `crates/takewhale-versioning/src/checkout.rs` — verified 2026-08-26*

**Partly done already.** Earlier revisions said branch switching "rewrites all files even
if only a subset changed" — it does not. `checkout_entry_differential`
(`checkout.rs:152`) stats the on-disk file, compares size against
`odb.get_object_size`, then compares a full `Oid::from_file` hash, and skips the write when
they match. `branch.rs:650` reaches it via `checkout_commit` → `checkout_tree_optimized`
→ `checkout.rs:577`, so an ordinary branch switch already avoids rewriting unchanged files.

What remains is the cost the skip does **not** avoid: every path in the target tree is still
visited, stat'd and fully hashed. A real tree diff would compare the source and target trees
and never visit an unchanged path at all. The **~70% reduction** (496ms → ~150ms, medium
repos) claimed here was measured against the pre-skip behaviour, so it is **stale as an
estimate** — re-baseline before scoping.

Requires a tree diff engine in `takewhale-versioning`. Effort: **1-2 weeks**.

---

### 7. Pack File Format Documentation
*Source: `book/src/reference/file-formats.md`, `crates/takewhale-versioning/src/pack.rs` — verified 2026-10-26*

Packs are live: pack format v3 with a chunk index and trailing BLAKE3 checksum
(`pack.rs`), stored at `packs/<p0:2>/<pack_oid>`. The book lists that path in the storage
layout but does not document the pack's internal format (header, entries, index,
trailer). Effort: **0.5 day**.

---

### 8. TOML-Configurable Similarity Thresholds
*Source: `book/src/guides/performance.md` §Delta Encoding — pointer corrected 2026-08-26*

**Not in `smart_compressor.rs`** — earlier revisions of this entry (and the book passage it
cites) named that file; there is no such file, and the `smart_compressor/` module that
replaced it holds no similarity threshold at all. The thresholds live in **two independent
tables**:

- `crates/takewhale-versioning/src/similarity.rs` — `get_similarity_threshold(filename)`,
  a 19-arm extension match (`ai`/`pdf`/`psd` → 0.15, office → 0.20, text → 0.85, config →
  0.95, images → 0.70, video → 0.50, `blend` → 0.40, `hip` → 0.35, NLE projects → 0.25, …),
  defaulting to `MIN_SIMILARITY_THRESHOLD`.
- `crates/takewhale-versioning/src/odb/mod.rs` — `delta_ratio_threshold(codec, chunk_type)`,
  keyed on codec rather than extension (ProRes/DNxHR/J2K/raw → 0.60, subtitles/metadata →
  0.90, default 0.80).

The three config keys previously planned here cover only 3 of those ~32 values, so exposing
them alone would leave most of the surface still hardcoded and split the source of truth
across a config file and two match arms. Decide first whether the config surface is
per-extension, per-codec, or a single global scale factor.

Effort: **0.5 day** for the three-key subset as originally scoped; **2-3 days** to expose
both tables coherently.

---

### 9. Windows ARM64 Native Binaries
*Source: `book/src/installation/windows-arm64.md`*

Blocked on GitHub Actions native ARM64 Windows runner availability. Currently, x64 binary
runs via Windows ARM emulation at reduced performance.

---

### 10. macOS Metal GPU Acceleration
*Source: `book/src/installation/macos-arm64.md:88`*

GPU-accelerated image processing via Apple Metal for Apple Silicon builds. No concrete
implementation plan yet. Effort: **2-3 weeks** (research + implementation).

---

### 11. Security / Audit Enhancements (v0.3.0+)
*Source: `crates/takewhale-security/src/audit.rs`*

| Enhancement | Description |
|---|---|
| Async Audit Writer | Non-blocking audit log writes |
| Log Rotation | Built-in log rotation support |
| SIEM Integration | Native connectors for Splunk, ELK, etc. |
| Audit Retention | Configurable retention policies |

---

## Release Milestones

### Unscheduled — carried over from the old v0.3.0 plan
None of these shipped in v0.3.0–v0.6.0. Checked 2026-10-26.
- `takewhale diff` with media-aware visual diffing (image pixel diff, audio waveform)
- Conflict markers for PSD/Blend/FBX with editor integrations
- Shallow clone (`--depth N`) for large repositories (no `--depth` flag on `clone`)
- `takewhale migrate` — import from Git-LFS repositories *(see item 3)*
- Chocolatey and Homebrew: manifests exist in `packaging/chocolatey` and
  `packaging/homebrew`; publication to the public feeds is not verified
- Official VS Code extension (file status, staging UI)

### v1.0.0 — Production-Grade Enterprise Features
- Stable API and wire protocol (v1 guarantee)
- SSO integration (OIDC/SAML) for enterprise auth
- Multi-region active-active replication
- Audit log export (compliance — SOC 2, GDPR)
- Plugin system for custom media type handlers
- Web UI for repository browsing and review workflows
- Commercial support tiers

---

## Known Limitations

| # | Priority | Area | Description | Source |
|---|----------|------|-------------|--------|
| 2 | P3 | **HTTP/3** | reqwest `http3` feature not yet stable | R&D 2026-03 |
| 3 | P3 | **Git migration CLI** | `takewhale-git` deleted in `c5d0a23` (its clean filter destroyed file content); git/git-LFS import documented unsupported | `c5d0a23` |
| 4 | P3 | **`takewhale://` scheme** | No native URL scheme; uses `http://` | R&D 2026-03 |
| 5 | P3 | **Differential checkout** | Unchanged files already skipped by hash; every path still visited + hashed, no tree diff | `checkout.rs:152` |
| 7 | P3 | **Pack file docs** | Pack v3 internal format (header, entries, index, trailer) not documented; only the `packs/` path is | `file-formats.md`, `pack.rs` |
| 8 | P3 | **Similarity thresholds** | Hardcoded in `similarity.rs` (19 arms) + `odb/mod.rs` (`delta_ratio_threshold`), not configurable via `config.toml` | `similarity.rs` |
| 9 | P3 | **Windows ARM64** | No native pre-built binary; x64 emulation works but slower | `windows-arm64.md` |
| 10 | P3 | **Metal GPU** | No GPU-accelerated image processing on Apple Silicon | `macos-arm64.md:88` |
| 11 | P3 | **SIEM / audit** | No Splunk/ELK connectors; SOC 2/GDPR export is v1.0.0 | `audit.rs` |
| 14 | P3 | **FBX structure chunking** | Top-level EndOffset walker ≈ CDC (Objects node holds ~98% of bytes); beating CDC needs an Objects-descending walker | fair trial 2026-07-07 |
| 15 | P3 | **EXR chunking** | No structure-aware chunking; blocked on real EXR fixtures | plan 2026-07-07 |
| 17 | P3 | **Video pHash** | No perceptual delta-base nomination for video; no viable crate | R&D 2026-07-07 |
| 18 | P3 | **Cross-process delta lock** | Chunk-delta cycle guard is per-process; concurrent multi-process writers to one local repo could still race | fix 2026-07-07 |
| 20 | P3 | **PSD spot-color channels** | `psd` crate 0.3.5 errors `"invalid channel id 3"` on PSDs with a spot-color channel; falls back to generic chunking, no crash/data-loss | found 2026-07-10, M5b |
| 28 | P1 | **Loopback stall (S0) unexplained; strongest candidate refuted** | Campaign ga49 stalled on `GET /info/refs` with the server reporting `accepted` 4->9 while `routed` stayed frozen at 13 and `idle_s` reached 699 — five TCP connections arrived, none reached the router. **Worker starvation by `get_refs` is REFUTED by measurement** (v0.4.0 P0.5): a single `/info/refs` costs ~908ms over 4000 refs, yet `/health` is served promptly with six of them in flight on a 2-worker runtime. `refdb.read(..).await` sits inside the walk loop, so the handler yields on every ref — the blocking is real but too fine-grained to starve anything. Guard test: `crates/takewhale-server/tests/info_refs_does_not_block_runtime.rs`; do NOT "fix" that walk with `spawn_blocking` expecting a stall to vanish, the test passes either way. Also eliminated by inspection: stale pooled connections — `axum::serve` has no HTTP builder config and no timeout layer, so the server has no idle keep-alive timeout. Still open: Windows ephemeral-port/TIME_WAIT pressure (untested), hyper connection-task scheduling, and the CLI single-worker runtime (`takewhale-cli/src/main.rs:440`) as a CLIENT-side cause — the refutation is server-side only and says nothing about ga47's 65 client `send()` failures. **Status 2026-10-26:** not seen in any campaign since 2026-10-15 (ga-video1, ga-050rc1-1..4, ga-060rc1-1..2). Absence of evidence, not a fix; no change aimed at it has landed. | open, intermittent |
| 31 | P3 | **A8 disk-full passes, but a normal campaign still skips it** | **Run and passing as of 2026-09-11** — the first execution in the project's history. Under an elevated shell, `takewhale add` of a 55MB incompressible fixture into a repo on a 100MB NTFS volume fails with `Store chunk: There is not enough space on the disk. (os error 112)`, exit 1 and no panic; `fsck` immediately after reports PERFECT with the pre-existing commit intact, and a subsequent add + commit + fsck is PERFECT. Three setup faults had to be cleared to get there, each invisible until the drill actually ran: a 150MB fixture on a 100MB volume (fixed to 55MB with the invariant `fixtureMB < usable AND 2*fixtureMB > usable` documented in place); an absolute path passed to `New-SandboxRepo`, which resolves names under `work/`, so `Join-Path` threw before diskpart's volume was used; and a clean-`fsck` assertion on a repo with no commits, where `takewhale init` leaves HEAD pointing at a `refs/heads/main` that does not exist yet and `Test-QaFsckClean` substring-matches the resulting warning on "missing". **What remains a limitation:** `diskpart attach vdisk` needs admin and there is no non-elevated equivalent on Windows, so the drill still SKIPs in any campaign started from a normal shell — the coverage exists but is not automatic. To exercise it: `Start-Process powershell -Verb RunAs`, then `$env:MG_QA_DRILLS='A8'; .\07_abuse.ps1`. | v0.4.0, run under elevation |
| 30 | P2 | **R-SEND2: transport retry for `send_with_rate_limit_retry` — audited, NOT implemented** | `send_with_rate_limit_retry` (`client/mod.rs:835`) retries ONLY 429; `let resp = make().await?` propagates a transport error on the first attempt across all **46** call sites. The mechanism already exists and is proven — `send_idempotent_pack_request` (`pack_builder.rs:86`), which wraps it with a wall-clock budget and whose doc comment already states the safety rule. So the work is CLASSIFICATION, not construction. Audit by HTTP verb: **GET x8** (browse:68, pull:451/573/729/749/885/1242/1341) — inherently idempotent, zero classification risk. **PUT x11** (escrow:109, push:675/703/1326/1397/1500/1549/2220/2292/2378/2424) — content-addressed keys, so a re-PUT of the same bytes is idempotent by construction. **POST x19 — CONTAINS UNSAFE MEMBERS, do not blanket-retry**: `mod.rs:1010` is `POST /refs/update`, an `old_oid` compare-and-swap where a transport error cannot distinguish "never arrived" from "applied, response lost" — retrying fails the CAS and reports a spurious conflict; `locks.rs:45` `POST /locks` is an acquire. Others in that group ARE safe (`mpu/abort` is idempotent, `chunks/check` is a read-only query despite the verb) but each needs individual judgement. **8 more** call sites are indirect (generic wrappers in `mod.rs`, `push.rs:379`) and need tracing to their real verb. **Not implemented because QA phase A7 asserts a CLEAN FAILURE on some of these paths and A7 cannot be run outside the campaign harness.** One misclassification is a correctness bug that appears only under transport failure — invisible in normal testing, surfacing in a campaign. Suggested order when picked up: GET subset first (provably safe), then PUT, then POST individually, running A7 between each. | v0.4.0, needs A7 |
| 35 | P3 | **Re-encoded video dedups at ~0%, and that is inherent — do not file it as a chunking bug** | Established by code read 2026-09-14. Takewhale dedups **byte-identical and byte-shifted** content: a re-commit is 100%, and a trim, append or mid-file edit is handled well because that is what CDC exists for. A **re-encode is none of those**. Different quantisation decisions from the first frame mean every subsequent byte differs, so no CDC cut point lands in the same place with the same content and no chunk hash matches. No chunking strategy recovers this — the bytes genuinely are not the same. **Two mechanisms that look like they should help, and do not:** (1) delta encoding runs, but its similarity detector hashes a handful of fixed-size byte samples (`similarity.rs:246`), and two encodes of the same footage share no byte-level samples, so no base is ever selected — and a delta between two encodes would be as large as the content anyway; (2) a `perceptual_hash` field on `ContentChunk` that was never set or read has since been deleted (verified 2026-10-26); perceptual hashes exist only for still images in `takewhale-media` (`image.rs`). **Real re-encode dedup is a different feature**: frame- or GOP-level content addressing, decoding both sides to compare, format-specific and large. Consistent with [[G0]]: ~26.5% is the measured pipeline ceiling and the 46.4% figure in the planning docs is an optimistic synthetic number (real creative-save corpora land 5-25%). | documented limitation, not scheduled |
| 36 | P2 | **Format-aware container chunking is skipped above 100 MB for MKV/WebM/AVI and 3D formats** | **MP4/MOV are no longer affected:** since 0.5.0-rc.1 they are chunked on frame boundaries at any size by a streaming planner (`mp4_stream::Mp4Plan`, `chunker.rs:277-281`), checked before the cap. The rest of this row applies to the other structure-parsed formats: files with a structure parser (`mkv/webm/avi`, plus the 3D formats) only get the walker when they are **≤ `TAKEWHALE_CONTAINER_CHUNK_CAP_MB`, default 100 MB** (`chunker.rs:479`). Above that they fall back to plain `StreamCDC` with no structural awareness at all — so a 4 GB master, which is the normal case for this product, never gets `ftyp`/`moov`/`mdat` split onto their own boundaries. **The cap is deliberate, not an oversight**, and the reason is documented in place (`chunking/mod.rs:292-301`): the walkers accumulate every `ContentChunk` — each owning a `Vec<u8>` copy of its bytes — into one `Vec` before forwarding any of them, and `fill_coverage_gaps` re-sorts that whole `Vec`, so peak heap scales with file size. **The upgrade path is already written down there**: make `fill_coverage_gaps` track a running cursor instead of re-scanning, then thread a channel sender through the walkers so chunks stream out as found, which removes the cap entirely. **Measure before assuming it pays**: CDC already handles shifted content, so the win is limited to metadata-only edits and container re-wraps where atom alignment matters — quantify that on a real corpus before spending the refactor. Note this is NOT a fix for item 35; re-encodes stay at ~0% either way. | open |
| 42 | P3 | **gc audit leftovers (2026-10-26), low risk** | Found by the gc audit that fixed the read-error and repack-name bugs; not fixed because each needs an unusual setup. (1) No lock between two gc processes on one repo: auto-gc never repacks and the grace period protects fresh objects, but two explicit runs still race. (2) Legacy `repack` (loose objects into `packs/pack-<hash>.pack`) deletes loose copies right after the `put`, without reading the pack back; `LocalBackend::put` is atomic, so only a pack-writer bug would bite. (3) A lightweight tag that points straight at a tree is walked as a commit, so its files are not protected; the CLI only tags commits today. | open |
| 39 | P3 | **Stream cuts on pathological PDF/ZIP layouts** | `chunking/stream_cuts.rs`: a file with thousands of tiny streams yields tiny segments. Segments under 64 KiB are merged; confirm the merge bound holds for adversarial layouts. Index size and speed only. | open, from the 0.6.0 final review |
| 40 | P3 | **safetensors header held in memory up to 100 MB** | `chunking/safetensors_stream.rs` (`MAX_HEADER`). Memory only. | open, from the 0.6.0 final review |
| 43 | P2 | **Cross-platform alignment (audit 2026-11-03).** Fixed for v0.7.0-rc.1: key-file owner-only ACL on Windows (CLI checked the result nowhere; server did nothing), stat-cache file identity on Windows (NTFS tunnelling), server graceful shutdown on Windows close/logoff/shutdown, `install.ps1` on ARM64. **Still open:** (a) `repo.rs:510` config-credential permission warning is Unix-only; (b) Windows checkout writes a symlink as a plain file without Developer Mode, and a later commit records it as a file; (c) `add` on Windows always records mode 0644, so +x cannot be set from Windows (needs `add --chmod=+x`); (d) keyring unavailable on headless Linux (no D-Bus) falls back silently, should warn once; (e) `commit` editor launch fails when `$EDITOR` has arguments (`code --wait`), all OSes; (f) CI: clippy, MSRV and coverage run on Ubuntu only, so `cfg(windows)` / `cfg(target_os = "macos")` code is never linted; Linux aarch64 tests never run (cross build only); (g) `install.sh` does not detect musl (Alpine); (h) the QA harness is PowerShell-only, so Linux and macOS behaviour is covered by Rust tests alone. | audit 2026-11-03 |
| 44 | P2 | **Follow-ups from the v0.7.0-rc.1 GA (2026-11-03)** | (a) **Server builds a full pack per clone, with no sharing.** In campaign `20261103-ga-070rc1-8` all 16 concurrent MinIO clones timed out at 300 s while the server spent 2.5-3 min per clone collecting the same 8,576 objects, on a machine with 2.3 GB free. The standalone `10_scale` rerun passed 16/16. Measure server time and memory per concurrent clone before choosing between pack reuse and a bound on concurrent pack builds. (b) **QA harness: an empty clone directory raises ERROR, not False.** `S1-concurrency-clones-converge` passed `$null` to `Compare-Object`; the gate must report a failed comparison. (c) **S4 does not measure server memory** (`serverPrivate=n/a`); the client side peaked at 568 MB against a 1,536 MB gate. (d) Measure the `add` delta-base cache (230-390 MB) before shrinking it. | open |
| 45 | P2 | **Follow-ups from the v0.8.0-rc.1 GA (2026-12-01)** | Found by the reviews of the GA fix wave; none blocked the release. #112 `verify_object_integrity` cannot see chunks that live only in a cloud pack, so `repair_remote` with eviction can flag healthy data (highest); #113 `load_jsonl_index` replaces the repo's pack index instead of merging; #114 no cap on pack entry length or decompressed size; #115 browse download cannot serve packed chunks; #116 password/input prompts give a bare "not a terminal"; #117 `video_roundtrip` does not gate on fsck; #118 a 2 s test budget flakes under load. | open, GitHub #112-#118 |
| 25 | P3 | **`book/src/cli/` prose — mechanically swept, narrative still unswept** | Four mechanical axes now verified across all 39 pages: (1) all 12 cited `TAKEWHALE_*` variables exist in code; (2) config-section and repo-path claims; (3) claimed output lines checked against string literals in `crates/`; (4) every documented subcommand maps to a clap variant (10 pages with a synopsis, 0 missing). **Two real fabrications found and fixed, both the same root cause — git's behaviour documented as takewhale's:** `add.md`/`quickstart.md` showed `On branch main` where the binary prints `On branch: main` (`status.rs:343`), and `bisect.md` claimed state lived in `.takewhale/BISECT_HEAD`, `BISECT_LOG` and `BISECT_TERMS` — git's files, none of which exists here; takewhale uses a single JSON `.takewhale/BISECT_STATE` (`bisect.rs:595`) deleted on reset (`bisect.rs:320`). **What remains is narrative behavioural prose** — descriptions of what a command *does* — which no mechanical check reaches and which `13_docs` cannot gate, since it compares flag tokens against the binary's own help output only. The `stats.md` "Storage Backend Statistics" block noted here earlier is gone (verified 2026-10-26). | partial, v0.4.0 |


## Parked: QUIC/UDP relay transfer (2026-10-26)

A Signiant-class data plane: central control plane plus QUIC relay nodes near the studio.
Parked behind a gate: it must beat the current presigned HTTPS path by at least 1.5x on a
real fat-WAN link before any build. Resume when a trial studio reports transfer pain on a
long-haul link. Relates to item 2 (HTTP/3), which is a much smaller change.

## Container savings: parked (2026-10-22)

Measured during the v0.6.0-rc.1 container-savings work and not shipped.

- **Preflate reversible deflate recompression**: large savings on gzip, `.npz`, gzip `.blend` and some PDFs, but checkout was 12-336x slower. Only workable path found: keep HEAD raw and store history transformed.
- **Bit-exact zstd re-encode of Figma/Blender**: works with pinned libzstd 1.5.0 or 1.5.2-1.5.6, but needs a second vendored libzstd.
- **128 KiB creative chunk size**: Figma -30%, but large Illustrator +34% on a real repo.
- **Tensor delta-depth cap and folded multi-hop XP decoder**: no gain on a real repo.
- **Post-GA candidate**: `.prproj` (single gzip XML stream) preflate spike; needs real Premiere saves.
- After Effects, Premiere and DaVinci (`.aep`, `.prproj`, `.drp`) are handled generically (zstd + FastCDC + delta for files of 10 MB or more) and unmeasured.
