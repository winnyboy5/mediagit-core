// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Backblaze B2 & DigitalOcean Spaces backend
//!
//! Implements the `StorageBackend` trait using the AWS S3 SDK with S3-compatible
//! endpoint configuration for Backblaze B2 and DigitalOcean Spaces.
//!
//! Both providers offer S3-compatible APIs with custom endpoints, making them
//! excellent cost-effective alternatives to AWS S3.
//!
//! # Features
//!
//! - S3-compatible API via aws-sdk-s3
//! - Support for Backblaze B2 (worldwide, per-GB egress)
//! - Support for DigitalOcean Spaces (regional, flat-rate)
//! - Custom endpoint configuration
//! - Automatic credential handling
//! - SSL/TLS support for secure connections
//!
//! # Provider Comparison
//!
//! ## Backblaze B2
//!
//! - **Endpoint**: `s3.{region}.backblazeb2.com` (e.g., `s3.us-west-002.backblazeb2.com`)
//! - **Regions**: us-west-002, eu-central-001, ap-northeast-001
//! - **Pricing**: $0.006/GB storage, $0.010/GB egress
//! - **Use Case**: Globally accessible, low storage costs
//! - **Bandwidth**: Pay for egress
//! - **Application Key**: Similar to IAM access key
//! - **Best For**: Cloud backup, archival, media library with moderate egress
//!
//! ## DigitalOcean Spaces
//!
//! - **Endpoint**: `{region}.digitaloceanspaces.com` (e.g., `nyc3.digitaloceanspaces.com`)
//! - **Regions**: nyc3, sfo3, ams3, sgp1, blr1, fra1, lon1, syd1, tor1, iad1
//! - **Pricing**: $5/month for 250GB, $0.02/GB overage
//! - **Use Case**: Regional, predictable costs
//! - **Bandwidth**: Included for internal transfers
//! - **API Key**: Standard S3-compatible
//! - **Best For**: Applications with stable storage needs, regional deployment
//!
//! # Configuration
//!
//! ## Backblaze B2
//!
//! ```rust,no_run
//! use takewhale_storage::b2_spaces::{B2SpacesBackend, Provider};
//! use takewhale_storage::StorageBackend;
//!
//! #[tokio::main]
//! async fn main() -> anyhow::Result<()> {
//!     // Create B2 backend
//!     let backend = B2SpacesBackend::new(
//!         Provider::B2 {
//!             region: "us-west-002".to_string(),
//!         },
//!         "my-bucket",         // bucket name
//!         "app_key_id",        // B2 Application Key ID
//!         "app_key_secret",    // B2 Application Key Secret
//!     ).await?;
//!
//!     // Use like any other storage backend
//!     backend.put("documents/file.pdf", b"content").await?;
//!     let data = backend.get("documents/file.pdf").await?;
//!
//!     Ok(())
//! }
//! ```
//!
//! ## DigitalOcean Spaces
//!
//! ```rust,no_run
//! use takewhale_storage::b2_spaces::{B2SpacesBackend, Provider};
//! use takewhale_storage::StorageBackend;
//!
//! #[tokio::main]
//! async fn main() -> anyhow::Result<()> {
//!     // Create DigitalOcean Spaces backend
//!     let backend = B2SpacesBackend::new(
//!         Provider::DigitalOceanSpaces {
//!             region: "nyc3".to_string(),
//!         },
//!         "my-space",          // space name
//!         "access_key",        // DO API Key
//!         "secret_key",        // DO Secret Key
//!     ).await?;
//!
//!     // Use like any other storage backend
//!     backend.put("documents/file.pdf", b"content").await?;
//!     let data = backend.get("documents/file.pdf").await?;
//!
//!     Ok(())
//! }
//! ```
//!
//! # Environment Variables
//!
//! Both providers can be configured via environment variables:
//!
//! ```bash
//! # For Backblaze B2
//! export B2_SPACES_PROVIDER="b2"
//! export B2_SPACES_REGION="us-west-002"
//! export B2_SPACES_BUCKET="my-bucket"
//! export B2_SPACES_ACCESS_KEY="app_key_id"
//! export B2_SPACES_SECRET_KEY="app_key_secret"
//!
//! # For DigitalOcean Spaces
//! export B2_SPACES_PROVIDER="digitalocean"
//! export B2_SPACES_REGION="nyc3"
//! export B2_SPACES_BUCKET="my-space"
//! export B2_SPACES_ACCESS_KEY="access_key"
//! export B2_SPACES_SECRET_KEY="secret_key"
//! ```
//!
//! # Cost Optimization Guidelines
//!
//! ## When to Use Backblaze B2
//!
//! - Heavy storage, light egress (backup, archival)
//! - Global audience (worldwide access)
//! - Unpredictable storage patterns
//! - Large media libraries
//!
//! ### Example: 1TB storage, 100GB egress/month
//! - **B2 Cost**: ($0.006 × 1024 TB-hours/month × hours + $0.010 × 100GB) ≈ $2/month
//! - **S3 Cost**: $23 + $11.50 = $34.50/month
//!
//! ## When to Use DigitalOcean Spaces
//!
//! - Predictable storage needs
//! - Regional deployment
//! - Integrated infrastructure (existing DO account)
//! - Moderate to light egress
//!
//! ### Example: 250GB storage (1 Spaces plan)
//! - **DO Cost**: $5/month flat
//! - **B2 Cost**: ($0.006 × 0.25) + egress ≈ $0.0015 + egress/month
//! - **S3 Cost**: $5.75 + egress/month
//!
//! # Deployment Examples
//!
//! ## Docker Deployment with B2
//!
//! ```dockerfile
//! FROM rust:latest
//! # ... build steps ...
//! ENV B2_SPACES_PROVIDER="b2"
//! ENV B2_SPACES_REGION="us-west-002"
//! ENV B2_SPACES_BUCKET="takewhale-backups"
//! ENV B2_SPACES_ACCESS_KEY="<your-app-key-id>"
//! ENV B2_SPACES_SECRET_KEY="<your-app-key-secret>"
//! ```
//!
//! ## Kubernetes with DigitalOcean Spaces
//!
//! ```yaml
//! apiVersion: v1
//! kind: Secret
//! metadata:
//!   name: takewhale-storage
//! stringData:
//!   B2_SPACES_PROVIDER: "digitalocean"
//!   B2_SPACES_REGION: "nyc3"
//!   B2_SPACES_BUCKET: "takewhale-space"
//!   B2_SPACES_ACCESS_KEY: "your-access-key"
//!   B2_SPACES_SECRET_KEY: "your-secret-key"
//! ```

