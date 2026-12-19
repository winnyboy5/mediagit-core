# takewhale verify

Verify integrity of specific objects or files.

## Synopsis

```bash
takewhale verify [OPTIONS] [COMMIT]
```

## Description

Verifies the integrity of a commit and its reachable objects. Unlike `fsck`
which checks the entire repository, `verify` can target a single commit (OID, abbreviated hash,
branch name, or `HEAD`) or a range (`--start`/`--end`).

Useful for:
- Checking object integrity before important operations
- Validating chunks after recovery
- Confirming successful transfers
- Quick integrity spot-checks

## Options

#### `[COMMIT]`
Verify a specific commit and its reachable objects. Accepts a full or abbreviated BLAKE3 OID, branch name, or `HEAD`. Omit to verify the whole repository.

#### `--start <COMMIT>`
Start of a commit range to verify (verify commits from this point forward).

#### `--end <COMMIT>`
End of a commit range to verify (inclusive). Defaults to HEAD when `--start` is given.

#### `--checksums`
Verify all stored object checksums.

#### `--quick`
Minimal checks only (skip connectivity analysis).

#### `--detailed`
Show a full statistics report and per-object results.

#### `-v`, `--verbose`
Show per-commit verification results.

#### `-q`, `--quiet`
Suppress output except errors.

#### `--color <WHEN>`
Colored output: `always`, `auto`, or `never`. Default: `auto`. Global option, shared by every
`takewhale` subcommand.

#### `-C`, `--repository <PATH>`
Run as if `verify` was started in `<PATH>` instead of the current directory. Global option,
shared by every `takewhale` subcommand.

#### `-h`, `--help`
Print help for `verify` and exit.

#### `-V`, `--version`
Print the `takewhale` version and exit.

## Examples

### Verify specific object

```bash
$ takewhale verify a3c8f9d
✔ Verifying repository integrity...
  Range: (root) → a3c8f9d
  Commits to verify: 1

✅ Verified 1 commits in range - all OK
```

### Verify the whole repository (default)

```bash
$ takewhale verify
✔ Verifying repository integrity...
✅ All verifications passed
```

### Verify a commit range

```bash
$ takewhale verify --start abc1234 --end def5678
✔ Verifying repository integrity...
  Range: abc1234 → def5678
  Commits to verify: 5
✅ Verified 5 commits in range - all OK
```

### Verbose output

```bash
$ takewhale verify -v HEAD
✔ Verifying repository integrity...

📊 Verification Statistics:
  • Objects verified: 247
  • References verified: 3

✅ All verifications passed
```

### Detailed report

```bash
$ takewhale verify --detailed
✔ Verifying repository integrity...

📊 Verification Statistics:
  • Objects verified: 1,482
  • References verified: 8

✅ All verifications passed
```

### Quick mode (minimal checks)

```bash
$ takewhale verify --quick
✔ Verifying repository integrity...
✅ All verifications passed
```

### Quiet mode (exit code only)

```bash
$ takewhale verify --quiet
$ echo $?
0  # 0 = all valid, 1 = errors found
```

## Error Detection

### Corrupt Object

```bash
$ takewhale verify --detailed
✔ Verifying repository integrity...

❌ Verification Errors:
  • Object b4d7e1a9... checksum mismatch
    OID: b4d7e1a9f2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4a5b6c7d8e9

error: Verification failed with 1 error(s)
```

## Use Cases

### After pull or clone

```bash
$ takewhale pull
$ takewhale verify HEAD
```

### Before push

```bash
$ takewhale verify --detailed
$ takewhale push
```

### CI pipeline (fast)

```bash
$ takewhale verify --quick --quiet || exit 1
```

## Exit Status

- **0**: All verifications passed
- **1**: One or more errors detected, or could not open repository
- **2**: Invalid options (usage error)

## Notes

### Verify vs Fsck

- **verify**: Fast integrity check — checksums and reference validation only. Does not check connectivity or dangling objects. Best for CI pipelines and quick health checks.
- **fsck**: Comprehensive graph analysis — connectivity, dangling objects, and a repair mode
  (`--repair`, not available on `verify`). Use for thorough repository audits.

Use `verify` for spot-checks; `fsck` for complete validation.

## See Also

- [takewhale fsck](./fsck.md) - Full repository verification
- [takewhale gc](./gc.md) - Garbage collection with verification
- [takewhale stats](./stats.md) - Repository statistics
- [takewhale show](./show.md) - Show object contents
