# CI/CD Integration

Using Takewhale in continuous integration and deployment pipelines.

## Overview

Takewhale's CI/CD integration enables automated testing, verification, and deployment of media asset repositories. The `takewhale-server` binary provides the HTTP API for remote operations, while standard CLI commands work in headless CI environments.

## CI Authentication Flow

```mermaid
sequenceDiagram
    participant Admin
    participant Server as takewhale-server
    participant CI as CI Runner
    participant Repo as Remote Repo

    Admin->>Server: takewhale auth key create --name ci<br/>(prints: ak_xxxxx)
    Admin->>CI: Store key in CI secrets<br/>as TAKEWHALE_API_KEY
    
    CI->>CI: TAKEWHALE_API_KEY=ak_xxxxx<br/>takewhale add assets/
    CI->>CI: takewhale commit -m "Auto update"
    CI->>Server: takewhale push origin main<br/>(sends X-API-Key header)
    Server-->>CI: ✓ Authenticated
    Server->>Repo: Store objects & packs
    Repo-->>Server: ✓ Stored
    Server-->>CI: ✓ Push complete
```

This approach avoids passwords in CI — the API key is stored as a secret and never logged.

## GitHub Actions

### Basic CI Workflow

```yaml
name: Takewhale CI

on: [push, pull_request]

jobs:
  verify-assets:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Install Takewhale
        run: |
          curl -fsSL https://github.com/winnyboy5/takewhale-core/releases/latest/download/takewhale-0.8.0-rc.1-x86_64-linux.tar.gz \
            | tar xz -C /usr/local/bin/

      - name: Verify repository integrity
        run: takewhale fsck

      - name: Check repository stats
        run: takewhale stats
```

### Full Pipeline with S3 Backend

```yaml
name: Media Asset Pipeline

on:
  push:
    branches: [main]
  pull_request:
    branches: [main]

env:
  AWS_REGION: us-east-1

jobs:
  validate:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Install Takewhale
        run: |
          VERSION="0.3.0-rc.5"
          curl -fsSL "https://github.com/winnyboy5/takewhale-core/releases/download/v${VERSION}/takewhale-${VERSION}-x86_64-linux.tar.gz" \
            | tar xz -C /usr/local/bin/

      - name: Configure author identity
        run: |
          cat >> .takewhale/config.toml << 'EOF'
          [author]
          name = "CI Bot"
          email = "ci@yourorg.com"
          EOF

      # Credentials must be written INTO config.toml. Takewhale reads no
      # AWS_* environment variables, so exporting them to the step would
      # leave the backend with an empty key and fail the push. Note the
      # unquoted heredoc delimiter - 'EOF' would suppress substitution.
      - name: Configure S3 backend
        run: |
          cat >> .takewhale/config.toml << EOF
          [storage]
          backend = "s3"
          bucket = "${{ vars.TAKEWHALE_S3_BUCKET }}"
          region = "us-east-1"
          access_key_id = "${{ secrets.AWS_ACCESS_KEY_ID }}"
          secret_access_key = "${{ secrets.AWS_SECRET_ACCESS_KEY }}"
          EOF

      - name: Verify assets
        run: takewhale verify

      - name: Run fsck
        run: takewhale fsck

      - name: Show stats
        run: takewhale stats
```

## Environment Variables

Storage credentials are NOT among these — Takewhale reads no `AWS_*` or
`AZURE_STORAGE_*` variables; write them into `config.toml` as shown above.
These are the variables CI systems actually use to configure Takewhale
without modifying `config.toml`:

| Variable | Purpose |
|----------|---------|
| `TAKEWHALE_REPO` | Override repository path (used by `-C` flag) |
| `TAKEWHALE_AUTHOR_NAME` | Commit author name |
| `TAKEWHALE_AUTHOR_EMAIL` | Commit author email |

See [Environment Variables Reference](../reference/environment.md) for the full list.

## Non-Interactive Operation

Takewhale CLI commands exit cleanly in non-interactive environments. Key flags:

```bash
# Specify repository explicitly (no directory navigation needed)
takewhale -C /path/to/repo status

# Commit with author from environment (no config needed)
TAKEWHALE_AUTHOR_NAME="CI Bot" \
TAKEWHALE_AUTHOR_EMAIL="ci@example.com" \
  takewhale commit -m "Automated update"

# Add all changed files
takewhale add --all

# Parallel add with explicit job count
takewhale add --jobs 8 assets/
```

## Integration with Storage Emulators

For running integration tests locally or in CI without cloud credentials, use the bundled Docker Compose setup:

```bash
# Start emulators (MinIO, Azurite, fake-gcs-server)
docker compose -f docker-compose.test.yml up -d

# Run your pipeline
takewhale init test-repo
cd test-repo

# Configure Takewhale to use MinIO — credentials live in config.toml, not
# environment variables; `endpoint` is what makes this MinIO instead of AWS.
cat >> .takewhale/config.toml << 'EOF'
[storage]
backend = "s3"
bucket = "test-bucket"
region = "us-east-1"
access_key_id = "minioadmin"
secret_access_key = "minioadmin"
endpoint = "http://localhost:9000"
EOF

takewhale add assets/
takewhale commit -m "Test commit"
takewhale push origin main

# Cleanup
docker compose -f docker-compose.test.yml down -v
```

## GitLab CI

```yaml
stages:
  - validate

validate-assets:
  stage: validate
  image: ubuntu:22.04
  before_script:
    - apt-get update -qq && apt-get install -y -qq curl
    - curl -fsSL https://github.com/winnyboy5/takewhale-core/releases/latest/download/takewhale-0.8.0-rc.1-x86_64-linux.tar.gz
        | tar xz -C /usr/local/bin/
  script:
    - takewhale fsck
    - takewhale verify
    - takewhale stats
  variables:
    TAKEWHALE_AUTHOR_NAME: "GitLab CI"
    TAKEWHALE_AUTHOR_EMAIL: "ci@gitlab.com"
```

## Performance in CI

Takewhale is designed for CI performance:

- **Parallel add**: Use `-j N` to match your runner's CPU count
- **Cache**: The `.takewhale/` directory can be cached between CI runs for faster operations
- **Shallow operations**: `takewhale log -1` for recent commit checks is instantaneous

### Caching the Takewhale binary (GitHub Actions)

```yaml
- name: Cache Takewhale binary
  uses: actions/cache@v4
  with:
    path: /usr/local/bin/takewhale
    key: takewhale-${{ runner.os }}-0.3.0-rc.5
```

## Troubleshooting CI Issues

### `takewhale: command not found`
Ensure `/usr/local/bin` is in your PATH, or specify the full path to the binary.

### Authentication failures with S3
- Verify `access_key_id` and `secret_access_key` are written into the
  generated `config.toml` — Takewhale has no IAM-role or instance-profile
  fallback, so an empty key/secret fails with "access key cannot be empty"
- Check that the underlying AWS key has `s3:GetObject`, `s3:PutObject`,
  `s3:ListBucket` permissions

### Slow uploads in CI
- Use parallel add: `takewhale add --jobs $(nproc) assets/`
- Consider using a regional S3 bucket close to your CI runners

### Repository not found
- Use `-C /path/to/repo` to specify the repository root explicitly
- Or set `TAKEWHALE_REPO` environment variable
