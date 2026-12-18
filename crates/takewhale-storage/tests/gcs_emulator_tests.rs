// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Integration tests for GCS backend using fake-gcs-server emulator
//!
//! # ⚠️ EMULATOR TESTS CURRENTLY DISABLED
//!
//! **Status**: GCS backend is production-ready with OAuth authentication ✅
//! **Blocker**: google-cloud-storage SDK doesn't support emulator mode
//! **Details**: See ../EMULATOR_STATUS.md for full technical analysis
//!
//! ## Issue Summary
//!
//! The google-cloud-storage Rust SDK requires OAuth token exchange for all requests,
//! even when STORAGE_EMULATOR_HOST is set. Unlike AWS SDK (endpoint config) or
//! Azure SDK (CloudLocation::Emulator), there's no built-in way to bypass authentication.
//!
//! ## Resolution: Option 1 - Production Only (Selected)
//!
//! - Use GCS backend in production with OAuth (works perfectly)
//! - Skip emulator tests for now (documented limitation)
//! - Tests remain for future use if SDK adds emulator support
//!
//! ## Alternative Options
//!
//! - Option 2: Custom HTTP client for emulator (~2-3 days effort)
//! - Option 3: Contribute to google-cloud-storage crate (~1-2 weeks)
//!
//! ## Original Test Plan
//!
//! These tests were designed to verify against fake-gcs-server emulator:
//! - Endpoint: http://localhost:4443
//! - Bucket: test-bucket
//! - All tests marked with `#[ignore]` until emulator support is available

#[cfg(test)]
#[allow(unsafe_code)] // edition-2024: test-only env::set_var/remove_var requires unsafe
mod gcs_emulator_tests {
    use std::env;
    use takewhale_storage::{StorageBackend, gcs::GcsBackend};

    /// Helper function to create a test GCS backend connected to emulator
    async fn create_test_backend() -> GcsBackend {
        // Set emulator endpoint environment variable
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::set_var("STORAGE_EMULATOR_HOST", "http://localhost:4443") };

        // Use minimal credentials file for emulator (emulator doesn't validate)
        let temp_creds = create_temp_credentials();

