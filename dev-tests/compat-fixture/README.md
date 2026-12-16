# Compat Fixture (persisted-format gate)

Format changes are allowed, and no backward compatibility is promised (the
project is in beta). When a change touches a persisted format, **regenerate
this fixture in the same commit** with the build that makes the change, and say
why in the message. Do not "fix" the fixture back to older bytes: a failing
`02_compat` after a format change means the fixture is stale, not that the build
is wrong. The fixture still has to read clean with `takewhale fsck`.

Last regenerated for large chunked versions stored as ZP deltas in `deltas/` (`gc --repack`, Hook 2).

## What it holds

`repo/.takewhale/` is a real local Takewhale repository: 4 commits of a 6 MB
chunked safetensors file (`model.safetensors`, a 64 KiB block repeated, 64
bytes edited per version, added with `TAKEWHALE_DELTA_ENABLED=0`), a second 6 MB
file (`weights2.bin`, added with chunk deltas on) and a small text file, then
`gc --repack` with `TAKEWHALE_GC_GRACE_SECS=0`. It is built to contain one
instance of each persisted format:

| Format | Where | Spec (`docs/FORMATS.md` section, local-only) |
|---|---|---|
| Pack v3 (13-byte header, `PACK` sig, `PackKind` byte) | `objects/repo/packs/*.pack` | §2 |
| ZP v1 delta in pack (`DELTA` + base oid + `ZP` + version 1 + zstd frame) | `objects/repo/packs/pa/pack-*.pack` | `delta.rs` |
| Chunk manifest (`MGCM` magic + version-byte envelope) | `objects/repo/manifests/**` | §3 |
| Chunk-delta `.meta` (`base:<hex>`) | `objects/repo/chunk-deltas/**/*.meta` | §4 |
| Large chunked version as a ZP v1 delta (`deltas/<oid>` zstd frame + `.meta` `base:<hex>:depth:<n>:size:<N>`, no manifest) | `objects/repo/deltas/**` | `delta.rs` |
| `LAYOUT` v2 marker | `objects/repo/LAYOUT` | §5 |
| Reachability bitmap | `objects/repo/bitmaps/**` | internal |
| Commit/tree objects, refs, reflog | `objects/repo/objects`, `refs`, `logs` | §1 |

Not covered here (covered elsewhere, no frozen bytes needed):

- **Auth/locks JSONL (`{"v":1}`)** — version-rejection is unit-tested
  (`persist::load_jsonl` / `locks.rs` `*_rejects_future_version_header`).
- **Wire/transfer path (pack streaming, presign, batch-get)** — exercised every
  run by `06_remote` against live repos on all four backends.

## The gate

`dev-tests/qa-suite/scripts/02_compat.ps1` copies this repo, asserts each format
above is present, then runs `takewhale fsck` on the copy. fsck parses every
persisted format, so a reader regression (e.g. a pack v4 that a v3 reader
misparses, or a manifest envelope change) fails the gate. Runs on every campaign.