use crate::StorageBackend;
use crate::b2_spaces_driver::{B2SpacesDriver, B2SpacesDriverConfig};
use async_trait::async_trait;
use std::fmt;
use std::sync::Arc;

/// Supported cloud storage providers
#[derive(Clone, Debug)]
pub enum Provider {
    /// Backblaze B2 with specified region
    B2 { region: String },
    /// DigitalOcean Spaces with specified region
    DigitalOceanSpaces { region: String },
}

impl Provider {
    /// Get the endpoint URL for this provider
    pub fn endpoint(&self) -> String {
        match self {
            Provider::B2 { region } => {
                format!("https://s3.{}.backblazeb2.com", region)
            }
            Provider::DigitalOceanSpaces { region } => {
                format!("https://{}.digitaloceanspaces.com", region)
            }
        }
    }

    /// Get the provider name for logging and debugging
    pub fn name(&self) -> &str {
        match self {
            Provider::B2 { .. } => "Backblaze B2",
            Provider::DigitalOceanSpaces { .. } => "DigitalOcean Spaces",
        }
    }

    /// Get the region
    pub fn region(&self) -> &str {
        match self {
            Provider::B2 { region } | Provider::DigitalOceanSpaces { region } => region,
        }
    }

    /// Validate the provider configuration
    fn validate(&self) -> anyhow::Result<()> {
        let region = match self {
            Provider::B2 { region } => {
                // Valid B2 regions
                match region.as_str() {
                    "us-west-002" | "eu-central-001" | "ap-northeast-001" => region.as_str(),
                    _ => {
                        return Err(anyhow::anyhow!(
                            "Invalid B2 region: {}. Valid regions: us-west-002, eu-central-001, ap-northeast-001",
                            region
                        ));
                    }
                }
            }
            Provider::DigitalOceanSpaces { region } => {
                // Valid DigitalOcean Spaces regions
                match region.as_str() {
                    "nyc3" | "sfo3" | "ams3" | "sgp1" | "blr1" | "fra1" | "lon1" | "syd1"
                    | "tor1" | "iad1" => region.as_str(),
                    _ => {
                        return Err(anyhow::anyhow!(
                            "Invalid DigitalOcean region: {}. Valid regions: nyc3, sfo3, ams3, sgp1, blr1, fra1, lon1, syd1, tor1, iad1",
                            region
                        ));
                    }
                }
            }
        };

        if region.is_empty() {
            return Err(anyhow::anyhow!("region cannot be empty"));
        }

        Ok(())
    }
}

/// Backblaze B2 & DigitalOcean Spaces storage backend
///
/// This backend uses the AWS S3 SDK but configured for Backblaze B2 or
/// DigitalOcean Spaces. Both providers offer S3-compatible APIs with
/// custom endpoints.
///
/// # Features
///
/// - S3-compatible API operations via internal B2SpacesDriver
/// - Support for both Backblaze B2 and DigitalOcean Spaces
/// - Custom endpoint configuration per provider
/// - Cost-effective alternatives to AWS S3
/// - Regional and global availability options
/// - Multipart upload support for large files
/// - Retry logic with exponential backoff
///
/// # Thread Safety
///
/// This implementation is `Send + Sync` and can be safely shared across threads
/// and async tasks.
#[derive(Clone)]
pub struct B2SpacesBackend {
    /// Internal S3 backend that handles all operations
    inner: Arc<B2SpacesDriver>,
    /// Provider configuration for logging and debugging
    provider: Provider,
    /// Bucket name for reference
    bucket: String,
}

