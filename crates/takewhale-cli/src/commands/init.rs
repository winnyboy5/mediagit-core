// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

// ! Initialize a new Takewhale repository.
//!
//! The `init` command creates a new Takewhale repository with the required
//! directory structure and configuration files.

use anyhow::{Context, Result};
use clap::Parser;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use takewhale_config::{Config, FileSystemStorage, StorageConfig};
use takewhale_storage::LocalBackend;
use takewhale_versioning::{Ref, RefDatabase};
use tracing::info;

/// `--machine` data for `init`.
#[derive(Debug, Clone, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct InitReport {
    pub path: String,
    pub branch: String,
}

/// Initialize a new Takewhale repository
///
/// Creates a new Takewhale repository with the required directory structure,
/// configuration files, and initial branch setup.
#[derive(Parser, Debug)]
#[command(after_help = "EXAMPLES:
    # Initialize repository in current directory
    takewhale init

    # Initialize repository in a specific path
    takewhale init my-project

    # Initialize with custom initial branch name
    takewhale init --initial-branch develop

SEE ALSO:
    takewhale-remote(1), takewhale-clone(1)")]
pub struct InitCmd {
    /// Path to initialize (defaults to current directory)
    #[arg(value_name = "PATH")]
    pub path: Option<String>,

    /// Initial branch name (default: main)
    #[arg(long, value_name = "BRANCH")]
    pub initial_branch: Option<String>,

    /// Compatibility alias: Takewhale repositories always use the .takewhale
    /// layout, so this creates the same structure as a plain init. Commonly
    /// used when seeding a server-side repository directory.
    #[arg(long)]
    pub bare: bool,

    /// Quiet mode - minimal output
    #[arg(short, long)]
    pub quiet: bool,
}

impl InitCmd {
    pub async fn execute(&self) -> Result<()> {
        use crate::output;

        // Determine repository path
        let repo_path = self.get_repo_path()?;

        // Check before any banner: a refused init must not look like it started.
        if repo_path.join(".takewhale").exists() {
            anyhow::bail!("Repository already initialized at {}", repo_path.display());
        }

        if !self.quiet {
            output::header(&format!(
                "Initializing Takewhale repository in {}",
                repo_path.display()
            ));
            // IMP-006: a repository inside a repository is rarely intended.
            if let Some(outer) = repo_path
                .parent()
                .and_then(|p| crate::repo::find_repo_root_from(p).ok())
            {
                output::warning(&format!(
                    "This folder is inside the repository at {}. A second repository will be created here.",
                    outer.display()
                ));
            }
        }

        // Create repository structure
        self.create_directory_structure(&repo_path)
            .context("Failed to create repository structure")?;

        // Initialize storage backend (local for now)
        // LocalBackend will create the "objects" directory automatically
        let storage_path = repo_path.join(".takewhale");
        let _storage: Arc<dyn takewhale_storage::StorageBackend> =
            Arc::new(LocalBackend::new(&storage_path).await?);

        // Initialize reference database (uses direct filesystem, not StorageBackend)
        let refdb = RefDatabase::new(&storage_path);

        // Create initial branch
        let initial_branch = self.initial_branch.as_deref().unwrap_or("main");
        validate_branch_name(initial_branch)?;
        let branch_ref_name = format!("refs/heads/{}", initial_branch);

        // Create HEAD pointing to initial branch (symbolic ref)
        let head = Ref::new_symbolic("HEAD".to_string(), branch_ref_name.clone());
        refdb
            .write(&head)
            .await
            .context("Failed to create HEAD reference")?;

        // Create default configuration
        self.create_default_config(&repo_path, initial_branch)?;

        // Write the layout-v2 LAYOUT marker under the repo's namespace. Must
        // happen after config.toml exists (it carries repo_namespace and
        // repo_id), so we re-derive the (now-namespaced) storage backend via
        // the same factory every other command uses rather than reusing the
        // raw, unwrapped `_storage` constructed above.
        // `create_storage_backend` performs the marker check/write itself
        // (it's one of the two production wrap-points), so no separate call
        // is needed here.
        crate::repo::create_storage_backend(&repo_path)
            .await
            .context("Failed to write LAYOUT marker")?;

        if output::machine_mode() {
            return output::emit_ok(&InitReport {
                path: repo_path.display().to_string(),
                branch: initial_branch.to_string(),
            });
        }

        if !self.quiet {
            output::success(&format!(
                "Initialized empty Takewhale repository in {}",
                repo_path.join(".takewhale").display()
            ));
            output::detail("Initial branch", initial_branch);
            // The one moment this can be said usefully. `key init` refuses on a
            // repository that already holds objects, so the decision is only
            // available between here and the first commit -- and until now
            // nothing told the user that while they could still act on it.
            output::detail(
                "At-rest encryption",
                "off. `takewhale key init` enables it, and only while the repository is empty",
            );
        }

        Ok(())
    }

