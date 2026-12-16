# s3 Storage Backend

Cloud storage backend for S3.

## Configuration

See [Storage Backend Configuration](../guides/storage-config.md) for detailed setup.

## Authentication

Config-file only — `access_key_id`/`secret_access_key` under `[storage]` in `.takewhale/config.toml`. No client-side environment-variable fallback, and no IAM-role/instance-profile path. The one exception is the server: `takewhale-server` reads `TAKEWHALE_S3_ACCESS_KEY_ID` and `TAKEWHALE_S3_SECRET_ACCESS_KEY` for S3-compatible storage (they win over the file). The client still reads storage keys from `config.toml` only.

## Transfer

S3 fully supports presigned transfer. The server mints presigned PUT URLs for upload and presigned GET URLs for download/clone, so chunks and [cloud packs](./cloud-packs.md) move **direct-to-backend** without proxying through the server. Large packs use presigned **multipart upload (MPU)**. A server proxy path is the fallback if signing is unavailable.

## Performance

Cloud-based storage with network latency. Use for distributed teams and backup.