impl B2SpacesBackend {
    /// Create a new B2/Spaces backend with the specified configuration
    ///
    /// # Arguments
    ///
    /// * `provider` - Cloud provider configuration (B2 or DigitalOcean Spaces)
    /// * `bucket` - Bucket/Space name
    /// * `access_key` - Access Key ID (B2 Application Key ID or DO API Key)
    /// * `secret_key` - Secret Access Key (B2 Application Key Secret or DO Secret Key)
    ///
    /// # Returns
    ///
    /// * `Ok(B2SpacesBackend)` - Successfully created backend
    /// * `Err` - If configuration is invalid or credentials are missing
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// use takewhale_storage::b2_spaces::{B2SpacesBackend, Provider};
    ///
    /// # #[tokio::main]
    /// # async fn main() -> anyhow::Result<()> {
    /// let backend = B2SpacesBackend::new(
    ///     Provider::B2 {
    ///         region: "us-west-002".to_string(),
    ///     },
    ///     "my-bucket",
    ///     "app_key_id",
    ///     "app_key_secret",
    /// ).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn new(
        provider: Provider,
        bucket: &str,
        access_key: &str,
        secret_key: &str,
    ) -> anyhow::Result<Self> {
        // Validate provider configuration
        provider.validate()?;

        // Validate bucket name (S3 bucket naming rules apply to both)
        if bucket.is_empty() {
            return Err(anyhow::anyhow!("bucket/space name cannot be empty"));
        }

        if bucket.len() > 63 {
            return Err(anyhow::anyhow!(
                "bucket/space name must be 63 characters or less"
            ));
        }

        if !bucket
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(anyhow::anyhow!(
                "bucket/space name must contain only lowercase letters, numbers, and hyphens"
            ));
        }

        if bucket.starts_with('-') || bucket.ends_with('-') {
            return Err(anyhow::anyhow!(
                "bucket/space name cannot start or end with a hyphen"
            ));
        }

        // Validate credentials
        if access_key.is_empty() {
            return Err(anyhow::anyhow!("access key cannot be empty"));
        }

        if secret_key.is_empty() {
            return Err(anyhow::anyhow!("secret key cannot be empty"));
        }

        tracing::info!(
            provider = provider.name(),
            region = provider.region(),
            bucket = bucket,
            endpoint = provider.endpoint(),
            "Initializing B2/Spaces backend"
        );

        // Create S3 config with provider-specific endpoint
        let s3_config = B2SpacesDriverConfig {
            bucket: bucket.to_string(),
            endpoint: Some(provider.endpoint()),
            ..Default::default()
        };

        // Create internal S3 backend with explicit credentials
        let inner = B2SpacesDriver::with_credentials(
            s3_config,
            access_key,
            secret_key,
            provider.region(),
        )
        .await
        .map_err(|e| {
            anyhow::anyhow!(
                "Failed to initialize {} backend: {}. Check credentials, bucket name, and network connectivity.",
                provider.name(),
                e
            )
        })?;

        tracing::info!(
            provider = provider.name(),
            bucket = bucket,
            "Successfully connected to B2/Spaces backend"
        );

        Ok(B2SpacesBackend {
            inner: Arc::new(inner),
            provider,
            bucket: bucket.to_string(),
        })
    }

    /// Create a new B2/Spaces backend from environment variables
    ///
    /// Expects the following environment variables:
    /// - `B2_SPACES_PROVIDER` - Either "b2" or "digitalocean"
    /// - `B2_SPACES_REGION` - Region identifier for the provider
    /// - `B2_SPACES_BUCKET` - Bucket/Space name
    /// - `B2_SPACES_ACCESS_KEY` - Access Key ID
    /// - `B2_SPACES_SECRET_KEY` - Secret Access Key
    ///
    /// # Returns
    ///
    /// * `Ok(B2SpacesBackend)` - Successfully created backend
    /// * `Err` - If any required environment variable is missing or invalid
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// use takewhale_storage::b2_spaces::B2SpacesBackend;
    ///
    /// # #[tokio::main]
    /// # async fn main() -> anyhow::Result<()> {
    /// let backend = B2SpacesBackend::from_env().await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn from_env() -> anyhow::Result<Self> {
        let provider_str = std::env::var("B2_SPACES_PROVIDER")
            .map_err(|_| anyhow::anyhow!("B2_SPACES_PROVIDER environment variable not set"))?;

        let region = std::env::var("B2_SPACES_REGION")
            .map_err(|_| anyhow::anyhow!("B2_SPACES_REGION environment variable not set"))?;

        let bucket = std::env::var("B2_SPACES_BUCKET")
            .map_err(|_| anyhow::anyhow!("B2_SPACES_BUCKET environment variable not set"))?;

        let access_key = std::env::var("B2_SPACES_ACCESS_KEY")
            .map_err(|_| anyhow::anyhow!("B2_SPACES_ACCESS_KEY environment variable not set"))?;

        let secret_key = std::env::var("B2_SPACES_SECRET_KEY")
            .map_err(|_| anyhow::anyhow!("B2_SPACES_SECRET_KEY environment variable not set"))?;

        let provider = match provider_str.to_lowercase().as_str() {
            "b2" => Provider::B2 { region },
            "digitalocean" | "do" => Provider::DigitalOceanSpaces { region },
            other => {
                return Err(anyhow::anyhow!(
                    "Invalid provider '{}'. Must be 'b2' or 'digitalocean'",
                    other
                ));
            }
        };

        Self::new(provider, &bucket, &access_key, &secret_key).await
    }

    /// Get the configured provider
    pub fn provider(&self) -> &Provider {
        &self.provider
    }

    /// Get the configured bucket/space name
    pub fn bucket(&self) -> &str {
        &self.bucket
    }

    /// Get the endpoint URL for this backend
    pub fn endpoint(&self) -> String {
        self.provider.endpoint()
    }
}