    fn get_repo_path(&self) -> Result<PathBuf> {
        let path = match &self.path {
            Some(p) => PathBuf::from(p),
            None => std::env::current_dir().context("Failed to get current directory")?,
        };

        fs::create_dir_all(&path)
            .context(format!("Failed to create directory: {}", path.display()))?;
        // Use dunce::canonicalize for cross-platform compatibility
        // This avoids Windows \\?\ prefix in display paths
        dunce::canonicalize(&path).context("Failed to canonicalize path")
    }

    fn create_directory_structure(&self, repo_path: &Path) -> Result<()> {
        info!("Creating .takewhale directory structure");

        let takewhale_dir = repo_path.join(".takewhale");

        // Create main directories
        fs::create_dir(&takewhale_dir).context("Failed to create .takewhale directory")?;

        fs::create_dir(takewhale_dir.join("objects"))
            .context("Failed to create objects directory")?;

        fs::create_dir(takewhale_dir.join("refs")).context("Failed to create refs directory")?;

        fs::create_dir(takewhale_dir.join("refs/heads"))
            .context("Failed to create refs/heads directory")?;

        fs::create_dir(takewhale_dir.join("refs/tags"))
            .context("Failed to create refs/tags directory")?;

        fs::create_dir(takewhale_dir.join("refs/remotes"))
            .context("Failed to create refs/remotes directory")?;

        Ok(())
    }

    fn create_default_config(&self, repo_path: &Path, _initial_branch: &str) -> Result<()> {
        info!("Creating default configuration");

        // Layout v2: default namespace = sanitized basename of the repo root,
        // computed once and persisted so it survives the repo being moved
        // or TAKEWHALE_REPO_NAMESPACE not being set on a later invocation.
        let namespace = repo_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "repo".to_string());

        // Configure filesystem storage
        let config = Config {
            storage: StorageConfig::FileSystem(FileSystemStorage {
                // Relative to the repo root, so a copied or moved repo uses its
                // own objects, not the original's.
                base_path: ".takewhale/objects".to_string(),
                create_dirs: true,
                sync: false,
                file_permissions: "0644".to_string(),
            }),
            cdc_seed: generate_cdc_seed(),
            repo_namespace: Some(takewhale_storage::sanitize_namespace(&namespace)),
            layout_version: takewhale_config::CURRENT_LAYOUT_VERSION,
            repo_id: Some(takewhale_storage::generate_repo_id()),
            ..Config::default()
        };

        let config_path = repo_path.join(".takewhale/config.toml");
        let config_content =
            toml::to_string_pretty(&config).context("Failed to serialize config")?;

        fs::write(&config_path, config_content).context("Failed to write config file")?;

        Ok(())
    }
}

/// Validate `--initial-branch` before it's written into HEAD as a symbolic
/// ref. An empty or malformed name would leave HEAD as e.g.
/// `ref: refs/heads/` — a repo that's born broken.
fn validate_branch_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        anyhow::bail!("initial branch name must not be empty");
    }
    if name.chars().any(char::is_whitespace) {
        anyhow::bail!(
            "initial branch name must not contain whitespace: {:?}",
            name
        );
    }
    if name.starts_with('/') || name.ends_with('/') || name.starts_with('.') || name.ends_with('.')
    {
        anyhow::bail!(
            "initial branch name must not start or end with '/' or '.': {:?}",
            name
        );
    }
    if name.contains("..") || name.contains("@{") || name.ends_with(".lock") {
        anyhow::bail!(
            "initial branch name contains an invalid sequence: {:?}",
            name
        );
    }
    super::utils::reject_device_name(name)?;
    const FORBIDDEN: &[char] = &['~', '^', ':', '?', '*', '[', '`'];
    if name.chars().any(|c| FORBIDDEN.contains(&c)) {
        anyhow::bail!(
            "initial branch name contains an invalid character: {:?}",
            name
        );
    }
    Ok(())
}

/// Generate a fresh per-repo CDC seed for new repositories.
///
/// Draws 32 bytes from the OS RNG and derives the seed via BLAKE3's key
/// derivation function, then discards the random bytes themselves — only the
/// derived seed is persisted. Storing just the seed (vs. seed + secret) is
/// one config field instead of two and leaks nothing extra: the seed only
/// need be unpredictable enough to avoid two independently-created repos
/// colliding, not cryptographically secret.
fn generate_cdc_seed() -> u64 {
    let mut secret = [0u8; 32];
    if getrandom::fill(&mut secret).is_err() {
        // OS RNG unavailable: fall back to legacy unseeded behavior rather
        // than failing `init` entirely.
        return 0;
    }
    let derived = blake3::derive_key("takewhale cdc seed v1", &secret);
    u64::from_le_bytes(derived[..8].try_into().expect("8 bytes"))
}