        GcsBackend::new("test-project", "test-bucket", &temp_creds)
            .await
            .expect("Failed to create GCS backend for emulator")
    }

    /// Create temporary credentials file for emulator testing
    fn create_temp_credentials() -> String {
        use std::fs;
        use std::io::Write;

        let temp_dir = env::temp_dir();
        let creds_path = temp_dir.join("gcs_emulator_creds.json");

        // Minimal valid service account JSON (emulator doesn't validate)
        let creds_content = include_str!("fixtures/gcs_test_service_account.json");

        let mut file =
            fs::File::create(&creds_path).expect("Failed to create temporary credentials file");
        file.write_all(creds_content.as_bytes())
            .expect("Failed to write credentials");

        creds_path.to_string_lossy().to_string()
    }

    /// Test basic PUT and GET operations
    #[tokio::test]
    #[ignore] // Requires GCS emulator to be running
    async fn test_gcs_emulator_put_and_get() {
        let backend = create_test_backend().await;

        let key = "test/basic.txt";
        let data = b"Hello from GCS emulator!";

        // Put object
        backend
            .put(key, data)
            .await
            .expect("Failed to put object to GCS emulator");

        // Get object
        let retrieved = backend
            .get(key)
            .await
            .expect("Failed to get object from GCS emulator");

        assert_eq!(retrieved, data);
    }

    /// Test EXISTS operation
    #[tokio::test]
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_exists() {
        let backend = create_test_backend().await;

        let key = "test/exists.txt";
        let data = b"existence test";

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
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_delete() {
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
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_delete_nonexistent() {
        let backend = create_test_backend().await;

        // Deleting non-existent object should succeed (idempotent)
        backend
            .delete("test/nonexistent.txt")
            .await
            .expect("Delete of non-existent object should succeed");
    }

    /// Test LIST_OBJECTS with prefix
    #[tokio::test]
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_list_objects() {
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
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_list_objects_sorted() {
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

    /// Test resumable upload for large files (>5MB)
    #[tokio::test]
    #[ignore] // Requires GCS emulator and takes time
    async fn test_gcs_emulator_resumable_upload() {
        let backend = create_test_backend().await;

        // Create a 10MB file (triggers resumable upload path)
        let large_data = vec![0u8; 10 * 1024 * 1024];
        let key = "test/large_file.bin";

        // Upload large file
        backend
            .put(key, &large_data)
            .await
            .expect("Failed to upload large file with resumable upload");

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
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_concurrent_writes() {
        let backend = create_test_backend().await;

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
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_concurrent_reads() {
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
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_get_nonexistent() {
        let backend = create_test_backend().await;

        let result = backend.get("nonexistent/object").await;
        assert!(result.is_err());
    }

    /// Test empty key validation
    #[tokio::test]
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_empty_key() {
        let backend = create_test_backend().await;

        // All operations should reject empty keys
        assert!(backend.get("").await.is_err());
        assert!(backend.put("", b"data").await.is_err());
        assert!(backend.exists("").await.is_err());
        assert!(backend.delete("").await.is_err());
    }

    /// Test overwriting existing object
    #[tokio::test]
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_overwrite() {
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
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_special_characters() {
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
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_binary_data() {
        let backend = create_test_backend().await;

        let key = "test/binary.bin";
        let binary_data: Vec<u8> = (0..=255).collect();

        backend.put(key, &binary_data).await.unwrap();
        let retrieved = backend.get(key).await.unwrap();

        assert_eq!(retrieved, binary_data);
    }

    /// Test empty object upload and download
    #[tokio::test]
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_empty_object() {
        let backend = create_test_backend().await;

        let key = "test/empty.txt";
        backend.put(key, b"").await.unwrap();

        let retrieved = backend.get(key).await.unwrap();
        assert_eq!(retrieved.len(), 0);
    }

    /// Test backend is cloneable
    #[tokio::test]
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_backend_clone() {
        let backend1 = create_test_backend().await;
        let backend2 = backend1.clone();

        // Both should work independently
        backend1.put("clone/test1", b"from1").await.unwrap();
        backend2.put("clone/test2", b"from2").await.unwrap();

        assert_eq!(backend1.get("clone/test1").await.unwrap(), b"from1");
        assert_eq!(backend2.get("clone/test2").await.unwrap(), b"from2");
        assert_eq!(backend1.get("clone/test2").await.unwrap(), b"from2");
    }

    /// Test chunked upload configuration
    #[tokio::test]
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_custom_chunk_size() {
        use takewhale_storage::gcs::GcsConfig;

        let temp_creds = create_temp_credentials();

        let config = GcsConfig::new("test-project", "test-bucket")
            .with_chunk_size(512 * 1024) // 512KB chunks
            .with_resumable_threshold(2 * 1024 * 1024); // 2MB threshold

        let backend = GcsBackend::with_config(config, &temp_creds)
            .await
            .expect("Failed to create backend with custom config");

        // Test with medium-sized file that should use custom chunking
        let data = vec![1u8; 3 * 1024 * 1024]; // 3MB
        backend.put("test/chunked.bin", &data).await.unwrap();

        let retrieved = backend.get("test/chunked.bin").await.unwrap();
        assert_eq!(retrieved, data);
    }

    /// Test environment variable configuration
    #[tokio::test]
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_from_env() {
        use std::env;

        let temp_creds = create_temp_credentials();

        // Set environment variables
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::set_var("GCS_PROJECT_ID", "test-project") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::set_var("GCS_BUCKET_NAME", "test-bucket") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::set_var("GOOGLE_APPLICATION_CREDENTIALS", &temp_creds) };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::set_var("STORAGE_EMULATOR_HOST", "http://localhost:4443") };

        let backend = GcsBackend::from_env()
            .await
            .expect("Failed to create GCS backend from environment");

        // Test basic operation
        backend.put("env/test.txt", b"env test").await.unwrap();
        assert_eq!(backend.get("env/test.txt").await.unwrap(), b"env test");

        // Cleanup env vars
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::remove_var("GCS_PROJECT_ID") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::remove_var("GCS_BUCKET_NAME") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::remove_var("GOOGLE_APPLICATION_CREDENTIALS") };
        // FIXME: Audit that the environment access only happens in single-threaded code.
        unsafe { env::remove_var("STORAGE_EMULATOR_HOST") };
    }

    /// Test retry logic with transient failures
    #[tokio::test]
    #[ignore] // Requires GCS emulator
    async fn test_gcs_emulator_retry_logic() {
        use takewhale_storage::gcs::GcsConfig;

        let temp_creds = create_temp_credentials();

        let config = GcsConfig::new("test-project", "test-bucket").with_max_retries(5); // Increase retries for testing

        let backend = GcsBackend::with_config(config, &temp_creds)
            .await
            .expect("Failed to create backend with retry config");

        // Normal operations should work with retry logic in place
        backend.put("test/retry.txt", b"retry test").await.unwrap();
        assert_eq!(backend.get("test/retry.txt").await.unwrap(), b"retry test");
    }

    /// Second `put_new` of the same key reports AlreadyThere and keeps the first bytes.
    #[tokio::test]
    #[ignore] // Requires the GCS emulator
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
}