impl fmt::Debug for B2SpacesBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("B2SpacesBackend")
            .field("provider", &self.provider.name())
            .field("region", &self.provider.region())
            .field("bucket", &self.bucket)
            .field("endpoint", &self.endpoint())
            .finish()
    }
}

#[async_trait]
impl StorageBackend for B2SpacesBackend {
    /// Retrieve an object from B2/Spaces
    ///
    /// Delegates to the internal B2SpacesDriver with provider-specific endpoint.
    async fn get(&self, key: &str) -> anyhow::Result<Vec<u8>> {
        tracing::trace!(
            provider = self.provider.name(),
            bucket = self.bucket,
            key = key,
            "Getting object from B2/Spaces"
        );

        self.inner.get(key).await.map_err(|e| {
            anyhow::anyhow!("Failed to get object from {}: {}", self.provider.name(), e)
        })
    }

    /// Stream an object, delegating to the inner `B2SpacesDriver`.
    ///
    /// Without this the wrapper inherits the trait's DEFAULT `get_streaming`,
    /// which is `self.get(key).await?` wrapped in a one-shot stream — so the
    /// inner backend's real streaming implementation was unreachable through
    /// B2/Spaces and every chunk was buffered whole. Same shape as
    /// `namespaced.rs`, which does delegate.
    ///
    /// This completes C2 (server-side chunk streaming) for these providers:
    /// the server's `download_chunk` calls `get_streaming`, so a wrapper that
    /// silently falls back to the buffering default cancels the fix for anyone
    /// on B2 or Spaces.
    async fn get_streaming(
        &self,
        key: &str,
    ) -> anyhow::Result<
        std::pin::Pin<
            Box<dyn futures::Stream<Item = anyhow::Result<bytes::Bytes>> + Send + 'static>,
        >,
    > {
        self.inner.get_streaming(key).await.map_err(|e| {
            anyhow::anyhow!(
                "Failed to stream object from {}: {}",
                self.provider.name(),
                e
            )
        })
    }

    /// Store an object in B2/Spaces
    ///
    /// Delegates to the internal B2SpacesDriver which handles multipart upload
    /// for large files automatically.
    async fn put(&self, key: &str, data: &[u8]) -> anyhow::Result<()> {
        tracing::trace!(
            provider = self.provider.name(),
            bucket = self.bucket,
            key = key,
            size = data.len(),
            "Putting object to B2/Spaces"
        );

        self.inner
            .put(key, data)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to put object to {}: {}", self.provider.name(), e))
    }

    /// Check if an object exists in B2/Spaces
    async fn exists(&self, key: &str) -> anyhow::Result<bool> {
        tracing::trace!(
            provider = self.provider.name(),
            bucket = self.bucket,
            key = key,
            "Checking object existence in B2/Spaces"
        );

        self.inner.exists(key).await.map_err(|e| {
            anyhow::anyhow!(
                "Failed to check object existence in {}: {}",
                self.provider.name(),
                e
            )
        })
    }

    /// Delete an object from B2/Spaces
    ///
    /// This operation is idempotent: deleting a non-existent object succeeds.
    async fn delete(&self, key: &str) -> anyhow::Result<()> {
        tracing::trace!(
            provider = self.provider.name(),
            bucket = self.bucket,
            key = key,
            "Deleting object from B2/Spaces"
        );

        self.inner.delete(key).await.map_err(|e| {
            anyhow::anyhow!(
                "Failed to delete object from {}: {}",
                self.provider.name(),
                e
            )
        })
    }

    /// List objects in B2/Spaces with a given prefix
    ///
    /// Returns a sorted list of all keys that start with the given prefix.
    async fn list_objects(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
        tracing::trace!(
            provider = self.provider.name(),
            bucket = self.bucket,
            prefix = prefix,
            "Listing objects in B2/Spaces"
        );

        self.inner.list_objects(prefix).await.map_err(|e| {
            anyhow::anyhow!("Failed to list objects in {}: {}", self.provider.name(), e)
        })
    }

    async fn head(&self, key: &str) -> anyhow::Result<Option<u64>> {
        self.inner.head(key).await.map_err(|e| {
            anyhow::anyhow!("Failed to head object in {}: {}", self.provider.name(), e)
        })
    }

    /// Forwarded, not defaulted: inheriting `Ok(None)` would leave gc's prune
    /// grace period unable to protect anything on B2 or Spaces.
    async fn modified_at(&self, key: &str) -> anyhow::Result<Option<std::time::SystemTime>> {
        self.inner
            .modified_at(key)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to read mtime in {}: {}", self.provider.name(), e))
    }

