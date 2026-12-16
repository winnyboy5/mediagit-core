# Core Commands

Essential commands for daily Takewhale workflows.

## Commands

- [init](./init.md) - Initialize a new repository
- [add](./add.md) - Stage files for commit
- [commit](./commit.md) - Create a commit from staged changes
- [status](./status.md) - Show working tree status
- [log](./log.md) - Show commit history
- [diff](./diff.md) - Show differences between versions
- [show](./show.md) - Show object details (commits, blobs, trees)

## Typical Workflow

```bash
# Initialize repository
takewhale init

# Stage files
takewhale add large-file.psd

# Create commit
takewhale commit -m "Add initial PSD file"

# Check status
takewhale status

# View history
takewhale log
```
