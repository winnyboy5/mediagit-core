# Branch Model

Takewhale uses lightweight branches similar to Git.

## Branch Storage
Branches are files in `refs/heads/` containing commit hashes.

## Operations
- Create: `takewhale branch create <name>`
- Switch: `takewhale branch switch <name>` (or the `takewhale checkout <name>` shim)
- List: `takewhale branch list` (bare `takewhale branch` defaults to this)
- Delete: `takewhale branch delete <name>`
- Also: `rename`, `show`, `protect` (branch-scoped merge is not a thing — use `takewhale merge`)

## Branch Protection
A protected branch cannot be deleted with `takewhale branch delete` (`--force` does not override it; unprotect the branch first). Protection does not currently block force-push or merges.

See [CLI Reference - branch](../cli/branch.md) for details.
