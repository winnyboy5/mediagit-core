// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Integration tests for remote repository operations.

use anyhow::Result;
use std::fs;
use std::path::PathBuf;
use takewhale_config::Config;
use tempfile::TempDir;

/// Helper to create a test repository
fn create_test_repo() -> Result<(TempDir, PathBuf)> {
    let temp_dir = TempDir::new()?;
    let repo_path = temp_dir.path().to_path_buf();
    let takewhale_dir = repo_path.join(".takewhale");

    fs::create_dir_all(&takewhale_dir)?;

    // Create default config
    let config = Config::default();
    config.save(&repo_path)?;

    Ok((temp_dir, repo_path))
}

#[tokio::test]
async fn test_add_remote() -> Result<()> {
    let (_temp, repo_path) = create_test_repo()?;

    // Load config
    let mut config = Config::load(&repo_path).await?;

    // Add remote
    config.set_remote("origin", "https://example.com/repo.git");
    config.save(&repo_path)?;

    // Verify remote was added
    let loaded_config = Config::load(&repo_path).await?;
    assert!(loaded_config.remotes.contains_key("origin"));

    let origin = loaded_config.remotes.get("origin").unwrap();
    assert_eq!(origin.url, "https://example.com/repo.git");

    Ok(())
}

#[tokio::test]
async fn test_add_multiple_remotes() -> Result<()> {
    let (_temp, repo_path) = create_test_repo()?;

    let mut config = Config::load(&repo_path).await?;

    // Add multiple remotes
    config.set_remote("origin", "https://example.com/repo.git");
    config.set_remote("upstream", "https://upstream.com/repo.git");
    config.set_remote("backup", "file:///backup/repo");
    config.save(&repo_path)?;

    // Verify all remotes
    let loaded_config = Config::load(&repo_path).await?;
    assert_eq!(loaded_config.remotes.len(), 3);
    assert!(loaded_config.remotes.contains_key("origin"));
    assert!(loaded_config.remotes.contains_key("upstream"));
    assert!(loaded_config.remotes.contains_key("backup"));

    Ok(())
}

#[tokio::test]
async fn test_remove_remote() -> Result<()> {
    let (_temp, repo_path) = create_test_repo()?;

    let mut config = Config::load(&repo_path).await?;

    // Add and then remove remote
    config.set_remote("origin", "https://example.com/repo.git");
    config.save(&repo_path)?;

    let mut loaded_config = Config::load(&repo_path).await?;
    assert!(loaded_config.remotes.contains_key("origin"));

    // Remove remote
    loaded_config.remove_remote("origin");
    loaded_config.save(&repo_path)?;

    // Verify removal
    let final_config = Config::load(&repo_path).await?;
    assert!(!final_config.remotes.contains_key("origin"));

    Ok(())
}

#[tokio::test]
async fn test_list_remotes() -> Result<()> {
    let (_temp, repo_path) = create_test_repo()?;

    let mut config = Config::load(&repo_path).await?;

    // Add remotes
    config.set_remote("origin", "https://example.com/repo.git");
    config.set_remote("upstream", "https://upstream.com/repo.git");
    config.save(&repo_path)?;

    // List remotes
    let loaded_config = Config::load(&repo_path).await?;
    let mut remote_names = loaded_config.list_remotes();
    remote_names.sort();

    assert_eq!(remote_names, vec!["origin", "upstream"]);

    Ok(())
}

#[tokio::test]
async fn test_rename_remote() -> Result<()> {
    let (_temp, repo_path) = create_test_repo()?;

    let mut config = Config::load(&repo_path).await?;

    // Add remote
    config.set_remote("old-name", "https://example.com/repo.git");
    config.save(&repo_path)?;

    // Rename remote
    let mut loaded_config = Config::load(&repo_path).await?;
    let old_remote = loaded_config.remove_remote("old-name").unwrap();
    loaded_config
        .remotes
        .insert("new-name".to_string(), old_remote);
    loaded_config.save(&repo_path)?;

    // Verify rename
    let final_config = Config::load(&repo_path).await?;
    assert!(!final_config.remotes.contains_key("old-name"));
    assert!(final_config.remotes.contains_key("new-name"));

    Ok(())
}

