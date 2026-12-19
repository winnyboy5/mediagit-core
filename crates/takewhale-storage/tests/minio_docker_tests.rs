// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Integration tests for MinIO backend using Docker container
//!
//! These tests verify the MinIO backend implementation against a real MinIO instance
//! running in Docker. They test S3-compatible API compliance, self-hosted deployment
//! scenarios, and all CRUD operations.
//!
//! # Prerequisites
//!
//! MinIO must be running before executing these tests:
//! ```bash
//! cd crates/takewhale-storage
//! docker-compose up -d minio minio-init
//! ```
//!
//! # Configuration
//!
//! Tests use the following MinIO configuration:
//! - Endpoint: http://localhost:9000
//! - Access Key: minioadmin
//! - Secret Key: minioadmin
//! - Bucket: test-bucket (created by minio-init container)
//!
//! # Env overrides (defaults above when unset), e.g. to run against AWS S3
//!
//! - `TW_S3_TEST_ENDPOINT` (set to empty = `https://s3.<region>.amazonaws.com`, virtual-host style)
//! - `TW_S3_TEST_BUCKET`, `TW_S3_TEST_PREFIX` (key prefix, default none)
//! - `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_REGION` (default us-east-1)

#[cfg(test)]
#[allow(unsafe_code)] // edition-2024: test-only env::set_var/remove_var requires unsafe
mod minio_docker_tests {
    use takewhale_storage::{
        StorageBackend,
        minio::{MinIOBackend, MinIOConfig},
    };

    /// Helper function to create a test MinIO backend
    async fn create_test_backend() -> MinIOBackend {
        // reqwest (rustls-no-provider) needs a provider before any client is built.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let env = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
        let region = env("AWS_REGION", "us-east-1");
        let endpoint = env("TW_S3_TEST_ENDPOINT", "http://localhost:9000");
        let aws = endpoint.is_empty();
        MinIOBackend::with_config(MinIOConfig {
            endpoint: if aws {
                format!("https://s3.{region}.amazonaws.com")
            } else {
                endpoint
            },
            bucket: env("TW_S3_TEST_BUCKET", "test-bucket"),
            access_key: env("AWS_ACCESS_KEY_ID", "minioadmin"),
            secret_key: env("AWS_SECRET_ACCESS_KEY", "minioadmin"),
            prefix: env("TW_S3_TEST_PREFIX", ""),
            region,
            path_style: !aws,
            ..Default::default()
        })
        .await
        .expect("Failed to create MinIO backend")
    }

    /// Test basic PUT and GET operations
    #[tokio::test]
    #[ignore] // Requires MinIO to be running
    async fn test_minio_put_and_get() {
        let backend = create_test_backend().await;

        let key = "test/basic.txt";
        let data = b"Hello from MinIO!";

        // Put object
        backend
            .put(key, data)
            .await
            .expect("Failed to put object to MinIO");

        // Get object
        let retrieved = backend
            .get(key)
            .await
            .expect("Failed to get object from MinIO");

        assert_eq!(retrieved, data);
    }

    /// gc's prune grace period needs a real age. Inheriting the trait's
    /// `Ok(None)` makes gc keep every candidate forever.
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_modified_at() {
        let backend = create_test_backend().await;
        let key = "test/mtime.txt";
        let before = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
        backend.put(key, b"age").await.expect("put");
        let mtime = backend
            .modified_at(key)
            .await
            .expect("modified_at")
            .expect("MinIO must report an mtime");
        let after = std::time::SystemTime::now() + std::time::Duration::from_secs(120);
        assert!(
            mtime > before && mtime < after,
            "mtime {mtime:?} not near now"
        );
        backend.delete(key).await.expect("delete");
        assert!(backend.modified_at(key).await.expect("absent").is_none());
    }

    /// Test EXISTS operation
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_exists() {
        let backend = create_test_backend().await;

        let key = "test/exists.txt";
        let data = b"existence test";

        // Cleanup from previous runs
        let _ = backend.delete(key).await;

        // Should not exist initially
        assert!(
            !backend.exists(key).await.unwrap(),
            "Object should not exist before creation"
        );

        // Put object
        backend.put(key, data).await.unwrap();

        // Should exist now
        assert!(
            backend.exists(key).await.unwrap(),
            "Object should exist after creation"
        );
    }

    /// Test DELETE operation
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_delete() {
        let backend = create_test_backend().await;

        let key = "test/delete.txt";
        let data = b"delete me";

        // Create object
        backend.put(key, data).await.unwrap();
        assert!(backend.exists(key).await.unwrap());

        // Delete object
        backend.delete(key).await.unwrap();

        // Should not exist after deletion
        assert!(!backend.exists(key).await.unwrap());
    }

