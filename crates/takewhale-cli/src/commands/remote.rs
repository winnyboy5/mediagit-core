// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

use super::super::repo::find_repo_root;
use anyhow::Result;
use clap::{Parser, Subcommand};
use console::style;
use serde::Serialize;
use takewhale_config::Config;

use crate::output;

/// `--machine` data for `remote list|add|remove|rename|set-url`: the resulting remote set.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct RemotesReport {
    pub remotes: Vec<RemoteReport>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct RemoteReport {
    pub name: String,
    pub url: String,
    /// Set only when the remote has its own push URL (`remote set-url --push`).
    pub push_url: Option<String>,
}

/// One hosted repository (`remote repos`).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct HostedRepoReport {
    pub name: String,
    #[cfg_attr(test, ts(type = "number"))]
    pub size_bytes: u64,
    #[cfg_attr(test, ts(type = "number | null"))]
    pub object_count: Option<u64>,
    /// Unix seconds.
    #[cfg_attr(test, ts(type = "number"))]
    pub last_modified: u64,
}

/// `--machine` data for `remote repos list`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct HostedReposReport {
    pub server: String,
    pub repos: Vec<HostedRepoReport>,
}

/// `--machine` data for `remote repos create|delete`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct HostedRepoActionReport {
    /// `create` or `delete`.
    pub action: String,
    pub server: String,
    pub name: String,
    /// `create`: the new repository.
    pub repo: Option<HostedRepoReport>,
    /// `delete`: the server unregistered it.
    pub deleted: bool,
    /// `delete`: the repository's data was NOT removed from the storage
    /// backend (bucket-backed servers keep it). Surface this as a warning.
    pub storage_retained: bool,
    pub backend: Option<String>,
}

fn hosted(r: takewhale_protocol::RepoSummary) -> HostedRepoReport {
    HostedRepoReport {
        name: r.name,
        size_bytes: r.size_bytes,
        object_count: r.object_count,
        last_modified: r.last_modified,
    }
}

/// `--machine` data for `remote show`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct RemoteShowReport {
    pub name: String,
    pub fetch_url: String,
    pub push_url: String,
    /// The server answered. When `false`, `error` says why and `branches`
    /// lists only what is cached locally.
    pub reachable: bool,
    pub error: Option<String>,
    pub head_branch: Option<String>,
    /// Branch names on the remote (short, no `refs/heads/`).
    pub branches: Vec<String>,
}

/// `--machine` data for `remote ls-tree`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct LsTreeReport {
    pub remote: String,
    /// The ref that was listed (the server default when `--ref` is omitted).
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Directory listed; empty for the repository root.
    pub path: String,
    pub entries: Vec<LsTreeEntryReport>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct LsTreeEntryReport {
    pub name: String,
    /// Repository-relative path (`path` + `name`).
    pub path: String,
    /// `file` or `dir`.
    pub kind: String,
    /// Blob size; `None` for directories or when the server cannot tell.
    #[cfg_attr(test, ts(type = "number | null"))]
    pub size: Option<u64>,
    pub oid: String,
}

/// `--machine` data for `remote ping`. A report: exit 0 either way.
#[derive(Debug, Clone, Serialize)]
pub struct PingReport {
    pub reachable: bool,
    /// HTTP status of the answer (any status means reachable).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// From the `/healthz` body when `service == "takewhale-server"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// `refused`, `timeout`, `dns`, `tls` or `other` when not reachable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
}

const PING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
const PING_BODY_CAP: usize = 4096;

fn ping_reason(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        return "timeout";
    }
    let mut chain = String::new();
    let mut src: Option<&dyn std::error::Error> = Some(e);
    while let Some(s) = src {
        if let Some(io) = s.downcast_ref::<std::io::Error>()
            && io.kind() == std::io::ErrorKind::ConnectionRefused
        {
            return "refused";
        }
        chain.push_str(&s.to_string().to_lowercase());
        chain.push(' ');
        src = s.source();
    }
    if chain.contains("refused") {
        "refused"
    } else if chain.contains("dns")
        || chain.contains("resolve")
        || chain.contains("lookup")
        || chain.contains("no such host")
        || chain.contains("name or service")
    {
        "dns"
    } else if chain.contains("tls") || chain.contains("certificate") || chain.contains("handshake")
    {
        "tls"
    } else {
        "other"
    }
}

