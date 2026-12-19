# Maintenance Commands

Repository maintenance and health check commands.

## Commands

- [gc](./gc.md) - Garbage collection and optimization
- [fsck](./fsck.md) - File system consistency check
- [verify](./verify.md) - Verify object integrity
- [stats](./stats.md) - Repository statistics
- [reflog](./reflog.md) - History of HEAD and branch movements

## Recommended Schedule

```bash
# Weekly: Garbage collection
takewhale gc

# Monthly: Full verification
takewhale verify

# As needed: Check stats
takewhale stats
```