    /// Test idempotent DELETE
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_delete_nonexistent() {
        let backend = create_test_backend().await;

        // Deleting non-existent object should succeed (idempotent)
        backend
            .delete("test/nonexistent.txt")
            .await
            .expect("Delete of non-existent object should succeed");
    }

    /// Test LIST_OBJECTS with prefix
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_list_objects() {
        let backend = create_test_backend().await;

        // Create multiple objects with different prefixes
        backend.put("images/photo1.jpg", b"photo1").await.unwrap();
        backend.put("images/photo2.jpg", b"photo2").await.unwrap();
        backend.put("videos/video1.mp4", b"video1").await.unwrap();
        backend.put("documents/doc1.pdf", b"doc1").await.unwrap();

        // List all images
        let images = backend.list_objects("images/").await.unwrap();
        assert_eq!(images.len(), 2);
        assert!(images.contains(&"images/photo1.jpg".to_string()));
        assert!(images.contains(&"images/photo2.jpg".to_string()));

        // List all objects
        let all = backend.list_objects("").await.unwrap();
        assert!(all.len() >= 4);
    }

    /// Test list_objects returns sorted results
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_list_objects_sorted() {
        let backend = create_test_backend().await;

        // Create objects in random order
        backend.put("list/z_file", b"z").await.unwrap();
        backend.put("list/a_file", b"a").await.unwrap();
        backend.put("list/m_file", b"m").await.unwrap();

        let objects = backend.list_objects("list/").await.unwrap();

        assert_eq!(objects.len(), 3);
        assert_eq!(objects[0], "list/a_file");
        assert_eq!(objects[1], "list/m_file");
        assert_eq!(objects[2], "list/z_file");
    }

    /// Test large file upload
    #[tokio::test]
    #[ignore] // Requires MinIO and takes time
    async fn test_minio_large_file() {
        let backend = create_test_backend().await;

        // Create a 10MB file
        let large_data = vec![0u8; 10 * 1024 * 1024];
        let key = "test/large_file.bin";

        // Upload large file
        backend
            .put(key, &large_data)
            .await
            .expect("Failed to upload large file");

        // Verify file exists
        assert!(backend.exists(key).await.unwrap());

        // Download and verify
        let retrieved = backend.get(key).await.unwrap();
        assert_eq!(retrieved.len(), large_data.len());
        assert_eq!(retrieved, large_data);

        // Cleanup
        backend.delete(key).await.unwrap();
    }

    /// Test concurrent PUT operations
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_concurrent_writes() {
        let backend = create_test_backend().await;

        // Cleanup any existing concurrent test objects from previous runs
        if let Ok(existing) = backend.list_objects("concurrent/").await {
            for key in existing {
                let _ = backend.delete(&key).await;
            }
        }

        let mut handles = vec![];

        for i in 0..10 {
            let backend_clone = backend.clone();
            let handle = tokio::spawn(async move {
                let key = format!("concurrent/write_{}", i);
                let data = format!("data_{}", i);
                backend_clone
                    .put(&key, data.as_bytes())
                    .await
                    .expect("Concurrent write failed");
            });
            handles.push(handle);
        }

        // Wait for all writes to complete
        for handle in handles {
            handle.await.unwrap();
        }

        // Verify all objects exist
        let objects = backend.list_objects("concurrent/").await.unwrap();
        assert_eq!(objects.len(), 10);
    }

    /// Test concurrent GET operations
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_concurrent_reads() {
        let backend = create_test_backend().await;

        // Create a test object
        let key = "concurrent/read_test";
        let data = b"concurrent read data";
        backend.put(key, data).await.unwrap();

        let mut handles = vec![];

        for _ in 0..100 {
            let backend_clone = backend.clone();
            let handle = tokio::spawn(async move {
                let retrieved = backend_clone
                    .get("concurrent/read_test")
                    .await
                    .expect("Concurrent read failed");
                assert_eq!(retrieved, b"concurrent read data");
            });
            handles.push(handle);
        }

        // Wait for all reads to complete
        for handle in handles {
            handle.await.unwrap();
        }
    }

    /// Test GET of non-existent object returns error
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_get_nonexistent() {
        let backend = create_test_backend().await;

        let result = backend.get("nonexistent/object").await;
        assert!(result.is_err());
    }

    /// Test empty key validation
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_empty_key() {
        let backend = create_test_backend().await;

        // All operations should reject empty keys
        assert!(backend.get("").await.is_err());
        assert!(backend.put("", b"data").await.is_err());
        assert!(backend.exists("").await.is_err());
        assert!(backend.delete("").await.is_err());
    }

    /// Test overwriting existing object
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_overwrite() {
        let backend = create_test_backend().await;

        let key = "test/overwrite.txt";

        // Initial write
        backend.put(key, b"original").await.unwrap();
        assert_eq!(backend.get(key).await.unwrap(), b"original");

        // Overwrite
        backend.put(key, b"updated").await.unwrap();
        assert_eq!(backend.get(key).await.unwrap(), b"updated");
    }

