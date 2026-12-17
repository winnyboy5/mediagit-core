# FUTURE_TODOS.md

Consolidated and **priority-ordered** registry of planned features, code-level TODOs, and
known limitations for Takewhale. Items are sourced from documentation and source code;
each entry cites the file it was verified against.

> Last updated: 2026-12-17 | MediaGit renamed to Takewhale (branch `feat/takewhale-rename`, PR #179) | Every open item re-verified against code on 2026-11-02.
> 2026-12-17: items 48-50 added from the rename (logo artwork, cloud test buckets, Windows init timing, V-02 image budget). The qa-live S-08/L-07 server picker bug found the same day is fixed in `b164f5f`.
> 2026-12-02 cleanup: items 43 (a, c, d, e, f, g) and 44 (b) re-checked in code and still open; item 46 added (0.9.0-rc.1 work);
> the Known Limitations table no longer repeats the items that have their own section; the packaging line follows the 2026-11-24 decision.
> Closed items (5, 6, 16, 21-24, 26, 27, 29, 32, 33, 34, 37, 38, 41) were removed (5 on 2026-12-02: branch switch, rebase and the worktree guard use `checkout_diff`, which compares tree OIDs and writes only changed paths); their record is in CHANGELOG.md and git history.

**Priority levels:**
- **P0** — Quick win or active blocker — ≤1 day effort, implement immediately
- **P1** — High impact, near-term — 1-2 weeks, next milestone target
- **P2** — Medium impact or complex — 2-6 weeks, planned but not urgent
- **P3** — Low priority / long-term — deferred until triggered by demand

## Quick Reference — Priority Matrix

| # | Item | Priority | Effort | Blocks / Enables |
|---|------|----------|--------|-----------------|
| 48 | Rename leftovers: logo and icon artwork still draw the MediaGit "M"; cloud test buckets keep `mediagit-*` names | **P1** (before release) | 1-2 days + design | Brand consistency of the 0.9.0 desktop app; see Open items |
| 49 | `test_init_performance` slow on Windows after the rename (1299 ms, then 669 ms, budget 500 ms) | **P2** | 0.5 day | Pre-push hook reliability on Windows; see Open items |
| 50 | qa-live V-02 BUG-001 image staging budget runs on a 5-image corpus | **P3** | 0.5 day | An honest red/green on the 40 ms per image budget; see Open items |
| 47 | Move a repository to another server from the desktop app | **P3** | 2-4 days | Several local servers since 0.9.0; see Open items |
| 46 | 0.9.0-rc.1: installer PATH, user-wide author identity, `merge`/`tag` author guess, noisy WARN lines | **P1** | 2-4 days | First-run experience of the released desktop app; see Open items |
| 45 | v0.8.0-rc.1 GA follow-ups (GitHub #112-#118) | **P2** (#112 highest) | 1-2 wk | Cloud-pack integrity and repair; see Open items |
| 30 | Transport retry for `send_with_rate_limit_retry` (R-SEND2) | **P2** | 3-5 days | Needs A7 between each verb group; see Open items |
| 36 | Container structure chunking above 100 MB (MKV/WebM/AVI, 3D) | **P2** | 1-2 wk | Measure the win first; see Open items |
| 43 | Cross-platform alignment leftovers (a-h) | **P2** | 1-2 wk | See Open items |
| 44 | v0.7.0-rc.1 GA follow-ups (per-clone pack builds, S1 null compare, S4 server memory, delta-base cache) | **P2** | 1 wk | See Open items |
| 28 | Loopback stall (D5), intermittent, not root-caused | **P1** (diligence) | Unscoped | See Open items |
| 2 | HTTP/3 via reqwest feature flag | **P3** | 1 day | When reqwest `http3` stabilizes (~2026 Q4) |
| 3 | Git migration tooling (rewrite filter/install/track) | **P3** | 2-3 wk | Crate deleted in `c5d0a23`; rewrite, not re-integration. The SaaS readiness roadmap places a Git LFS importer after v1.0 (reordered 2026-10-26) |
| 4 | `takewhale://` URL scheme | **P3** | 1 day | Post-HTTP/3 adoption |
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
| 25 | Truth-up the prose in `book/src/cli/` (39 pages) | **P3** (partial) | 1-2 days | Mechanical claims swept v0.4.0. **Narrative behavioural prose across the 39 pages is still unswept.** See Open items |
| 31, 35, 39, 40, 42 | A8 needs elevation; re-encode dedup ~0% (inherent); stream-cut and safetensors bounds; gc leftovers | **P3** | — | See Open items |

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
the roadmap was reordered (hardening, desktop GUI, studio trials); a one-way Git LFS
importer is now listed after v1.0, demand-ordered (SaaS readiness §8). Effort: **2-3 weeks**
(rewrite + a dependency path that does not reintroduce openssl).

---

### 4. `takewhale://` URL Scheme
*Source: protocol R&D analysis 2026-03*

A native `takewhale://` URL scheme for brand identity, post-HTTP/3 adoption. Maps to
`https://` or `quic://` internally. Effort: **1 day** (low value until HTTP/3 is live).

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
- Media-aware visual diff: images are done in the desktop app (side by side, onion skin, swipe; `ui/src/views/CompareView.vue`); audio waveform diff and a media-aware CLI `diff` are not
- Conflict markers for PSD/Blend/FBX with editor integrations
- Shallow clone (`--depth N`) for large repositories (no `--depth` flag on `clone`)
- `takewhale migrate` — import from Git-LFS repositories *(see item 3)*
- Packaging: Homebrew ships from the project's own tap (`HOMEBREW_TAP_TOKEN` set
  2026-12-01). Chocolatey, AUR and APT were dropped on 2026-11-24 because they were
  never published; `packaging/chocolatey` and `packaging/apt` are leftovers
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

## Open items — detail

Items 2-11 have their own section above. The rows below are the items without one.

| # | Priority | Area | Description | Source |
|---|----------|------|-------------|--------|
| 48 | P1 | **Rename leftovers that text replacement cannot fix** | (1) The logo artwork draws "MediaGit" and its "M" mark as SVG paths, so the rename changed only the labels: `ui/src/assets/logo.svg`, `logo-wordmark.svg`, `logo-wordmark-dark.svg`, `ui/public/favicon.svg` and the desktop icon source `crates/takewhale-desktop/icons/source.svg` (the PNG/ICO/ICNS icons are built from it). `logo-16.svg` should be checked too. `Wordmark.vue` already has `aria-label="Takewhale"`. Needs new Takewhale artwork, then regenerate the desktop icons. (2) `dev-tests/qa-suite/scripts/clean_after_run_cloud.ps1` still names the cloud test buckets `mediagit-s3-dev-bucket`, `mediagit-dev2-storage` and `mediagit-server-repos`; these are real bucket names, so renaming them means creating new buckets and moving the QA config, not a text edit. (3) `CHANGELOG.md` keeps the old name on purpose for v0.8.0-rc.1 and earlier. | rename, 2026-12-17 |
| 49 | P2 | **`test_init_performance` slow on Windows** | `crates/takewhale-cli/tests/cli_init_test.rs:160-164` averages 10 `takewhale init` runs and asserts under 500 ms (its comment still says 100 ms). After the rename it averaged 1299 ms on the Windows dev machine, and 669 ms even with a warm-up run, so the pre-push hook failed; on Linux a warm init takes about 8 ms. The time is process start-up, not init work. Likely cause: an antivirus (Defender) exclusion that covered the old `mediagit` paths and not the new `takewhale` ones; not confirmed. The warm-up was reverted and a later push passed. Options: check the exclusions, time init in-process instead of spawning the binary, or keep the spawn but take the median. | rename, 2026-12-17 |
| 50 | P3 | **V-02 BUG-001 budget measured on too few images** | `ui/tests/e2e/qa-live/V-bug-regress.spec.ts:124-131` checks 40 ms per image file (124 PNGs in 5 s) but uses whatever is in the corpus, capped at 40. Run `qalive-tw-2` had 5 images and measured 497 ms (about 99 ms each), which is mostly the fixed start-up cost of one `add`, so the check is red for a reason that is not per-file cost. Fix the test: use at least 40 images, or subtract a one-file baseline. The spec says on purpose that V-02 may stay red while the budget is missed; this item is only about measuring it fairly. | qa-live, 2026-12-17 |
| 47 | P3 | **Move a repository to another server** | The desktop app now lists several local servers and picks one per repository, but a repository cannot be moved between them. Today the user pushes to the new server by hand (Add remote, Send, then switch the picker). Wanted: one action that copies the repository and its branches, locks and access to the other server, checks it with fsck, then points `origin` there and offers to delete the old copy. | Branch `fix/gui-errors-sync` (T12 server per repo), 2026-12-09 |
| 46 | P1 | **0.9.0-rc.1 first-run gaps** (found installing v0.8.0-rc.1, 2026-12-02; branch `feat/v0.9.0-rc.1`, local) | (1) The desktop NSIS/MSI installer does not add `C:\Program Files\Takewhale` to `PATH` (no installer hook in `tauri.conf.json`), so a terminal `takewhale` can resolve to an older install. (2) `author.name`/`author.email` are per-repository only, so the first save in every new repository fails on a fresh install; options are a user-wide config or a desktop prompt on first save. `a287f796` already makes the failure say why (`author_missing`, with an "Open Settings" action). (3) `merge` and `tag` still fall back to a guessed author name; `commit` refuses to guess. (4) Tracing WARN lines in human mode print source paths (`at crates\...schema.rs:407`) and raw ANSI codes when piped. | open |
| 14 | P3 | **FBX structure chunking** | Top-level EndOffset walker ≈ CDC (Objects node holds ~98% of bytes); beating CDC needs an Objects-descending walker | fair trial 2026-07-07 |
| 15 | P3 | **EXR chunking** | No structure-aware chunking; blocked on real EXR fixtures | plan 2026-07-07 |
| 17 | P3 | **Video pHash** | No perceptual delta-base nomination for video; no viable crate | R&D 2026-07-07 |
| 18 | P3 | **Cross-process delta lock** | Chunk-delta cycle guard is per-process; concurrent multi-process writers to one local repo could still race | fix 2026-07-07 |
| 20 | P3 | **PSD spot-color channels** | `psd` crate 0.3.5 errors `"invalid channel id 3"` on PSDs with a spot-color channel; falls back to generic chunking, no crash/data-loss | found 2026-07-10, M5b |
| 28 | P1 | **Loopback stall (S0) unexplained; strongest candidate refuted** | Campaign ga49 stalled on `GET /info/refs` with the server reporting `accepted` 4->9 while `routed` stayed frozen at 13 and `idle_s` reached 699 — five TCP connections arrived, none reached the router. **Worker starvation by `get_refs` is REFUTED by measurement** (v0.4.0 P0.5): a single `/info/refs` costs ~908ms over 4000 refs, yet `/health` is served promptly with six of them in flight on a 2-worker runtime. `refdb.read(..).await` sits inside the walk loop, so the handler yields on every ref — the blocking is real but too fine-grained to starve anything. Guard test: `crates/takewhale-server/tests/info_refs_does_not_block_runtime.rs`; do NOT "fix" that walk with `spawn_blocking` expecting a stall to vanish, the test passes either way. Also eliminated by inspection: stale pooled connections — `axum::serve` has no HTTP builder config and no timeout layer, so the server has no idle keep-alive timeout. Still open: Windows ephemeral-port/TIME_WAIT pressure (untested), hyper connection-task scheduling, and the CLI single-worker runtime (`takewhale-cli/src/main.rs:440`) as a CLIENT-side cause — the refutation is server-side only and says nothing about ga47's 65 client `send()` failures. **Status 2026-10-26:** not seen in any campaign since 2026-10-15 (ga-video1, ga-050rc1-1..4, ga-060rc1-1..2). **2026-12-02:** the v0.7.0-rc.1 and v0.8.0-rc.1 clearing campaigns (`ga-070rc1-9`, `ga-080rc1-12`, `-13`) had 0 failures. Absence of evidence, not a fix; no change aimed at it has landed. | open, intermittent |
| 31 | P3 | **A8 disk-full passes, but a normal campaign still skips it** | **Run and passing as of 2026-09-11** — the first execution in the project's history. Under an elevated shell, `takewhale add` of a 55MB incompressible fixture into a repo on a 100MB NTFS volume fails with `Store chunk: There is not enough space on the disk. (os error 112)`, exit 1 and no panic; `fsck` immediately after reports PERFECT with the pre-existing commit intact, and a subsequent add + commit + fsck is PERFECT. Three setup faults had to be cleared to get there, each invisible until the drill actually ran: a 150MB fixture on a 100MB volume (fixed to 55MB with the invariant `fixtureMB < usable AND 2*fixtureMB > usable` documented in place); an absolute path passed to `New-SandboxRepo`, which resolves names under `work/`, so `Join-Path` threw before diskpart's volume was used; and a clean-`fsck` assertion on a repo with no commits, where `takewhale init` leaves HEAD pointing at a `refs/heads/main` that does not exist yet and `Test-QaFsckClean` substring-matches the resulting warning on "missing". **What remains a limitation:** `diskpart attach vdisk` needs admin and there is no non-elevated equivalent on Windows, so the drill still SKIPs in any campaign started from a normal shell — the coverage exists but is not automatic. To exercise it: `Start-Process powershell -Verb RunAs`, then `$env:TW_QA_DRILLS='A8'; .\07_abuse.ps1`. | v0.4.0, run under elevation |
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

**Update 2026-12-08 (branch `research/container-fit`, outside report "Rust Container Storage Optimization"):**
The bench logs cited below are local-only (gitignored under `dev-tests/`).
- **Shipped: reverse zstd prefix delta in `gc --repack`.** HEAD stays as stored today; old versions become `deltas/<oid>` against the next newer version, depth cap 4, BLAKE3-checked before the raw form is dropped.
  - Hook 1 (whole objects < 5 MiB): arXiv store -72.5% (`dev-tests/container-spike/logs/bench_hook1.20261203-173937.md`).
  - Hook 2 (chunked files, up to 64 MiB): store -68% botocore wheels, -44% Debian Packages.gz, -29.8% Figma; add <=1.11x, HEAD checkout <=1.13x, oldest checkout <=1.34x, gc --repack 2.0-2.3x (logs/bench_hook2.20261207-230810.md, local-only).
  - Push re-chunks converted versions, so remotes never store the differences. Space is freed by a later gc after `TAKEWHALE_GC_GRACE_SECS` (default 3600).
- **Still parked, with numbers:** deflate token-replay (S0 kill-test, logs/s0_results.md, local-only), PDF f1040 transforms, preflate (row 5 of the fit matrix: 11.8-232.9x history checkout, and 0.7.6 depends on LGPL cabac). lepton_jpeg not probed.
- Items 35, 36, 39 and 40 are not touched by this work and stay open.
- Known limits: the chunk lock is local only (two machines writing one bucket are not covered); a push to an empty remote can use temp disk up to the unique chunk bytes of all converted versions.
