# Branch Management

Commands for working with branches.

## Commands

- [branch](./branch.md) - Create, list, delete, rename branches
- [merge](./merge.md) - Merge branches together
- [rebase](./rebase.md) - Rebase branch onto another
- [cherry-pick](./cherry-pick.md) - Apply specific commits from another branch
- [bisect](./bisect.md) - Binary search to find a regression-introducing commit
- [stash](./stash.md) - Save and restore uncommitted changes
- [reset](./reset.md) - Reset branch pointer to a commit
- [revert](./revert.md) - Undo a commit by creating an inverse commit
- [tag](./tag.md) - Create and manage tags

## Typical Workflow

```bash
# Create feature branch and switch to it
takewhale branch switch -c feature-new-asset

# Work on feature...
takewhale add new-asset.psd
takewhale commit -m "Add new asset"

# Merge back to main
takewhale branch switch main
takewhale merge feature-new-asset
```