#[tokio::test]
async fn test_set_url() -> Result<()> {
    let (_temp, repo_path) = create_test_repo()?;

    let mut config = Config::load(&repo_path).await?;

    // Add remote
    config.set_remote("origin", "https://example.com/repo.git");
    config.save(&repo_path)?;

    // Change URL
    let mut loaded_config = Config::load(&repo_path).await?;
    let remote = loaded_config.remotes.get_mut("origin").unwrap();
    remote.url = "https://new-example.com/repo.git".to_string();
    loaded_config.save(&repo_path)?;

    // Verify URL change
    let final_config = Config::load(&repo_path).await?;
    let origin = final_config.remotes.get("origin").unwrap();
    assert_eq!(origin.url, "https://new-example.com/repo.git");

    Ok(())
}

#[tokio::test]
async fn test_separate_fetch_push_urls() -> Result<()> {
    let (_temp, repo_path) = create_test_repo()?;

    let mut config = Config::load(&repo_path).await?;

    // Create remote with separate fetch/push URLs
    let mut remote = takewhale_config::RemoteConfig::new("https://example.com/repo.git");
    remote.fetch = Some("https://fetch.example.com/repo.git".to_string());
    remote.push = Some("https://push.example.com/repo.git".to_string());

    config.remotes.insert("origin".to_string(), remote);
    config.save(&repo_path)?;

    // Verify separate URLs
    let loaded_config = Config::load(&repo_path).await?;
    let origin = loaded_config.remotes.get("origin").unwrap();

    assert_eq!(origin.url, "https://example.com/repo.git");
    assert_eq!(origin.fetch_url(), "https://fetch.example.com/repo.git");
    assert_eq!(origin.push_url(), "https://push.example.com/repo.git");

    Ok(())
}

#[tokio::test]
async fn test_default_fetch_push_urls() -> Result<()> {
    let (_temp, repo_path) = create_test_repo()?;

    let mut config = Config::load(&repo_path).await?;

    // Create remote without separate fetch/push URLs
    let remote = takewhale_config::RemoteConfig::new("https://example.com/repo.git");
    config.remotes.insert("origin".to_string(), remote);
    config.save(&repo_path)?;

    // Verify URLs default to main URL
    let loaded_config = Config::load(&repo_path).await?;
    let origin = loaded_config.remotes.get("origin").unwrap();

    assert_eq!(origin.fetch_url(), "https://example.com/repo.git");
    assert_eq!(origin.push_url(), "https://example.com/repo.git");

    Ok(())
}

/// The accessors above were only ever called by these tests. What decides where
/// a push actually GOES is `Config::resolve_push_url`, and until 2026-09-18 it
/// did not exist: `push` resolved through `resolve_remote_url`, which reads
/// `url`. So `takewhale remote set-url --push <new>` stored the value, printed
/// "Changed push URL for 'origin'", `remote show` displayed it -- and the push
/// went to the old server anyway.
///
/// Both halves, because each fails for a different reason: a distinct push URL
/// must be USED, and a remote without one must still fall back to `url` rather
/// than erroring or resolving empty.
#[tokio::test]
async fn resolve_push_url_honours_a_distinct_push_url() -> Result<()> {
    let (_temp, repo_path) = create_test_repo()?;

    let mut config = Config::load(&repo_path).await?;
    let mut remote = takewhale_config::RemoteConfig::new("https://origin.example.com/repo.git");
    remote.push = Some("https://push.example.com/repo.git".to_string());
    config.remotes.insert("origin".to_string(), remote);
    config.save(&repo_path)?;

    let loaded = Config::load(&repo_path).await?;

    assert_eq!(
        loaded.resolve_push_url("origin").unwrap(),
        "https://push.example.com/repo.git",
        "a push must go to the push URL, not to `url`"
    );
    // The fetch side is unchanged and must stay that way.
    assert_eq!(
        loaded.resolve_remote_url("origin").unwrap(),
        "https://origin.example.com/repo.git",
        "setting a push URL must not redirect fetches"
    );

    Ok(())
}

