# takewhale init

Initialize a new Takewhale repository in the current directory.

## Synopsis

```bash
takewhale init [OPTIONS] [PATH]
```

## Description

Creates a new Takewhale repository by setting up the `.takewhale` directory structure with configuration files, object database, and references. This command prepares a directory for version control of media files.

If `PATH` is not specified, initializes the repository in the current directory.

## Options

### `--initial-branch <BRANCH>`
Name of the initial branch.

- **Default**: `main`

### `--bare`
Compatibility alias. Takewhale repositories always use the `.takewhale` layout,
so this creates exactly the same structure as a plain `init`. Commonly used
when seeding a server-side repository directory
(`takewhale init --bare <data-dir>/<repo>`).

### `-q, --quiet`
Quiet mode - minimal output.

### `-v, --verbose`
Enable verbose output.

### `--color <WHEN>`
Colored output: `always`, `auto`, or `never`. Default: `auto`. Global option, shared by every
`takewhale` subcommand.

### `-C, --repository <PATH>`
Run as if `init` was started in `<PATH>` instead of the current directory. Global option, shared
by every `takewhale` subcommand.

### `-h, --help`
Print help for `init` and exit.

### `-V, --version`
Print the `takewhale` version and exit.

## Examples

### Initialize in current directory
```bash
$ takewhale init
✓ Initialized empty Takewhale repository in .takewhale/
```

### Initialize with specific path
```bash
$ takewhale init my-media-project
✓ Initialized empty Takewhale repository in my-media-project/.takewhale/
```

### Initialize with custom initial branch
```bash
$ takewhale init --initial-branch develop
✓ Initialized empty Takewhale repository in .takewhale/
✓ Created initial branch: develop
```

## Repository Structure

After initialization, the `.takewhale` directory contains:

```
.takewhale/
├── config.toml          # Repository configuration
├── HEAD                 # Current branch reference
├── objects/             # Object database
├── refs/
│   ├── heads/          # Branch references
│   └── tags/           # Tag references
└── index               # Staging area
```

## Configuration File

The generated `config.toml` looks like this (values differ per repository):

```toml
cdc_seed = 14821730546715821354   # random per repository
repo_namespace = "my-project"     # the directory name
layout_version = 2
repo_id = "a95e89e3a7317b50"
config_version = 4

[storage]
backend = "filesystem"
base_path = ".takewhale/objects"   # relative to the repository root
create_dirs = true
sync = false
file_permissions = "0644"

[author]
# Set with: takewhale config author.name "Your Name"
#            takewhale config author.email "you@example.com"
# Or via env: TAKEWHALE_AUTHOR_NAME, TAKEWHALE_AUTHOR_EMAIL

[remotes]
# Added by: takewhale remote add origin http://server/repo
```

`base_path` is relative, so a copied or moved repository uses its own
objects. Repositories created before v0.7.0-rc.1 store an absolute path
here; edit it to `.takewhale/objects` before copying one.

All backend fields are at the same level as `backend` in `[storage]` (no nested `[storage.filesystem]` subsection).

There is no `[compression]` section. One used to be written for reference, but it was never read at runtime and was removed in v0.4.0. Takewhale's `SmartCompressor` chooses algorithm and level from the file type (e.g. Zstd Best for PSD/3D models, Store for already-compressed formats like JPEG/MP4).

## Exit Status

- **0**: Successful initialization
- **1**: Directory already contains a repository
- **2**: Invalid options or configuration

## See Also

- [takewhale add](./add.md) - Add files to the staging area
- [takewhale commit](./commit.md) - Record changes to the repository
- [Configuration Reference](../reference/config.md) - Repository configuration options
