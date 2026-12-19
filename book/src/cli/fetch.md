# takewhale fetch

Download objects and refs from a remote repository without merging.

## Synopsis

```bash
takewhale fetch [OPTIONS] [REMOTE] [BRANCH]
```

## Description

Fetches branches and objects from a remote repository, updating remote-tracking
refs. Does **not** modify the local working tree — use `takewhale pull` to fetch
and merge in one step. Objects are downloaded via presigned-URL direct-from-backend
transfer, with server-proxy fallback.

## Arguments

#### `[REMOTE]`
Remote name (default: `origin`).

#### `[BRANCH]`
Specific branch to fetch. If omitted, fetches the current branch only; use `--all` for every branch.

A plain `fetch` also looks at the other branches on the server. Each branch
made since your last fetch or clone gets a remote-tracking ref and is listed as
`+ New branch on server: <name>`. Its files are not downloaded until you use
it, for example with `takewhale branch switch <name>`. This is the same as
`clone`, and `fsck` stays clean.

If the remote is not set up, `fetch` fails with the machine error code
`remote_missing`.

## Options

#### `--all`
Fetch every branch of the remote (up to `TAKEWHALE_FETCH_BRANCH_CONCURRENCY`, default 4, in parallel).

#### `-p`, `--prune`
Remove remote-tracking refs that no longer exist on the remote.

#### `-q`, `--quiet`
Suppress progress output.

#### `-v`, `--verbose`
Show detailed transfer information.

## Examples

### Fetch from origin

```bash
$ takewhale fetch
From http://media-server.example.com/my-project
   abc1234..def5678  main       -> origin/main
   new branch        feature/vfx -> origin/feature/vfx
```

### Fetch specific branch

```bash
$ takewhale fetch origin feature/lighting
```

### Fetch all branches

```bash
$ takewhale fetch --all
```

### Prune deleted remote branches

```bash
$ takewhale fetch --prune
From http://media-server.example.com/my-project
 - [deleted]         (none)     -> origin/feature/old
```

## After Fetching

```bash
# Review changes from remote
takewhale log origin/main --oneline

# Merge fetched changes
takewhale merge origin/main
```

## Exit Status

- **0**: Success
- **1**: Network error or remote not found


## Common options

Accepted by this command in addition to the options above.

| Flag | Description |
|---|---|
| `--color <WHEN>` | Colored output: `always`, `auto`, or `never` (default `auto`) |
| `-C`, `--repository <PATH>` | Run as if invoked in `PATH` |
| `-h`, `--help` | Print help |
| `-V`, `--version` | Print version |
## See Also

- [takewhale pull](./pull.md) - Fetch and merge in one step
- [takewhale remote](./remote.md) - Manage remotes
- [takewhale merge](./merge.md) - Merge branches
