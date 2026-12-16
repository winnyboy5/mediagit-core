# Working with Remote Repositories

Guide to remote repository workflows.

## Remote Workflow

```mermaid
flowchart LR
    A["takewhale clone<br/>remote-url<br/>Get full history"] --> B["Local repo"]
    B --> C["takewhale add &<br/>takewhale commit<br/>Make changes"]
    C --> D["takewhale push<br/>origin main<br/>Send commits<br/>& chunks"]
    D --> E["Remote repo<br/>updated"]
    E --> F["Other users<br/>pull your work"]
    F --> G["takewhale pull<br/>origin main<br/>Fetch & merge"]
    G --> B
    
    style A fill:#e3f2fd
    style D fill:#fff3e0
    style G fill:#fff3e0
    style E fill:#c8e6c9
```

## Setup

Add a remote to an existing repo:

```bash
takewhale remote add origin https://host:3000/my-repo
takewhale remote add backup https://backup-host:3000/my-repo
```

Remote URLs must be `http://` or `https://` — Takewhale talks to a
`takewhale-server` over its HTTP API. `file://`, `ssh://`, `git://` and
storage-provider URL schemes like `s3://` are rejected by `remote add`; a
cloud storage backend is configured under `[storage]` in
`.takewhale/config.toml`, not as a remote (see [Storage Backend Configuration](./storage-config.md)).

List configured remotes:

```bash
takewhale remote list
```

## Push/Pull

Push your commits to a remote:

```bash
# Push current branch
takewhale push origin main

# Push all branches
takewhale push origin
```

Pull updates from a remote (fetch + merge):

```bash
takewhale pull origin main
```

Or fetch without merging, then merge manually:

```bash
takewhale fetch origin
takewhale merge origin/main
```

## Collaboration