    /// Test objects with special characters in keys
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_special_characters() {
        let backend = create_test_backend().await;

        let keys = vec![
            "test/with spaces.txt",
            "test/with-dashes.txt",
            "test/with_underscores.txt",
            "test/with.dots.txt",
            "test/with/nested/path.txt",
        ];

        for key in &keys {
            backend.put(key, b"data").await.unwrap();
            assert!(backend.exists(key).await.unwrap());
            assert_eq!(backend.get(key).await.unwrap(), b"data");
        }
    }

    /// Test binary data roundtrip
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_binary_data() {
        let backend = create_test_backend().await;

        let key = "test/binary.bin";
        let binary_data: Vec<u8> = (0..=255).collect();

        backend.put(key, &binary_data).await.unwrap();
        let retrieved = backend.get(key).await.unwrap();

        assert_eq!(retrieved, binary_data);
    }

    /// Test empty file upload and download
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_empty_file() {
        let backend = create_test_backend().await;

        let key = "test/empty.txt";
        backend.put(key, b"").await.unwrap();

        let retrieved = backend.get(key).await.unwrap();
        assert_eq!(retrieved.len(), 0);
    }

    /// Test backend is cloneable
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_backend_clone() {
        let backend1 = create_test_backend().await;
        let backend2 = backend1.clone();

        // Both should work independently
        backend1.put("clone/test1", b"from1").await.unwrap();
        backend2.put("clone/test2", b"from2").await.unwrap();

        assert_eq!(backend1.get("clone/test1").await.unwrap(), b"from1");
        assert_eq!(backend2.get("clone/test2").await.unwrap(), b"from2");
        assert_eq!(backend1.get("clone/test2").await.unwrap(), b"from2");
    }

    /// Test S3-compatible API path-style addressing
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_path_style_addressing() {
        let backend = create_test_backend().await;

        // MinIO uses path-style by default: http://endpoint/bucket/key
        // This should work correctly
        backend
            .put("path/style/test.txt", b"path style")
            .await
            .unwrap();
        assert_eq!(
            backend.get("path/style/test.txt").await.unwrap(),
            b"path style"
        );
    }

    /// Test environment variable configuration
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn test_minio_from_env() {
        use std::env;

        // Set environment variables
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::set_var("MINIO_ENDPOINT", "http://localhost:9000") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::set_var("MINIO_BUCKET", "test-bucket") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::set_var("MINIO_ACCESS_KEY", "minioadmin") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::set_var("MINIO_SECRET_KEY", "minioadmin") };

        let backend = MinIOBackend::from_env()
            .await
            .expect("Failed to create MinIO backend from environment");

        // Test basic operation
        backend.put("env/test.txt", b"env test").await.unwrap();
        assert_eq!(backend.get("env/test.txt").await.unwrap(), b"env test");

        // Cleanup env vars
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::remove_var("MINIO_ENDPOINT") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::remove_var("MINIO_BUCKET") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::remove_var("MINIO_ACCESS_KEY") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::remove_var("MINIO_SECRET_KEY") };
    }

    /// Second `put_new` of the same key reports AlreadyThere and keeps the first bytes.
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn put_new_twice_never_rewrites() {
        use takewhale_storage::PutOutcome;
        let backend = create_test_backend().await;
        let key = format!(
            "chunks/put-new-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        assert_eq!(
            backend.put_new(&key, b"one").await.unwrap(),
            PutOutcome::Stored
        );
        assert_eq!(
            backend.put_new(&key, b"two").await.unwrap(),
            PutOutcome::AlreadyThere
        );
        assert_eq!(backend.get(&key).await.unwrap(), b"one");
        backend.delete(&key).await.unwrap();
    }

    /// The presigned URL is write-once: the second PUT of the same key is a 412.
    #[tokio::test]
    #[ignore] // Requires MinIO
    async fn presigned_put_twice_second_is_412() {
        let backend = create_test_backend().await;
        let key = format!(
            "chunks/presigned-new-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let p = backend
            .presign_put(&key, 3, std::time::Duration::from_secs(300))
            .await
            .unwrap()
            .expect("backend presigns");
        let put = |body: &'static [u8]| {
            let mut req = reqwest::Client::new().put(&p.url).body(body);
            for (k, v) in &p.required_headers {
                req = req.header(k, v);
            }
            async move { req.send().await.unwrap().status().as_u16() }
        };
        assert!(put(b"one").await / 100 == 2);
        assert_eq!(put(b"two").await, 412);
        assert_eq!(backend.get(&key).await.unwrap(), b"one");
        backend.delete(&key).await.unwrap();
    }
}