#[tokio::test]
async fn resolve_push_url_falls_back_to_url_when_no_push_url_is_set() -> Result<()> {
    let (_temp, repo_path) = create_test_repo()?;

    let mut config = Config::load(&repo_path).await?;
    config.remotes.insert(
        "origin".to_string(),
        takewhale_config::RemoteConfig::new("https://example.com/repo.git"),
    );
    config.save(&repo_path)?;

    let loaded = Config::load(&repo_path).await?;
    assert_eq!(
        loaded.resolve_push_url("origin").unwrap(),
        "https://example.com/repo.git"
    );

    // A bare URL passed instead of a remote name resolves to itself, matching
    // `resolve_remote_url`.
    assert_eq!(
        loaded
            .resolve_push_url("https://direct.example.com/r.git")
            .unwrap(),
        "https://direct.example.com/r.git"
    );
    assert!(loaded.resolve_push_url("nosuchremote").is_err());

    Ok(())
}

#[tokio::test]
async fn test_get_remote_url() -> Result<()> {
    let (_temp, repo_path) = create_test_repo()?;

    let mut config = Config::load(&repo_path).await?;
    config.set_remote("origin", "https://example.com/repo.git");
    config.save(&repo_path)?;

    let loaded_config = Config::load(&repo_path).await?;
    let url = loaded_config.get_remote_url("origin");

    assert!(url.is_ok());
    assert_eq!(url.unwrap(), "https://example.com/repo.git");

    Ok(())
}

#[tokio::test]
async fn test_get_nonexistent_remote() -> Result<()> {
    let (_temp, repo_path) = create_test_repo()?;

    let config = Config::load(&repo_path).await?;
    let url = config.get_remote_url("nonexistent");

    assert!(url.is_err());
    assert!(url.unwrap_err().contains("not found"));

    Ok(())
}

#[tokio::test]
async fn test_remote_persistence() -> Result<()> {
    let (_temp, repo_path) = create_test_repo()?;

    // Add remotes in one session
    {
        let mut config = Config::load(&repo_path).await?;
        config.set_remote("origin", "https://example.com/repo.git");
        config.set_remote("upstream", "https://upstream.com/repo.git");
        config.save(&repo_path)?;
    }

    // Verify persistence in new session
    {
        let loaded_config = Config::load(&repo_path).await?;
        assert_eq!(loaded_config.remotes.len(), 2);
        assert!(loaded_config.remotes.contains_key("origin"));
        assert!(loaded_config.remotes.contains_key("upstream"));
    }

    Ok(())
}

#[tokio::test]
async fn test_config_format() -> Result<()> {
    let (_temp, repo_path) = create_test_repo()?;

    let mut config = Config::load(&repo_path).await?;

    // Add remote with all fields
    let mut remote = takewhale_config::RemoteConfig::new("https://example.com/repo.git");
    remote.fetch = Some("https://fetch.example.com/repo.git".to_string());
    remote.push = Some("https://push.example.com/repo.git".to_string());

    config.remotes.insert("origin".to_string(), remote);
    config.save(&repo_path)?;

    // Read config file directly
    let config_path = repo_path.join(".takewhale/config.toml");
    let content = fs::read_to_string(config_path)?;

    // Verify TOML format contains expected sections
    assert!(content.contains("[remotes.origin]"));
    assert!(content.contains("url = \"https://example.com/repo.git\""));
    assert!(content.contains("fetch = \"https://fetch.example.com/repo.git\""));
    assert!(content.contains("push = \"https://push.example.com/repo.git\""));

    Ok(())
}

// URL validation tests are in the remote.rs module itself
// These integration tests focus on the config persistence and API
