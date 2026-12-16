# Configuration

Takewhale configuration reference.

## Credential Resolution

When connecting to a remote server, Takewhale resolves credentials in this order:

```mermaid
flowchart TD
    A["Remote command<br/>push/pull/clone"] --> B{"Check<br/>TAKEWHALE_TOKEN<br/>environment?"}
    B -->|Found| C["Use as<br/>Bearer token"]
    B -->|Not found| D{"Check<br/>TAKEWHALE_API_KEY<br/>environment?"}
    D -->|Found| E["Use as<br/>API key"]
    D -->|Not found| H{"Check config.toml<br/>remotes.name<br/>token/api_key?"}
    H -->|Found| I["Use from config"]
    H -->|Not found| F{"Check<br/>OS keychain<br/>for remote?"}
    F -->|Found| G["Use cached<br/>credential"]
    F -->|Not found| J["No credentials<br/>401 if protected"]
    
    C --> K["Send request"]
    E --> K
    G --> K
    I --> K
    J --> K
    
    style A fill:#e3f2fd
    style C fill:#c8e6c9
    style E fill:#c8e6c9
    style G fill:#c8e6c9
    style I fill:#c8e6c9
    style J fill:#ffcdd2
```

After a successful request using a credential from the config file, it is written through to the OS keychain so the next invocation resolves faster. A credential from `TAKEWHALE_TOKEN` or `TAKEWHALE_API_KEY` is never copied there.

## Repository Configuration

Located in `.takewhale/config.toml`:

```toml
[storage]
backend = "filesystem"
base_path = "./data"

[author]
name = "Your Name"
email = "your.email@example.com"
```

See [Configuration Reference](./reference/config.md) for all options.

## Three surfaces, not three layers

The most common configuration mistake is assuming these stack. They do not.
Takewhale has three independent configuration surfaces, each read by a
different process, and a setting written to the wrong one is simply not read
by anything:

```mermaid
flowchart TB
    subgraph CLI["takewhale (client)"]
        E1["environment variables"] --> R["effective setting"]
        C1[".takewhale/config.toml<br/>per repository"] --> R
        D1["built-in default"] --> R
    end
    subgraph SRV["takewhale-server"]
        C2["takewhale-server.toml<br/>--config PATH"] --> R2["effective setting"]
        E2["server environment variables"] --> R2
    end
    CLI -.->|HTTP only| SRV
```

Within the client, precedence is **environment variable → repo
`config.toml` → built-in default**, first match wins. A concrete example is
the storage namespace: `TAKEWHALE_REPO_NAMESPACE` beats `repo_namespace` in
`config.toml`, which beats a sanitized basename of the repo directory.

The server does not read `.takewhale/config.toml`, and the client does not
read `takewhale-server.toml`. Setting a server option in a repo config is
inert, and vice versa.

### One family of variables that does nothing

All of the following were removed in v0.4.0 and have no effect:
`TAKEWHALE_APP_*`, `TAKEWHALE_LOG_LEVEL`, `TAKEWHALE_METRICS_ENABLED` /
`_PORT` — removed, no such variables — `TAKEWHALE_COMPRESSION_ENABLED` /
`_LEVEL`, `TAKEWHALE_MAX_CONCURRENCY`, `TAKEWHALE_BUFFER_SIZE`, and
`TAKEWHALE_HTTPS_ENABLED` / `TAKEWHALE_AUTH_ENABLED`, all removed. They
are recorded here so nobody spends an afternoon on why setting one changed
nothing.

Watch the near-misses: `TAKEWHALE_METRICS_ADDR` is real and does bind the
Prometheus endpoint, while the removed `TAKEWHALE_METRICS_ENABLED` and
`TAKEWHALE_METRICS_PORT` beside it have no effect — no such variables exist.

The override code that reads them exists but is never called, and — this is
the part that makes it more than a missing function call — the fields it
would write are not read anywhere outside that crate's own tests. The
server's real settings live in a different type loaded from
`takewhale-server.toml`, which these variables never reach. Wiring the call
in would set fields nobody consults, which is worse than the current state:
it would *look* configured.

For settings that do work, see
[Environment Variables](./reference/environment.md).