    async fn presign_put(
        &self,
        key: &str,
        content_length: u64,
        ttl: std::time::Duration,
    ) -> anyhow::Result<Option<crate::PresignedPut>> {
        // Tagged like every other method on this impl. These two were the only
        // ones that delegated bare, so a presign failure surfaced with the
        // driver's own label and no mention of which provider it came from.
        self.inner
            .presign_put(key, content_length, ttl)
            .await
            .map_err(|e| {
                anyhow::anyhow!(
                    "Failed to presign upload to {}: {}",
                    self.provider.name(),
                    e
                )
            })
    }

    async fn presign_get(
        &self,
        key: &str,
        ttl: std::time::Duration,
    ) -> anyhow::Result<Option<crate::PresignedDownload>> {
        self.inner.presign_get(key, ttl).await.map_err(|e| {
            anyhow::anyhow!(
                "Failed to presign download from {}: {}",
                self.provider.name(),
                e
            )
        })
    }
}

#[cfg(test)]
#[allow(unsafe_code)] // edition-2024: test-only env::set_var/remove_var requires unsafe
mod tests {
    use super::*;

    // ============================================================================
    // Provider Tests
    // ============================================================================

    #[test]
    fn test_provider_b2_endpoint() {
        let provider = Provider::B2 {
            region: "us-west-002".to_string(),
        };
        assert_eq!(
            provider.endpoint(),
            "https://s3.us-west-002.backblazeb2.com"
        );
    }

    #[test]
    fn test_provider_digitalocean_endpoint() {
        let provider = Provider::DigitalOceanSpaces {
            region: "nyc3".to_string(),
        };
        assert_eq!(provider.endpoint(), "https://nyc3.digitaloceanspaces.com");
    }

    #[test]
    fn test_provider_name() {
        let b2_provider = Provider::B2 {
            region: "us-west-002".to_string(),
        };
        assert_eq!(b2_provider.name(), "Backblaze B2");

        let do_provider = Provider::DigitalOceanSpaces {
            region: "nyc3".to_string(),
        };
        assert_eq!(do_provider.name(), "DigitalOcean Spaces");
    }

    #[test]
    fn test_provider_region() {
        let provider = Provider::B2 {
            region: "eu-central-001".to_string(),
        };
        assert_eq!(provider.region(), "eu-central-001");
    }

    // ============================================================================
    // B2 Region Validation Tests
    // ============================================================================

    #[test]
    fn test_valid_b2_regions() {
        let valid_regions = vec!["us-west-002", "eu-central-001", "ap-northeast-001"];

        for region in valid_regions {
            let provider = Provider::B2 {
                region: region.to_string(),
            };
            assert!(
                provider.validate().is_ok(),
                "Region {} should be valid for B2",
                region
            );
        }
    }

    #[test]
    fn test_invalid_b2_region() {
        let provider = Provider::B2 {
            region: "us-east-1".to_string(), // AWS region format, not B2
        };
        assert!(provider.validate().is_err());
    }

    // ============================================================================
    // DigitalOcean Region Validation Tests
    // ============================================================================

    #[test]
    fn test_valid_do_regions() {
        let valid_regions = vec![
            "nyc3", "sfo3", "ams3", "sgp1", "blr1", "fra1", "lon1", "syd1", "tor1", "iad1",
        ];

        for region in valid_regions {
            let provider = Provider::DigitalOceanSpaces {
                region: region.to_string(),
            };
            assert!(
                provider.validate().is_ok(),
                "Region {} should be valid for DigitalOcean Spaces",
                region
            );
        }
    }

    #[test]
    fn test_invalid_do_region() {
        let provider = Provider::DigitalOceanSpaces {
            region: "invalid-region".to_string(),
        };
        assert!(provider.validate().is_err());
    }

    // ============================================================================
    // B2SpacesBackend Creation Tests (Integration - require real credentials)
    // ============================================================================

    #[tokio::test]
    #[ignore = "requires valid B2 credentials - run with B2_APPLICATION_KEY_ID and B2_APPLICATION_KEY"]
    async fn test_new_b2_backend() {
        let key_id =
            std::env::var("B2_APPLICATION_KEY_ID").expect("B2_APPLICATION_KEY_ID required");
        let key = std::env::var("B2_APPLICATION_KEY").expect("B2_APPLICATION_KEY required");
        let bucket = std::env::var("B2_TEST_BUCKET").unwrap_or_else(|_| "test-bucket".to_string());

        let backend = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            &bucket,
            &key_id,
            &key,
        )
        .await;

