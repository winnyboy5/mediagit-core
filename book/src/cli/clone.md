# takewhale clone

Clone a remote Takewhale repository.

## Synopsis

```bash
takewhale clone [OPTIONS] <URL> [DIRECTORY]
```

## Description

Creates a local copy of a remote Takewhale repository, downloading all objects and
setting up a remote named `origin` pointing to the source URL. Objects are fetched
via presigned-URL direct-from-backend transfer (with server-proxy fallback); cloud
packs bundle many chunks into a single download for fast clones of small-chunk
repositories.

## Arguments

#### `<URL>`
Remote repository URL. Supports `http://`, `https://`, and `file://` schemes.

#### `[DIRECTORY]`
Local directory to clone into. Defaults to the repository name derived from the URL.

## Options

#### `-b <BRANCH>`, `--branch <BRANCH>`
Check out the specified branch after cloning instead of the default (`main`).

#### `--partial`
Leave large files out of the clone. History and small files download now; each
large file downloads the first time something needs it, such as a checkout,
`restore` or `diff`. Needs a server URL (not a local path) on a server that
supports it. See [Partial clone](#partial-clone).

#### `--sparse <DIR>`
Check out only these directories (cone mode, as `sparse-checkout set`). Repeat
the flag or separate directories with commas. With `--partial`, large files
outside them never download.

#### `-q`, `--quiet`
Suppress progress output.

#### `-v`, `--verbose`
Show detailed transfer information.

## Examples

### Basic clone

```bash
$ takewhale clone http://media-server.example.com/my-project
Cloning into 'my-project'...
Receiving objects: 100% (1,234 objects, 2.4 GB)
✓ Cloned 'my-project' in 12.3s
```

### Clone into specific directory

```bash
$ takewhale clone http://media-server.example.com/vfx-shots game-assets
Cloning into 'game-assets'...
```

### Clone specific branch

```bash
$ takewhale clone --branch production http://media-server.example.com/my-project
```

## Partial clone

```console
$ takewhale clone --partial http://media-server.example.com/my-project
$ takewhale clone --partial --sparse shots/seq010 http://media-server.example.com/my-project
```

A partial clone stores one version of each large file instead of all of them,
so a project with many versions of large media clones quickly and stays small.
Older versions download from `origin` when a command reads them, so those
commands need the server to be reachable.

- `fetch` and `pull` from `origin` leave new large files on the server too.
  Fetches from other remotes download everything.
- `push` works only to `origin`, and never downloads old versions to do it.
- `fsck` and `verify` count large files not downloaded yet; they are not errors.
- A partial clone cannot be the source of a clone from a local path.

## Other branches

A clone downloads the default branch only. The other branches are listed and
stay on the server until you need them: `takewhale branch switch <branch>`
downloads one on demand. `takewhale fsck` prints a "not downloaded yet" note for
each and passes.

## After Cloning

```bash
cd my-project
takewhale log --oneline    # view history
takewhale status           # check working tree
```

## Exit Status

- **0**: Success
- **1**: Network error, repository not found, or the destination folder exists and is not empty (an empty folder is fine)
- **2**: Invalid options (usage error)


## Common options

Accepted by this command in addition to the options above.

| Flag | Description |
|---|---|
| `--color <WHEN>` | Colored output: `always`, `auto`, or `never` (default `auto`) |
| `-C`, `--repository <PATH>` | Run as if invoked in `PATH` |
| `-h`, `--help` | Print help |
| `-V`, `--version` | Print version |
## See Also

- [takewhale remote](./remote.md) - Manage remote repositories
- [takewhale fetch](./fetch.md) - Fetch from remote
- [takewhale pull](./pull.md) - Fetch and merge from remote
