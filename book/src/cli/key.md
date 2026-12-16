# takewhale key

Manage this repository's at-rest encryption key.

Encryption is **per repository** and **enabled at creation or not at all**. There is no global switch and no server setting that turns it on for you.

```bash
takewhale key <SUBCOMMAND>
```

## The one thing to know first

`takewhale key init` refuses on a repository that already holds objects.

Sealing what is already there would mean rewriting every object, and a repository that reports itself as encrypted while most of its contents are not cannot make the promise the word implies. So the decision belongs at the start:

```bash
takewhale init my-project
cd my-project
takewhale key init          # <- here, before the first commit
takewhale add .
takewhale commit -m "first"
```

Run `key init` after the first commit and it stops with an error, changes nothing, and tells you to start from a fresh repository. Encrypting an existing repository is not supported. Neither is turning encryption off, or replacing the repository key: all three would have to rewrite every object.

## Subcommands

### `init`

Generates this repository's encryption key, wraps it under a master key, and writes it to `.takewhale/encryption-key`.

```bash
takewhale key init
```

Prints a one-time **recovery code**. Write it down. It is the only way back in if the master key is lost.

The master key comes from the first available of: the file named by `TAKEWHALE_ENCRYPTION_KEYFILE`, the OS keychain, or a passphrase you are prompted for.

```bash
# Keep the master key on removable media instead of the OS keychain
TAKEWHALE_ENCRYPTION_KEYFILE=/media/usb/takewhale.key takewhale key init
```

### `status`

Reports whether this repository is encrypted and how it unlocks.

```bash
takewhale key status
```

### `recover`

Unlocks with the recovery code and re-wraps the key under this machine's master key. Use it when the master key is gone.

```bash
takewhale key recover
```

The code is prompted for if omitted, which is the better way to supply it — passing it as an argument leaves it in shell history.

### `rotate-master`

Re-locks the repository key under a **new master key**.

```bash
takewhale key rotate-master
takewhale key rotate-master --new-keyfile /media/usb/new.key
```

Use it after a lost or stolen laptop, to change a passphrase, or to move between the OS keychain and a key file.

This changes only what *protects* the key, not the key itself — so no object is rewritten and the existing recovery code keeps working.

`--new-keyfile` is needed when rotating from one key file to another: unwrapping the old master and choosing the new one both read `TAKEWHALE_ENCRYPTION_KEYFILE`, so the destination has to be named separately. Omit it to take the new master from the usual sources.

## Working with a remote

`push` escrows the repository key with the server the first time, so the server can serve objects it never sees in the clear. `clone` receives the key back and stores it under this machine's master key, so a clone of an encrypted repository just works.

Takewhale refuses, before anything is transferred, when the two sides disagree:

- pushing to a remote holding a **different** key
- pushing from an **unencrypted** repository to a remote that holds a key
- pulling sealed objects into a repository that has **no** key

## Losing your keys

If both the master key and the recovery code are lost, the objects cannot be recovered — not by Takewhale, and not by anyone else. That is what at-rest encryption means.

## Environment

| Variable | Effect |
| --- | --- |
| `TAKEWHALE_ENCRYPTION_KEYFILE` | Path to a file holding the master key, used instead of the OS keychain |
| `TAKEWHALE_NO_KEYRING` | Skip the OS keychain entirely |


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
## See also

- [Security architecture](../architecture/security.md)
