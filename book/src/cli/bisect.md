# takewhale bisect

Find the commit that introduced a problem using binary search.

## Synopsis

```bash
takewhale bisect start [<BAD>] [<GOOD>]
takewhale bisect good [<COMMIT>]
takewhale bisect bad [<COMMIT>]
takewhale bisect skip [<COMMIT>]
takewhale bisect reset [<COMMIT>]
takewhale bisect log
takewhale bisect replay <LOGFILE>
```

## Description

Performs a binary search through commit history to efficiently find the commit
that introduced a regression. Given a "bad" (broken) commit and a "good"
(working) commit, Takewhale checks out the midpoint and asks you to test it.
After O(log N) iterations, it identifies the first bad commit.

Short commit hashes (from `takewhale log --oneline`) are supported.

`start`, `good`, `bad` and `skip` refuse, naming the files, when you edited a tracked file or the next version has a different file than a staged new file. `commit` refuses during a bisect; run `bisect reset` first.

## Subcommands

### `start`

Begin a bisect session.

```bash
takewhale bisect start [<BAD>] [<GOOD>]
```

- `BAD` — Known-broken commit (default: `HEAD`)
- `GOOD` — Known-working commit (must provide during session)

### `good`

Mark the current (or specified) commit as working.

```bash
takewhale bisect good [<COMMIT>]
```

### `bad`

Mark the current (or specified) commit as broken.

```bash
takewhale bisect bad [<COMMIT>]
```

### `skip`

Skip a commit that cannot be tested (e.g., does not compile).

```bash
takewhale bisect skip [<COMMIT>]
```

### `reset`

End the bisect session and return to the original branch.

```bash
takewhale bisect reset [<COMMIT>]
```

Refuses, naming the files, when you edited a tracked file (undo the edits or copy them elsewhere, then `bisect reset`). Removes files that only existed in a tested version and keeps your untracked files.

### `log`

Show the bisect session log (good/bad/skip decisions made so far).

```bash
takewhale bisect log
```

### `replay`

Replay a bisect session from a log file.

```bash
takewhale bisect replay <LOGFILE>
```

## Examples

### Full bisect session

```bash
# Start: HEAD is broken, commit from 2 weeks ago was good
$ takewhale bisect start
$ takewhale bisect bad HEAD
$ takewhale bisect good abc1234

Bisecting: 7 revisions left to test (about 3 steps)
[def5678] Add dynamic lighting rig

# Test the checked-out commit, then mark it:
$ takewhale bisect good   # if this revision works
# or:
$ takewhale bisect bad    # if this revision is broken

Bisecting: 3 revisions left (about 2 steps)
...
# After a few more iterations:
abc1234 is the first bad commit
```

### Start with explicit commits

```bash
$ takewhale bisect start HEAD~5 HEAD~20
# HEAD~5 is bad, HEAD~20 is good
```

### Skip untestable commits

```bash
$ takewhale bisect skip
```

### View decisions so far

```bash
$ takewhale bisect log
good: abc1234 (Initial asset set)
bad:  def5678 (Reprocess render outputs)
skip: ghi9012 (Corrupt file, untestable)
bad:  jkl3456 (Add V2 textures)
```

### Save and replay a bisect session

```bash
$ takewhale bisect log > bisect.log
# Later:
$ takewhale bisect replay bisect.log
```

### End the session

```bash
$ takewhale bisect reset
Returned to branch 'main'
```

## Session State

Bisect state is stored in a single file, `.takewhale/BISECT_STATE`, written as
pretty-printed JSON. `takewhale bisect reset` deletes it.

## Exit Status

- **0**: Success / first bad commit found
- **1**: No active bisect session or commit not found


## Subcommand options

`start`:
- `--reset` — Reset an existing bisect session before starting a new one

## Common options

Accepted by this command in addition to the options above.

| Flag | Description |
|---|---|
| `--color <WHEN>` | Colored output: `always`, `auto`, or `never` (default `auto`) |
| `-C`, `--repository <PATH>` | Run as if invoked in `PATH` |
| `-q`, `--quiet` | Suppress output |
| `-v`, `--verbose` | Enable verbose output |
| `-h`, `--help` | Print help |
| `-V`, `--version` | Print version |
## See Also

- [takewhale log](./log.md) - Browse commit history
- [takewhale reflog](./reflog.md) - Track HEAD movements during bisect
- [takewhale revert](./revert.md) - Undo the identified bad commit