/// `localhost` or any loopback address (all of 127.0.0.0/8, `::1`).
fn is_loopback_origin(origin: &str) -> bool {
    match url::Url::parse(origin).ok().as_ref().and_then(|u| u.host()) {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

async fn ping(url: &str) -> Result<()> {
    let bad = || {
        output::CodedError::new(
            "invalid_args",
            "ping needs a server address starting with http:// or https://",
        )
    };
    let parsed = url::Url::parse(url).map_err(|_| bad())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(bad().into());
    }
    // Origin only: no userinfo, no path, nothing secret to print or send.
    let origin = crate::repo::remote_origin(url).ok_or_else(bad)?;

    takewhale_protocol::ensure_crypto_provider();
    // A redirect is an answer, not something to chase (it could lead anywhere).
    let mut builder = reqwest::Client::builder()
        .timeout(PING_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none());
    // A local server is never behind the user's proxy; remote hosts keep env proxies.
    if is_loopback_origin(&origin) {
        builder = builder.no_proxy();
    }
    let client = builder.build()?;
    let report = match client.get(format!("{origin}/healthz")).send().await {
        Err(e) => PingReport {
            reachable: false,
            status: None,
            version: None,
            reason: Some(ping_reason(&e)),
        },
        Ok(mut resp) => {
            let status = resp.status().as_u16();
            let mut body = Vec::with_capacity(PING_BODY_CAP);
            // A body that stalls or breaks after the headers still proves the
            // server answered, so read errors only end the read.
            while body.len() < PING_BODY_CAP {
                match resp.chunk().await {
                    Ok(Some(c)) => body.extend_from_slice(&c),
                    _ => break,
                }
            }
            body.truncate(PING_BODY_CAP);
            let version = serde_json::from_slice::<serde_json::Value>(&body)
                .ok()
                .filter(|v| v["service"] == "takewhale-server")
                .and_then(|v| v["version"].as_str().map(str::to_owned));
            PingReport {
                reachable: true,
                status: Some(status),
                version,
                reason: None,
            }
        }
    };
    if output::machine_mode() {
        return output::emit_ok(&report);
    }
    match (&report.status, report.reason) {
        (Some(s), _) => println!(
            "{origin} answered ({s}){}",
            report
                .version
                .as_ref()
                .map(|v| format!(", takewhale-server {v}"))
                .unwrap_or_default()
        ),
        (None, r) => println!("{origin} is not reachable ({})", r.unwrap_or("other")),
    }
    Ok(())
}

fn emit_remotes(config: &Config) -> Result<()> {
    let mut remotes: Vec<RemoteReport> = config
        .remotes
        .iter()
        .map(|(name, r)| RemoteReport {
            name: name.clone(),
            url: r.url.clone(),
            // `remote add` stores the push URL too: only a different one is "its own".
            push_url: r.push.clone().filter(|p| *p != r.url),
        })
        .collect();
    remotes.sort_by(|a, b| a.name.cmp(&b.name));
    output::emit_ok(&RemotesReport { remotes })
}

/// Manage remote repositories
#[derive(Parser, Debug)]
pub struct RemoteCmd {
    #[command(subcommand)]
    pub command: RemoteSubcommand,
}

#[derive(Subcommand, Debug)]
pub enum RemoteSubcommand {
    /// Add a new remote repository
    Add {
        /// Remote name (e.g., origin, upstream)
        #[arg(value_name = "NAME")]
        name: String,

        /// Remote URL (http:// or https://; file:// and ssh:// are not supported)
        #[arg(value_name = "URL")]
        url: String,

        /// Fetch all branches from the new remote after adding it
        #[arg(short, long)]
        fetch: bool,

        /// Bearer token for this remote, stored in the OS keychain (never in
        /// config.toml). Refused when no keychain is available. Prefer
        /// `--token-stdin` so the token stays out of shell history.
        #[arg(long, conflicts_with = "token_stdin")]
        token: Option<String>,

        /// Read the bearer token from stdin instead of argv (needs
        /// `--machine --secret-stdin`; the GUI's way to add a token remote).
        #[arg(long)]
        token_stdin: bool,
    },

    /// Remove a remote repository
    Remove {
        /// Remote name to remove
        #[arg(value_name = "NAME")]
        name: String,
    },

    /// List remote repositories
    List {
        /// Show URLs (verbose mode)
        #[arg(short, long)]
        verbose: bool,
    },

    /// Rename a remote
    Rename {
        /// Current remote name
        #[arg(value_name = "OLD_NAME")]
        old_name: String,

        /// New remote name
        #[arg(value_name = "NEW_NAME")]
        new_name: String,
    },

    /// Show detailed information about a remote
    Show {
        /// Remote name
        #[arg(value_name = "NAME")]
        name: String,
    },

    /// List a directory of a remote repository without cloning
    LsTree {
        /// Remote name
        #[arg(value_name = "REMOTE")]
        remote: String,

        /// Directory to list (default: repository root)
        #[arg(value_name = "PATH")]
        path: Option<String>,

        /// Ref to list (branch, tag or commit; default: the server's default branch)
        #[arg(long, value_name = "REF")]
        r#ref: Option<String>,
    },

    /// Administer repositories hosted on a server (admin only)
    Repos {
        #[command(subcommand)]
        action: ReposAction,
    },

    /// Check whether a server answers (GET /healthz, 3 s). Any HTTP answer
    /// counts as reachable, 401/403 included.
    Ping {
        /// Server address (http:// or https://)
        #[arg(value_name = "URL")]
        url: String,
    },

    /// Set URL for a remote
    SetUrl {
        /// Remote name
        #[arg(value_name = "NAME")]
        name: String,

        /// New URL
        #[arg(value_name = "URL")]
        url: String,

        /// Set push URL instead of fetch URL
        #[arg(long)]
        push: bool,
    },
}

/// Which server `remote repos` talks to.
#[derive(Parser, Debug)]
pub struct ReposTarget {
    /// Remote whose server to administer (default: origin)
    #[arg(long, value_name = "NAME")]
    pub remote: Option<String>,

    /// Server URL (scheme://host[:port]); overrides --remote
    #[arg(long, value_name = "URL")]
    pub server: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum ReposAction {
    /// List hosted repositories
    List(ReposTarget),

    /// Create an empty hosted repository
    Create {
        #[command(flatten)]
        target: ReposTarget,

        /// Repository name
        #[arg(value_name = "NAME")]
        name: String,
    },

    /// Unregister a hosted repository
    Delete {
        #[command(flatten)]
        target: ReposTarget,

        /// Repository name
        #[arg(value_name = "NAME")]
        name: String,

        /// Delete even if the repository is not empty
        #[arg(long)]
        force: bool,

        /// Confirm the deletion (required with --machine)
        #[arg(long)]
        yes: bool,
    },
}

impl ReposAction {
    fn target(&self) -> &ReposTarget {
        match self {
            ReposAction::List(t) => t,
            ReposAction::Create { target, .. } | ReposAction::Delete { target, .. } => target,
        }
    }
}

/// Resolve the server origin and credentials for `remote repos`.
async fn repos_client(
    target: &ReposTarget,
) -> Result<(String, takewhale_protocol::ProtocolClient)> {
    if let Some(url) = &target.server {
        let origin = crate::repo::remote_origin(url).ok_or_else(|| {
            output::CodedError::new(
                "invalid_args",
                format!("--server '{url}' is not a valid URL (need scheme://host[:port])"),
            )
        })?;
        let (creds, _) = crate::repo::resolve_credentials_for_origin(&origin);
        let client =
            takewhale_protocol::ProtocolClient::new(origin.clone()).with_credentials(creds);
        return Ok((origin, client));
    }
    let repo_root = find_repo_root()?;
    let config = Config::load(&repo_root).await?;
    let name = target.remote.as_deref().unwrap_or("origin");
    let url = config
        .resolve_remote_url(name)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let origin = crate::repo::remote_origin(&url)
        .ok_or_else(|| anyhow::anyhow!("remote '{name}' URL '{url}' is not a valid URL"))?;
    let (creds, _) = crate::repo::resolve_credentials_tiered(&repo_root, &config, name);
    let client = takewhale_protocol::ProtocolClient::new(origin.clone()).with_credentials(creds);
    Ok((origin, client))
}

impl RemoteCmd {
    pub async fn execute(&self) -> Result<()> {
        match &self.command {
            RemoteSubcommand::Add {
                name,
                url,
                fetch,
                token,
                token_stdin,
            } => {
                self.add_remote(name, url, *fetch, token.clone(), *token_stdin)
                    .await
            }
            RemoteSubcommand::Remove { name } => self.remove_remote(name).await,
            RemoteSubcommand::List { verbose } => self.list_remotes(*verbose).await,
            RemoteSubcommand::Rename { old_name, new_name } => {
                self.rename_remote(old_name, new_name).await
            }
            RemoteSubcommand::Show { name } => self.show_remote(name).await,
            RemoteSubcommand::LsTree {
                remote,
                path,
                r#ref,
            } => {
                self.ls_tree(remote, path.as_deref().unwrap_or(""), r#ref.as_deref())
                    .await
            }
            RemoteSubcommand::SetUrl { name, url, push } => self.set_url(name, url, *push).await,
            RemoteSubcommand::Repos { action } => self.repos(action).await,
            RemoteSubcommand::Ping { url } => ping(url).await,
        }
    }

    async fn repos(&self, action: &ReposAction) -> Result<()> {
        // Deleting a hosted repository cannot be undone: confirm before any I/O.
        if let ReposAction::Delete {
            name, yes: false, ..
        } = action
        {
            output::ensure_interactive("repository delete confirmation (pass --yes)")?;
            if !output::can_prompt() {
                anyhow::bail!("not a terminal; pass --yes to delete '{name}'");
            }
            let confirmed = dialoguer::Confirm::new()
                .with_prompt(format!("Delete hosted repository '{name}'?"))
                .default(false)
                .interact()?;
            if !confirmed {
                anyhow::bail!("cancelled");
            }
        }
        let (origin, client) = repos_client(action.target()).await?;
        match action {
            ReposAction::List(_) => {
                let repos = client.list_repos().await?;
                if output::machine_mode() {
                    return output::emit_ok(&HostedReposReport {
                        server: origin,
                        repos: repos.into_iter().map(hosted).collect(),
                    });
                }
                for r in &repos {
                    println!("{}\t{}\t{}", r.name, r.size_bytes, r.last_modified);
                }
            }
            ReposAction::Create { name, .. } => {
                let repo = client.create_repo(name).await?;
                if output::machine_mode() {
                    return output::emit_ok(&HostedRepoActionReport {
                        action: "create".into(),
                        server: origin,
                        name: repo.name.clone(),
                        repo: Some(hosted(repo)),
                        deleted: false,
                        storage_retained: false,
                        backend: None,
                    });
                }
                println!("{} Created repository '{}'", style("✓").green(), repo.name);
            }
            ReposAction::Delete { name, force, .. } => {
                let res = client.delete_repo(name, *force).await?;
                if output::machine_mode() {
                    return output::emit_ok(&HostedRepoActionReport {
                        action: "delete".into(),
                        server: origin,
                        name: name.clone(),
                        repo: None,
                        deleted: res.deleted,
                        storage_retained: res.storage_retained,
                        backend: Some(res.backend),
                    });
                }
                println!("{} Deleted repository '{}'", style("✓").green(), name);
                if res.storage_retained {
                    output::warning(&format!(
                        "the {} storage backend keeps the repository's data; remove it there to reclaim space",
                        res.backend
                    ));
                }
            }
        }
        Ok(())
    }

    async fn add_remote(
        &self,
        name: &str,
        url: &str,
        fetch: bool,
        token: Option<String>,
        token_stdin: bool,
    ) -> Result<()> {
        let repo_root = find_repo_root()?;

        // A token on argv shows up in process listings; machine mode takes
        // secrets from stdin only (`takewhale auth login --secret-stdin`).
        if output::machine_mode() && token.is_some() {
            return Err(output::CodedError::new(
                "invalid_args",
                "--token puts a secret in argv; use --token-stdin with --secret-stdin instead",
            )
            .into());
        }
        let token = if token_stdin {
            match output::read_secret_line("remote token")? {
                Some(t) => Some(t.to_string()),
                None => {
                    output::ensure_interactive("remote token (--machine --secret-stdin)")?;
                    anyhow::bail!("--token-stdin needs --machine and --secret-stdin");
                }
            }
        } else {
            token
        };

        // Validate remote name
        if name.is_empty() {
            anyhow::bail!("Remote name cannot be empty");
        }

        // Validate URL
        validate_url(url)?;

        // Load existing config
        let mut config = Config::load(&repo_root).await?;

        // Check if remote already exists
        if config.remotes.contains_key(name) {
            anyhow::bail!("Remote '{}' already exists", name);
        }

        // Only `url`: `fetch` and `push` are written when they differ from it
        // (`set-url --push`), so a later `set-url` moves both.
        config
            .remotes
            .insert(name.to_string(), takewhale_config::RemoteConfig::new(url));

        // The token goes to the OS keychain, keyed by the remote's origin;
        // config.toml keeps no secret. Fails before anything is saved.
        if let Some(token) = token.filter(|t| !t.trim().is_empty()) {
            crate::repo::store_remote_token(&config, name, &token)?;
        }

        // Save config
        config.save(&repo_root)?;

        if !output::machine_mode() {
            println!(
                "{} Added remote '{}' → {}",
                style("✓").green(),
                style(name).yellow(),
                style(url).cyan()
            );
        }

        // `-f`: fetch every branch, like `git remote add -f`. The remote stays
        // added when the fetch fails; the error says so and exits non-zero.
        if fetch {
            super::fetch::FetchCmd {
                remote: Some(name.to_string()),
                branch: None,
                all: true,
                prune: false,
                quiet: false,
                verbose: false,
                embedded: true,
            }
            .execute()
            .await
            .map_err(|e| e.context(format!("remote '{name}' was added, but the fetch failed")))?;
        }

        if output::machine_mode() {
            return emit_remotes(&config);
        }
        Ok(())
    }

    async fn remove_remote(&self, name: &str) -> Result<()> {
        let repo_root = find_repo_root()?;

        // Load existing config
        let mut config = Config::load(&repo_root).await?;

        // Check if remote exists
        if !config.remotes.contains_key(name) {
            anyhow::bail!("No such remote: '{}'", name);
        }

        // The saved sign-in lives in the OS keychain keyed by server and is
        // shared with other projects and `auth login`: keep it here.
        // `auth logout` removes it.
        // Remove remote
        config.remove_remote(name);

        // Save config
        config.save(&repo_root)?;

        if output::machine_mode() {
            return emit_remotes(&config);
        }

        println!(
            "{} Removed remote '{}'",
            style("✓").green(),
            style(name).yellow()
        );

        Ok(())
    }

    async fn list_remotes(&self, verbose: bool) -> Result<()> {
        let repo_root = find_repo_root()?;
        let config = Config::load(&repo_root).await?;

        if output::machine_mode() {
            return emit_remotes(&config);
        }

        if config.remotes.is_empty() {
            if verbose {
                println!("No remotes configured");
            }
            return Ok(());
        }

        let mut names: Vec<_> = config.remotes.keys().collect();
        names.sort();

        for name in names {
            if let Some(remote) = config.remotes.get(name) {
                if verbose {
                    println!("{}", style(name).yellow().bold());

                    // Show fetch URL
                    if let Some(fetch_url) = &remote.fetch {
                        println!("  Fetch URL: {}", style(fetch_url).cyan());
                    } else {
                        println!("  Fetch URL: {}", style(&remote.url).cyan());
                    }

                    // Show push URL
                    if let Some(push_url) = &remote.push {
                        println!("  Push URL:  {}", style(push_url).cyan());
                    } else {
                        println!("  Push URL:  {}", style(&remote.url).cyan());
                    }
                } else {
                    println!("{}", name);
                }
            }
        }

        Ok(())
    }

    async fn rename_remote(&self, old_name: &str, new_name: &str) -> Result<()> {
        let repo_root = find_repo_root()?;

        // Validate new name
        if new_name.is_empty() {
            anyhow::bail!("Remote name cannot be empty");
        }

        // Load existing config
        let mut config = Config::load(&repo_root).await?;

        // Check if old remote exists
        if !config.remotes.contains_key(old_name) {
            anyhow::bail!("No such remote: '{}'", old_name);
        }

        // Check if new name already exists
        if config.remotes.contains_key(new_name) {
            anyhow::bail!("Remote '{}' already exists", new_name);
        }

        // Rename by removing and re-adding
        if let Some(remote_config) = config.remotes.remove(old_name) {
            config.remotes.insert(new_name.to_string(), remote_config);
        }

        // Save config
        config.save(&repo_root)?;

        if output::machine_mode() {
            return emit_remotes(&config);
        }

        println!(
            "{} Renamed remote '{}' → '{}'",
            style("✓").green(),
            style(old_name).yellow(),
            style(new_name).yellow()
        );

        Ok(())
    }

    async fn show_remote(&self, name: &str) -> Result<()> {
        let repo_root = find_repo_root()?;
        let config = Config::load(&repo_root).await?;

        // Get remote
        let remote = config
            .remotes
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("No such remote: '{}'", name))?;

        if output::machine_mode() {
            let remote_url = remote.url.clone();
            let mut report = RemoteShowReport {
                name: name.to_string(),
                fetch_url: remote.fetch.clone().unwrap_or_else(|| remote.url.clone()),
                push_url: remote.push.clone().unwrap_or_else(|| remote.url.clone()),
                reachable: false,
                error: None,
                head_branch: None,
                branches: Vec::new(),
            };
            match self
                .fetch_remote_info(&repo_root, &config, name, &remote_url)
                .await
            {
                Ok((head, branches)) => {
                    report.reachable = true;
                    report.head_branch = head;
                    report.branches = branches
                        .iter()
                        .map(|b| b.strip_prefix("refs/heads/").unwrap_or(b).to_string())
                        .collect();
                }
                Err(e) => {
                    report.error = Some(format!("{e:#}"));
                    let dir = repo_root.join(".takewhale/refs/remotes").join(name);
                    // nosemgrep: rust.actix.path-traversal.tainted-path.tainted-path -- local CLI arg (remote name)
                    if let Ok(entries) = std::fs::read_dir(&dir) {
                        report.branches = entries
                            .flatten()
                            .filter_map(|e| e.file_name().to_str().map(str::to_string))
                            .collect();
                        report.branches.sort();
                    }
                }
            }
            return output::emit_ok(&report);
        }

        // Display remote information
        println!("{}", style(format!("* remote {}", name)).yellow().bold());

        let fetch_url = remote.fetch.as_ref().unwrap_or(&remote.url);
        println!("  Fetch URL: {}", style(fetch_url).cyan());

        let push_url = remote.push.as_ref().unwrap_or(&remote.url);
        println!("  Push URL:  {}", style(push_url).cyan());

        // Try to fetch remote refs to show HEAD and branches
        let remote_url = remote.url.clone();
        match self
            .fetch_remote_info(&repo_root, &config, name, &remote_url)
            .await
        {
            Ok((head_branch, branches)) => {
                // Show HEAD branch
                if let Some(head) = head_branch {
                    println!("  HEAD branch: {}", style(&head).green());
                } else {
                    println!("  HEAD branch: {}", style("(unknown)").dim());
                }

                // Show remote branches
                println!("  Remote branches:");
                if branches.is_empty() {
                    println!("    {}", style("(none)").dim());
                } else {
                    for branch in branches {
                        let short_name = branch.strip_prefix("refs/heads/").unwrap_or(&branch);
                        println!("    {}", style(short_name).cyan());
                    }
                }
            }
            Err(e) => {
                // Graceful degradation - show what we can
                println!("  HEAD branch: {}", style("(could not connect)").dim());
                println!("  Remote branches:");
                println!(
                    "    {} {}",
                    style("(could not fetch:").dim(),
                    style(e.to_string()).dim()
                );

                // Try to show locally cached remote tracking branches
                let storage_path = repo_root.join(".takewhale");
                let remotes_dir = storage_path.join("refs").join("remotes").join(name);
                if remotes_dir.exists() {
                    println!("  Locally tracked branches:");
                    // nosemgrep: rust.actix.path-traversal.tainted-path.tainted-path -- local CLI arg (remote name)
                    if let Ok(entries) = std::fs::read_dir(&remotes_dir) {
                        for entry in entries.flatten() {
                            if let Some(name) = entry.file_name().to_str() {
                                println!("    {}", style(name).cyan());
                            }
                        }
                    }
                }
            }
        }

        Ok(())
    }

    async fn ls_tree(&self, remote: &str, path: &str, ref_name: Option<&str>) -> Result<()> {
        let path = path.trim_matches('/');
        if !path.is_empty() {
            super::download::validate_no_path_traversal(path)?;
        }
        let repo_root = find_repo_root()?;
        let config = Config::load(&repo_root).await?;
        let remote_url = config
            .resolve_remote_url(remote)
            .map_err(|e| anyhow::anyhow!("{}", e))?;

        // Same credential handling as fetch: tiered resolve, retry once on a
        // 401 that came from a stale keychain entry, remember what worked.
        let (mut credentials, cred_source) =
            crate::repo::resolve_credentials_tiered(&repo_root, &config, remote);
        let list = |creds: takewhale_protocol::Credentials| {
            let remote_url = remote_url.clone();
            async move {
                let client =
                    takewhale_protocol::ProtocolClient::new(remote_url).with_credentials(creds);
                let ref_name = match ref_name {
                    Some(r) => r.to_string(),
                    None => super::download::default_remote_ref(&client).await?,
                };
                let listing = client.list_tree(path, &ref_name).await?;
                anyhow::Ok((ref_name, listing))
            }
        };
        let (ref_name, listing) = match list(credentials.clone()).await {
            Ok(r) => r,
            Err(e) if crate::repo::invalidate_on_unauthorized(&config, remote, cred_source, &e) => {
                credentials = crate::repo::resolve_credentials(&repo_root, &config, remote);
                list(credentials.clone()).await?
            }
            Err(e) => return Err(e),
        };
        crate::repo::remember_credentials(&config, remote, &credentials);

        let entries: Vec<LsTreeEntryReport> = listing
            .entries
            .iter()
            .map(|e| LsTreeEntryReport {
                name: e.name.clone(),
                path: if path.is_empty() {
                    e.name.clone()
                } else {
                    format!("{path}/{}", e.name)
                },
                kind: if e.entry_type == "tree" {
                    "dir"
                } else {
                    "file"
                }
                .into(),
                size: e.size,
                oid: e.oid.clone(),
            })
            .collect();

        if output::machine_mode() {
            return output::emit_ok(&LsTreeReport {
                remote: remote.to_string(),
                ref_name,
                path: path.to_string(),
                entries,
            });
        }
        for (e, raw) in entries.iter().zip(&listing.entries) {
            println!(
                "{}\t{}\t{}",
                raw.entry_type,
                e.size.map_or("-".to_string(), |s| s.to_string()),
                e.path
            );
        }
        Ok(())
    }

    /// Fetch remote info (HEAD branch and list of branches). Attaches
    /// credentials the same way every other remote command does
    /// (`crate::repo::resolve_credentials`) — previously built with no
    /// credentials at all, so this failed against any auth-enforcing server
    /// even when a valid token existed for `name`.
    async fn fetch_remote_info(
        &self,
        repo_root: &std::path::Path,
        config: &Config,
        name: &str,
        remote_url: &str,
    ) -> Result<(Option<String>, Vec<String>)> {
        let credentials = crate::repo::resolve_credentials(repo_root, config, name);
        let client = takewhale_protocol::ProtocolClient::new(remote_url.to_string())
            .with_credentials(credentials);
        let refs = client.get_refs().await?;

        // Find HEAD
        let head_ref = refs.refs.iter().find(|r| r.name == "HEAD");
        let head_branch = if let Some(head) = head_ref {
            // Try to find which branch HEAD points to by matching OID
            refs.refs
                .iter()
                .find(|r| r.name.starts_with("refs/heads/") && r.oid == head.oid)
                .map(|r| {
                    r.name
                        .strip_prefix("refs/heads/")
                        .unwrap_or(&r.name)
                        .to_string()
                })
        } else {
            None
        };

        // Collect branches
        let branches: Vec<String> = refs
            .refs
            .iter()
            .filter(|r| r.name.starts_with("refs/heads/"))
            .map(|r| r.name.clone())
            .collect();

        Ok((head_branch, branches))
    }

    async fn set_url(&self, name: &str, url: &str, push: bool) -> Result<()> {
        let repo_root = find_repo_root()?;

        // Validate URL
        validate_url(url)?;

        // Load existing config
        let mut config = Config::load(&repo_root).await?;

        // Get remote
        let remote = config
            .remotes
            .get_mut(name)
            .ok_or_else(|| anyhow::anyhow!("No such remote: '{}'", name))?;

        // Update URL
        let human = !output::machine_mode();
        if push {
            remote.push = Some(url.to_string());
            if human {
                println!(
                    "{} Changed push URL for '{}' → {}",
                    style("✓").green(),
                    style(name).yellow(),
                    style(url).cyan()
                );
            }
        } else {
            // A push address that only repeated the old one moves with it;
            // one set with `--push` stays.
            if remote.push.as_deref() == Some(remote.url.as_str()) {
                remote.push = None;
            }
            remote.fetch = None;
            remote.url = url.to_string();
            if human {
                println!(
                    "{} Changed fetch URL for '{}' → {}",
                    style("✓").green(),
                    style(name).yellow(),
                    style(url).cyan()
                );
            }
        }

        // Save config
        config.save(&repo_root)?;

        if output::machine_mode() {
            return emit_remotes(&config);
        }

        Ok(())
    }
}

/// Validate remote URL format
pub fn validate_url(url: &str) -> Result<()> {
    // Check if URL is empty
    if url.trim().is_empty() {
        anyhow::bail!("Remote URL cannot be empty");
    }

    // Supported protocols.
    //
    // HTTP(S) only. No transport implements `file://`, `ssh://` or `git://`:
    // `CloneCmd::execute` routes every non-HTTP(S) URL to its local-path branch,
    // which then fails canonicalising the URL as a directory. Accepting them here
    // meant `remote add` succeeded and the first push failed, which is the worst
    // place to find out. The list was copied from git and never wired up.
    let valid_protocols = ["http://", "https://"];

    // Check if URL starts with a valid protocol
    let has_valid_protocol = valid_protocols.iter().any(|p| url.starts_with(p));

    if !has_valid_protocol {
        anyhow::bail!(
            "Invalid URL protocol. Supported: {}",
            valid_protocols.join(", ")
        );
    }

    // Every accepted URL is HTTP(S) by now, so the host check is unconditional.
    let parts: Vec<&str> = url.splitn(2, "://").collect();
    if parts.len() != 2 || parts[1].is_empty() {
        anyhow::bail!("URL must include a host");
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_origin_covers_all_of_127_8() {
        for o in [
            "http://127.0.0.1:1",
            "http://127.5.6.7",
            "http://localhost",
            "http://[::1]:9",
        ] {
            assert!(is_loopback_origin(o), "{o}");
        }
        for o in [
            "http://128.0.0.1",
            "http://example.com",
            "http://10.0.0.1",
            "nonsense",
        ] {
            assert!(!is_loopback_origin(o), "{o}");
        }
    }

    #[test]
    fn test_validate_url_valid_http() {
        assert!(validate_url("http://example.com/repo").is_ok());
        assert!(validate_url("https://example.com/repo").is_ok());
    }

    /// Schemes git supports and takewhale does not. These used to be accepted,
    /// so `remote add ssh://...` succeeded and the first push failed instead.
    /// They must be rejected at configure time.
    #[test]
    fn test_validate_url_rejects_schemes_with_no_transport() {
        assert!(validate_url("file:///path/to/repo").is_err());
        assert!(validate_url("ssh://user@host/repo").is_err());
        assert!(validate_url("git://host/repo").is_err());
    }

    #[test]
    fn test_validate_url_invalid() {
        assert!(validate_url("").is_err());
        assert!(validate_url("   ").is_err());
        assert!(validate_url("ftp://example.com/repo").is_err());
        assert!(validate_url("http://").is_err());
        assert!(validate_url("invalid-url").is_err());
    }

    #[test]
    fn test_validate_url_no_host() {
        assert!(validate_url("http://").is_err());
        assert!(validate_url("https://").is_err());
    }
}