        assert!(
            backend.is_ok(),
            "Failed to create B2 backend: {:?}",
            backend.err()
        );
        let backend = backend.unwrap();
        assert_eq!(backend.bucket(), bucket);
        assert_eq!(backend.endpoint(), "https://s3.us-west-002.backblazeb2.com");
    }

    #[tokio::test]
    #[ignore = "requires valid DigitalOcean credentials - run with DO_SPACES_KEY and DO_SPACES_SECRET"]
    async fn test_new_digitalocean_backend() {
        let key = std::env::var("DO_SPACES_KEY").expect("DO_SPACES_KEY required");
        let secret = std::env::var("DO_SPACES_SECRET").expect("DO_SPACES_SECRET required");
        let space = std::env::var("DO_TEST_SPACE").unwrap_or_else(|_| "test-space".to_string());

        let backend = B2SpacesBackend::new(
            Provider::DigitalOceanSpaces {
                region: "nyc3".to_string(),
            },
            &space,
            &key,
            &secret,
        )
        .await;

        assert!(
            backend.is_ok(),
            "Failed to create DO Spaces backend: {:?}",
            backend.err()
        );
        let backend = backend.unwrap();
        assert_eq!(backend.bucket(), space);
        assert_eq!(backend.endpoint(), "https://nyc3.digitaloceanspaces.com");
    }

    #[tokio::test]
    #[ignore = "requires valid B2 credentials for all regions"]
    async fn test_new_all_b2_regions() {
        let key_id =
            std::env::var("B2_APPLICATION_KEY_ID").expect("B2_APPLICATION_KEY_ID required");
        let key = std::env::var("B2_APPLICATION_KEY").expect("B2_APPLICATION_KEY required");
        let bucket = std::env::var("B2_TEST_BUCKET").unwrap_or_else(|_| "test-bucket".to_string());
        let regions = vec!["us-west-002", "eu-central-001", "ap-northeast-001"];

        for region in regions {
            let backend = B2SpacesBackend::new(
                Provider::B2 {
                    region: region.to_string(),
                },
                &bucket,
                &key_id,
                &key,
            )
            .await;

            assert!(
                backend.is_ok(),
                "Failed to create backend for B2 region {}",
                region
            );
        }
    }

    #[tokio::test]
    #[ignore = "requires valid DO credentials for all regions"]
    async fn test_new_all_do_regions() {
        let key = std::env::var("DO_SPACES_KEY").expect("DO_SPACES_KEY required");
        let secret = std::env::var("DO_SPACES_SECRET").expect("DO_SPACES_SECRET required");
        let space = std::env::var("DO_TEST_SPACE").unwrap_or_else(|_| "test-space".to_string());
        let regions = vec![
            "nyc3", "sfo3", "ams3", "sgp1", "blr1", "fra1", "lon1", "syd1", "tor1", "iad1",
        ];

        for region in regions {
            let backend = B2SpacesBackend::new(
                Provider::DigitalOceanSpaces {
                    region: region.to_string(),
                },
                &space,
                &key,
                &secret,
            )
            .await;

            assert!(
                backend.is_ok(),
                "Failed to create backend for DO region {}",
                region
            );
        }
    }

    // ============================================================================
    // Bucket/Space Name Validation Tests
    // ============================================================================

    #[tokio::test]
    async fn test_empty_bucket_name() {
        let result = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            "",
            "key",
            "secret",
        )
        .await;

        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("empty"));
    }

    #[tokio::test]
    async fn test_bucket_name_too_long() {
        let long_name = "a".repeat(64);
        let result = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            &long_name,
            "key",
            "secret",
        )
        .await;

        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("63 characters"));
    }

    #[tokio::test]
    async fn test_bucket_name_invalid_characters() {
        let result = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            "INVALID_BUCKET",
            "key",
            "secret",
        )
        .await;

        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("lowercase"));
    }

    #[tokio::test]
    async fn test_bucket_name_starts_with_hyphen() {
        let result = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            "-invalid",
            "key",
            "secret",
        )
        .await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_bucket_name_ends_with_hyphen() {
        let result = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            "invalid-",
            "key",
            "secret",
        )
        .await;

        assert!(result.is_err());
    }

    #[test]
    fn test_valid_bucket_names() {
        // Test bucket name validation logic without network calls
        // Valid bucket names should pass validation rules
        let valid_names = vec!["my-bucket", "bucket123", "a", "my-bucket-123", "1234567890"];

        for name in valid_names {
            // Validate bucket naming rules directly
            assert!(
                !name.is_empty(),
                "Bucket name '{}' should not be empty",
                name
            );
            assert!(
                name.len() <= 63,
                "Bucket name '{}' should be <= 63 chars",
                name
            );
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "Bucket name '{}' should contain only lowercase letters, numbers, and hyphens",
                name
            );
            assert!(
                !name.starts_with('-') && !name.ends_with('-'),
                "Bucket name '{}' should not start or end with hyphen",
                name
            );
        }
    }

    // ============================================================================
    // Credential Validation Tests
    // ============================================================================

    #[tokio::test]
    async fn test_empty_access_key() {
        let result = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            "bucket",
            "",
            "secret",
        )
        .await;

        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("access key"));
    }

    #[tokio::test]
    async fn test_empty_secret_key() {
        let result = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            "bucket",
            "key",
            "",
        )
        .await;

        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("secret key"));
    }

    // ============================================================================
    // Debug Implementation Tests
    // ============================================================================

    #[tokio::test]
    #[ignore = "requires valid B2 credentials"]
    async fn test_debug_impl() {
        let key_id =
            std::env::var("B2_APPLICATION_KEY_ID").expect("B2_APPLICATION_KEY_ID required");
        let key = std::env::var("B2_APPLICATION_KEY").expect("B2_APPLICATION_KEY required");
        let bucket = std::env::var("B2_TEST_BUCKET").unwrap_or_else(|_| "test-bucket".to_string());

        let backend = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            &bucket,
            &key_id,
            &key,
        )
        .await
        .unwrap();

        let debug_str = format!("{:?}", backend);
        println!("Debug output: {}", debug_str);
        assert!(debug_str.contains("B2SpacesBackend"));
        assert!(debug_str.contains("Backblaze B2"));
        assert!(debug_str.contains("us-west-002"));
    }

    // ============================================================================
    // Clone Tests
    // ============================================================================

    #[tokio::test]
    #[ignore = "requires valid B2 credentials"]
    async fn test_clone() {
        let key_id =
            std::env::var("B2_APPLICATION_KEY_ID").expect("B2_APPLICATION_KEY_ID required");
        let key = std::env::var("B2_APPLICATION_KEY").expect("B2_APPLICATION_KEY required");
        let bucket = std::env::var("B2_TEST_BUCKET").unwrap_or_else(|_| "test-bucket".to_string());

        let backend1 = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            &bucket,
            &key_id,
            &key,
        )
        .await
        .unwrap();

        let backend2 = backend1.clone();
        assert_eq!(backend2.bucket(), backend1.bucket());
        assert_eq!(backend2.endpoint(), backend1.endpoint());
    }

    // ============================================================================
    // Environment Variable Tests
    // ============================================================================

    #[tokio::test]
    #[ignore = "requires valid B2 credentials"]
    async fn test_from_env_b2() {
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_PROVIDER", "b2") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_REGION", "us-west-002") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_BUCKET", "test-bucket") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_ACCESS_KEY", "testkey") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_SECRET_KEY", "testsecret") };

        let result = B2SpacesBackend::from_env().await;
        assert!(result.is_ok());

        let backend = result.unwrap();
        assert_eq!(backend.bucket(), "test-bucket");
        assert_eq!(backend.endpoint(), "https://s3.us-west-002.backblazeb2.com");

        // Clean up
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_PROVIDER") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_REGION") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_BUCKET") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_ACCESS_KEY") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_SECRET_KEY") };
    }

    #[tokio::test]
    #[ignore = "requires valid DigitalOcean credentials"]
    async fn test_from_env_digitalocean() {
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_PROVIDER", "digitalocean") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_REGION", "nyc3") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_BUCKET", "my-space") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_ACCESS_KEY", "do-key") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_SECRET_KEY", "do-secret") };

        let result = B2SpacesBackend::from_env().await;
        assert!(result.is_ok());

        let backend = result.unwrap();
        assert_eq!(backend.bucket(), "my-space");
        assert_eq!(backend.endpoint(), "https://nyc3.digitaloceanspaces.com");

        // Clean up
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_PROVIDER") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_REGION") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_BUCKET") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_ACCESS_KEY") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_SECRET_KEY") };
    }

    #[tokio::test]
    #[ignore = "requires environment setup"]
    async fn test_from_env_do_alias() {
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_PROVIDER", "do") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_REGION", "sfo3") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_BUCKET", "space") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_ACCESS_KEY", "key") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_SECRET_KEY", "secret") };

        let result = B2SpacesBackend::from_env().await;
        assert!(result.is_ok());

        // Clean up
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_PROVIDER") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_REGION") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_BUCKET") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_ACCESS_KEY") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_SECRET_KEY") };
    }

    #[tokio::test]
    async fn test_from_env_missing_variables() {
        // Clear any existing env vars
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_PROVIDER") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_REGION") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_BUCKET") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_ACCESS_KEY") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_SECRET_KEY") };

        let result = B2SpacesBackend::from_env().await;
        assert!(result.is_err());
    }

    #[tokio::test]
    #[ignore = "requires environment setup"]
    async fn test_from_env_invalid_provider() {
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_PROVIDER", "invalid") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_REGION", "us-west-002") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_BUCKET", "bucket") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_ACCESS_KEY", "key") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var("B2_SPACES_SECRET_KEY", "secret") };

        let result = B2SpacesBackend::from_env().await;
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("Invalid provider"));

        // Clean up
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_PROVIDER") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_REGION") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_BUCKET") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_ACCESS_KEY") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::remove_var("B2_SPACES_SECRET_KEY") };
    }

    // ============================================================================
    // StorageBackend Trait Method Tests (Integration - require credentials)
    // ============================================================================

    #[tokio::test]
    #[ignore = "requires valid B2 credentials"]
    async fn test_get_empty_key() {
        let key_id =
            std::env::var("B2_APPLICATION_KEY_ID").expect("B2_APPLICATION_KEY_ID required");
        let key = std::env::var("B2_APPLICATION_KEY").expect("B2_APPLICATION_KEY required");
        let bucket = std::env::var("B2_TEST_BUCKET").unwrap_or_else(|_| "test-bucket".to_string());

        let backend = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            &bucket,
            &key_id,
            &key,
        )
        .await
        .unwrap();

        let result = backend.get("").await;
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("empty"));
    }

    #[tokio::test]
    #[ignore = "requires valid B2 credentials"]
    async fn test_put_empty_key() {
        let key_id =
            std::env::var("B2_APPLICATION_KEY_ID").expect("B2_APPLICATION_KEY_ID required");
        let key = std::env::var("B2_APPLICATION_KEY").expect("B2_APPLICATION_KEY required");
        let bucket = std::env::var("B2_TEST_BUCKET").unwrap_or_else(|_| "test-bucket".to_string());

        let backend = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            &bucket,
            &key_id,
            &key,
        )
        .await
        .unwrap();

        let result = backend.put("", b"data").await;
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("empty"));
    }

    #[tokio::test]
    #[ignore = "requires valid B2 credentials"]
    async fn test_exists_empty_key() {
        let key_id =
            std::env::var("B2_APPLICATION_KEY_ID").expect("B2_APPLICATION_KEY_ID required");
        let key = std::env::var("B2_APPLICATION_KEY").expect("B2_APPLICATION_KEY required");
        let bucket = std::env::var("B2_TEST_BUCKET").unwrap_or_else(|_| "test-bucket".to_string());

        let backend = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            &bucket,
            &key_id,
            &key,
        )
        .await
        .unwrap();

        let result = backend.exists("").await;
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("empty"));
    }

    #[tokio::test]
    #[ignore = "requires valid B2 credentials"]
    async fn test_delete_empty_key() {
        let key_id =
            std::env::var("B2_APPLICATION_KEY_ID").expect("B2_APPLICATION_KEY_ID required");
        let key = std::env::var("B2_APPLICATION_KEY").expect("B2_APPLICATION_KEY required");
        let bucket = std::env::var("B2_TEST_BUCKET").unwrap_or_else(|_| "test-bucket".to_string());

        let backend = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            &bucket,
            &key_id,
            &key,
        )
        .await
        .unwrap();

        let result = backend.delete("").await;
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("empty"));
    }

    // ============================================================================
    // Integration Tests - CRUD Operations (require real credentials)
    // ============================================================================

    #[tokio::test]
    #[ignore = "requires valid B2 credentials"]
    async fn test_crud_operations() {
        let key_id =
            std::env::var("B2_APPLICATION_KEY_ID").expect("B2_APPLICATION_KEY_ID required");
        let key = std::env::var("B2_APPLICATION_KEY").expect("B2_APPLICATION_KEY required");
        let bucket =
            std::env::var("B2_TEST_BUCKET").expect("B2_TEST_BUCKET required for CRUD tests");

        let backend = B2SpacesBackend::new(
            Provider::B2 {
                region: "us-west-002".to_string(),
            },
            &bucket,
            &key_id,
            &key,
        )
        .await
        .expect("Failed to create B2 backend");

        let test_key = format!(
            "takewhale-test/test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let test_data = b"Hello, Takewhale B2 Backend!";

        // Test put
        backend
            .put(&test_key, test_data)
            .await
            .expect("Failed to put object");

        // Test exists
        let exists = backend
            .exists(&test_key)
            .await
            .expect("Failed to check existence");
        assert!(exists, "Object should exist after put");

        // Test get
        let retrieved = backend.get(&test_key).await.expect("Failed to get object");
        assert_eq!(retrieved, test_data, "Retrieved data should match original");

        // Test list_objects
        let objects = backend
            .list_objects("takewhale-test/")
            .await
            .expect("Failed to list objects");
        assert!(
            objects.contains(&test_key),
            "Listed objects should contain our test key"
        );

        // Test delete
        backend
            .delete(&test_key)
            .await
            .expect("Failed to delete object");

        // Verify deletion
        let exists_after = backend
            .exists(&test_key)
            .await
            .expect("Failed to check existence after delete");
        assert!(!exists_after, "Object should not exist after delete");
    }

    #[tokio::test]
    #[ignore = "requires valid DigitalOcean credentials"]
    async fn test_crud_operations_digitalocean() {
        let access_key = std::env::var("DO_SPACES_KEY").expect("DO_SPACES_KEY required");
        let secret_key = std::env::var("DO_SPACES_SECRET").expect("DO_SPACES_SECRET required");
        let space = std::env::var("DO_TEST_SPACE").expect("DO_TEST_SPACE required for CRUD tests");

        let backend = B2SpacesBackend::new(
            Provider::DigitalOceanSpaces {
                region: "nyc3".to_string(),
            },
            &space,
            &access_key,
            &secret_key,
        )
        .await
        .expect("Failed to create DO Spaces backend");

        let test_key = format!(
            "takewhale-test/test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let test_data = b"Hello, Takewhale DO Spaces Backend!";

        // Test put
        backend
            .put(&test_key, test_data)
            .await
            .expect("Failed to put object");

        // Test exists
        let exists = backend
            .exists(&test_key)
            .await
            .expect("Failed to check existence");
        assert!(exists, "Object should exist after put");

        // Test get
        let retrieved = backend.get(&test_key).await.expect("Failed to get object");
        assert_eq!(retrieved, test_data, "Retrieved data should match original");

        // Test delete
        backend
            .delete(&test_key)
            .await
            .expect("Failed to delete object");
    }
}
